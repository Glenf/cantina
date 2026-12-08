import { createSubscriber } from 'svelte/reactivity';
import { errorMessage, HttpWsTransport } from '#lib/state/transport.ts';
import type { CantinaTransport } from '#lib/state/transport.ts';
import type {
  PlayerState,
  ServerInfo,
  SourceId,
  TransportAction,
  VolumePatch,
} from '#lib/types/cantina.ts';

export class CantinaStore {
  #transport: CantinaTransport;
  #state = $state.raw<PlayerState | null>(null);
  #info = $state.raw<ServerInfo | null>(null);
  #connected = $state(false);
  #lastError = $state<string | null>(null);
  #stateRevision = 0;
  #subscribe: () => void;

  constructor(transport: CantinaTransport = new HttpWsTransport()) {
    this.#transport = transport;
    this.#subscribe = createSubscriber((update) => this.#openStream(update));
  }

  #openStream(notify?: () => void): () => void {
    return this.#transport.connect({
      onOpen: () => {
        this.#connected = true;
        this.#lastError = null;
        notify?.();
      },
      onEvent: (event) => {
        if (event.event === 'hello') {
          this.#info = event.data;
        } else {
          this.#stateRevision += 1;
          this.#state = event.data;
        }
        notify?.();
      },
      onParseError: (message) => {
        this.#lastError = message;
        notify?.();
      },
      onClose: () => {
        this.#connected = false;
        notify?.();
      },
    });
  }

  /** Opens the live event stream directly (used automatically by reactive getters in the browser). */
  connect(): () => void {
    return this.#openStream();
  }

  async #run(action: () => Promise<void>): Promise<void> {
    this.#lastError = null;
    try {
      await action();
    } catch (error) {
      this.#lastError = errorMessage(error);
    }
  }

  get state(): PlayerState | null {
    this.#subscribe();
    return this.#state;
  }

  get info(): ServerInfo | null {
    this.#subscribe();
    return this.#info;
  }

  get mockMode(): boolean {
    this.#subscribe();
    return this.#info?.mock_mode ?? false;
  }

  get connected(): boolean {
    this.#subscribe();
    return this.#connected;
  }

  get lastError(): string | null {
    return this.#lastError;
  }

  #commitIfCurrent(revision: number, next: PlayerState): void {
    if (this.#stateRevision === revision) {
      this.#stateRevision += 1;
      this.#state = next;
    }
  }

  async refreshSnapshot(): Promise<void> {
    await this.#run(async () => {
      const revision = this.#stateRevision;
      const { info, player } = await this.#transport.fetchSnapshot();
      this.#info = info;
      this.#commitIfCurrent(revision, player);
    });
  }

  async patchVolume(patch: VolumePatch): Promise<void> {
    await this.#run(async () => {
      const revision = this.#stateRevision;
      const volume = await this.#transport.patchVolume(patch);
      if (this.#state !== null) {
        this.#commitIfCurrent(revision, { ...this.#state, volume });
      }
    });
  }

  async setVolume(level: number): Promise<void> {
    await this.patchVolume({ level });
  }

  async setMute(muted: boolean): Promise<void> {
    await this.patchVolume({ muted });
  }

  async selectSource(source: SourceId): Promise<void> {
    await this.#run(async () => {
      const revision = this.#stateRevision;
      const next = await this.#transport.selectSource(source);
      this.#commitIfCurrent(revision, next);
    });
  }

  async sendTransport(action: TransportAction): Promise<void> {
    await this.#run(async () => {
      await this.#transport.sendTransport(action);
    });
  }

  async triggerMockCast(source: SourceId): Promise<void> {
    await this.#run(async () => {
      await this.#transport.triggerMockCast(source);
    });
  }

  async setMockAvailability(source: SourceId, available: boolean): Promise<void> {
    await this.#run(async () => {
      await this.#transport.setMockAvailability(source, available);
    });
  }
}

export const cantina = new CantinaStore();
