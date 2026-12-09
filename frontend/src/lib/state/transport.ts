import { guards, parseEnvelope, parseProblem, parseWsEvent } from '#lib/types/cantina.ts';
import type {
  AudioView,
  PairedDevicesView,
  DeviceView,
  PlayerState,
  Problem,
  ServerInfo,
  SettingsPatch,
  SettingsSession,
  SettingsView,
  SourceId,
  SourceStatus,
  TransportAction,
  VolumePatch,
  VolumeState,
  WifiView,
  WsEvent,
} from '#lib/types/cantina.ts';

export class CantinaRequestError extends Error {
  readonly problem: Problem | null;
  readonly status: number | null;

  constructor(message: string, status: number | null = null, problem: Problem | null = null) {
    super(message);
    this.name = 'CantinaRequestError';
    this.status = status;
    this.problem = problem;
  }
}

/** The text to show for a failed request: the error's message, or a generic one. */
export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : 'Something went wrong.';
}

export interface StreamHandlers {
  readonly onOpen: () => void;
  readonly onEvent: (event: WsEvent) => void;
  readonly onParseError: (message: string) => void;
  readonly onClose: () => void;
}

/** Transport seam sitting behind `CantinaStore` (HTTP/WS in prod, in-memory fake in tests). */
export interface CantinaTransport {
  connect(handlers: StreamHandlers): () => void;
  fetchSnapshot(): Promise<{ readonly info: ServerInfo; readonly player: PlayerState }>;
  patchVolume(patch: VolumePatch): Promise<VolumeState>;
  selectSource(source: SourceId): Promise<PlayerState>;
  sendTransport(action: TransportAction): Promise<void>;
  triggerMockCast(source: SourceId): Promise<void>;
  setMockAvailability(source: SourceId, available: boolean): Promise<void>;
}

async function readProblemOrFallback(
  response: Response,
  label: string,
): Promise<CantinaRequestError> {
  try {
    const body: unknown = await response.json();
    const problem = parseProblem(body);
    if (problem !== null) {
      return new CantinaRequestError(problem.detail, response.status, problem);
    }
  } catch {
    // Response was not JSON; fall back to status text.
  }
  return new CantinaRequestError(`${label} failed (${String(response.status)})`, response.status);
}

/** Server clock minus local clock in ms, from an HTTP `Date` header; 0 when missing or unreadable. */
export function serverClockOffsetMs(dateHeader: string | null, nowMs: number): number {
  const serverMs = dateHeader === null ? Number.NaN : Date.parse(dateHeader);
  return Number.isNaN(serverMs) ? 0 : serverMs - nowMs;
}

/** Production HTTP + WebSocket adapter targeting unversioned `/api/*` routes. */
export class HttpWsTransport implements CantinaTransport {
  connect(handlers: StreamHandlers): () => void {
    let ws: WebSocket | null = null;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;
    let closed = false;
    let backoffMs = 500;

    const openSocket = (): void => {
      if (closed) {
        return;
      }
      const proto = globalThis.location.protocol === 'https:' ? 'wss:' : 'ws:';
      ws = new WebSocket(`${proto}//${globalThis.location.host}/api/ws`);

      ws.addEventListener('open', () => {
        backoffMs = 500;
        handlers.onOpen();
      });

      ws.addEventListener('message', (event) => {
        const parsed = typeof event.data === 'string' ? parseWsEvent(event.data) : null;
        if (parsed === null) {
          handlers.onParseError('Received invalid event payload from server');
          return;
        }
        handlers.onEvent(parsed);
      });

      ws.addEventListener('close', () => {
        handlers.onClose();
        if (!closed) {
          retryTimer = setTimeout(openSocket, backoffMs);
          backoffMs = Math.min(backoffMs * 2, 5000);
        }
      });
    };

    openSocket();

    return (): void => {
      closed = true;
      if (retryTimer !== null) {
        clearTimeout(retryTimer);
      }
      ws?.close();
    };
  }

  async #requestJson<T>(
    url: string,
    method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE',
    label: string,
    checkData: (value: unknown) => value is T,
    body?: unknown,
    signal?: AbortSignal,
  ): Promise<T> {
    const response = await this.#send(url, method, label, body, signal);
    const json: unknown = await response.json();
    const envelope = parseEnvelope(json, checkData);
    if (envelope === null) {
      throw new CantinaRequestError(
        `${label} returned an invalid response envelope`,
        response.status,
      );
    }
    return envelope.data;
  }

  async #send(
    url: string,
    method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE',
    label: string,
    body?: unknown,
    signal?: AbortSignal,
  ): Promise<Response> {
    let response: Response;
    try {
      const init: RequestInit =
        body === undefined
          ? { method, signal: signal ?? null }
          : {
              method,
              signal: signal ?? null,
              headers: { 'content-type': 'application/json' },
              body: JSON.stringify(body),
            };
      response = await fetch(url, init);
    } catch {
      throw new CantinaRequestError(`${label} failed: unable to reach Cantina server`);
    }

    if (!response.ok) {
      throw await readProblemOrFallback(response, label);
    }
    return response;
  }

  async fetchSnapshot(): Promise<{ readonly info: ServerInfo; readonly player: PlayerState }> {
    const [info, player] = await Promise.all([
      this.#requestJson('/api/info', 'GET', 'Fetch server info', guards.isServerInfo),
      this.#requestJson('/api/player', 'GET', 'Fetch player state', guards.isPlayerState),
    ]);
    return { info, player };
  }

  async patchVolume(patch: VolumePatch): Promise<VolumeState> {
    return this.#requestJson(
      '/api/player/volume',
      'PATCH',
      'Volume update',
      guards.isVolumeState,
      patch,
    );
  }

  async selectSource(source: SourceId): Promise<PlayerState> {
    return this.#requestJson(
      '/api/player/source',
      'PUT',
      'Source selection',
      guards.isPlayerState,
      {
        source,
      },
    );
  }

  async sendTransport(action: TransportAction): Promise<void> {
    await this.#send('/api/player/transport', 'POST', 'Transport command', { action });
  }

  async triggerMockCast(source: SourceId): Promise<void> {
    await this.#send(`/api/mock/cast/${source}`, 'POST', 'Mock cast');
  }

  async setMockAvailability(source: SourceId, available: boolean): Promise<void> {
    await this.#send(
      `/api/mock/sources/${source}/availability`,
      'PUT',
      'Mock availability update',
      {
        available,
      },
    );
  }

  /** The session plus the server clock offset (ms), so lock-out countdowns follow the Pi's clock. */
  async getSettingsSession(): Promise<{
    readonly session: SettingsSession;
    readonly clockOffsetMs: number;
  }> {
    const label = 'Fetch settings session';
    const response = await this.#send('/api/settings/session', 'GET', label);
    const clockOffsetMs = serverClockOffsetMs(response.headers.get('date'), Date.now());
    const envelope = parseEnvelope(await response.json(), guards.isSettingsSession);
    if (envelope === null) {
      throw new CantinaRequestError(
        `${label} returned an invalid response envelope`,
        response.status,
      );
    }
    return { session: envelope.data, clockOffsetMs };
  }

  async startSettingsSession(pin: string): Promise<void> {
    await this.#send('/api/settings/session', 'POST', 'Unlock settings', { pin });
  }

  async endSettingsSession(): Promise<void> {
    await this.#send('/api/settings/session', 'DELETE', 'Lock settings');
  }

  async setFirstPin(pin: string): Promise<void> {
    await this.#send('/api/settings/pin', 'PUT', 'Set settings PIN', { pin });
  }

  /** Changes the PIN with the current one; every other session ends. */
  async changePin(currentPin: string, newPin: string): Promise<void> {
    await this.#send('/api/settings/pin', 'PUT', 'Change settings PIN', {
      pin: newPin,
      current_pin: currentPin,
    });
  }

  async getSettings(): Promise<SettingsView> {
    return this.#requestJson('/api/settings', 'GET', 'Fetch settings', guards.isSettingsView);
  }

  async getDevice(): Promise<DeviceView> {
    return this.#requestJson(
      '/api/settings/device',
      'GET',
      'Fetch device details',
      guards.isDeviceView,
    );
  }

  async getWifi(signal?: AbortSignal): Promise<WifiView> {
    return this.#requestJson(
      '/api/settings/wifi',
      'GET',
      'Fetch Wi-Fi networks',
      guards.isWifiView,
      undefined,
      signal,
    );
  }

  /** Joins a network; the password is needed for a secured network that is not saved. */
  async connectWifi(ssid: string, password?: string, signal?: AbortSignal): Promise<WifiView> {
    return this.#requestJson(
      '/api/settings/wifi/connect',
      'POST',
      'Join Wi-Fi network',
      guards.isWifiView,
      password === undefined ? { ssid } : { ssid, password },
      signal,
    );
  }

  /** Forgets a saved network by its connection id. */
  async forgetWifi(id: string): Promise<WifiView> {
    return this.#requestJson(
      `/api/settings/wifi/saved/${encodeURIComponent(id)}`,
      'DELETE',
      'Forget Wi-Fi network',
      guards.isWifiView,
    );
  }

  async getAudio(): Promise<AudioView> {
    return this.#requestJson(
      '/api/settings/audio',
      'GET',
      'Fetch audio outputs',
      guards.isAudioView,
    );
  }

  /** Switches the Output; the response is the new list. */
  async putAudio(output: string): Promise<AudioView> {
    return this.#requestJson(
      '/api/settings/audio',
      'PUT',
      'Switch audio output',
      guards.isAudioView,
      { output },
    );
  }

  /** Enables or disables a Source; the player state follows over the WebSocket. */
  async setSourceEnabled(source: SourceId, enabled: boolean): Promise<SourceStatus> {
    return this.#requestJson(
      `/api/settings/sources/${source}`,
      'PUT',
      'Switch source',
      guards.isSourceStatus,
      { enabled },
    );
  }

  /** Opens Bluetooth's pairing window; its deadline follows in the player state too. */
  async openBluetoothPairing(): Promise<SourceStatus> {
    return this.#requestJson(
      '/api/settings/sources/bluetooth/pairing',
      'POST',
      'Pair a phone',
      guards.isSourceStatus,
    );
  }

  async getPairedDevices(): Promise<PairedDevicesView> {
    return this.#requestJson(
      '/api/settings/sources/bluetooth/devices',
      'GET',
      'Fetch paired phones',
      guards.isPairedDevicesView,
    );
  }

  /** Unpairs a phone; returns the phones left. */
  async forgetPairedDevice(id: string): Promise<PairedDevicesView> {
    return this.#requestJson(
      `/api/settings/sources/bluetooth/devices/${encodeURIComponent(id)}`,
      'DELETE',
      'Forget phone',
      guards.isPairedDevicesView,
    );
  }

  async patchSettings(patch: SettingsPatch): Promise<SettingsView> {
    return this.#requestJson(
      '/api/settings',
      'PATCH',
      'Save settings',
      guards.isSettingsView,
      patch,
    );
  }
}
