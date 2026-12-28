import type { components } from '#lib/types/api.generated.ts';

type Schemas = components['schemas'];

export type SourceId = Schemas['SourceId'];
export type PlaybackState = Schemas['PlaybackState'];
export type TrackMetadata = Schemas['TrackView'];
export type VolumeState = Schemas['VolumeState'];
export type VolumePatch = Schemas['VolumePatch'];
export type SourceCapabilities = Schemas['SourceCapabilities'];
export type SourceStatus = Schemas['SourceStatus'];
export type SourcesView = Schemas['SourcesView'];
export type PlayerState = Schemas['PlayerStateView'];
export type ServerInfo = Schemas['ServerInfo'];
export type TransportAction = Schemas['TransportAction'];
export type TransportAccepted = Schemas['TransportAccepted'];
export type Problem = Schemas['Problem'];
export type ProblemCode = Schemas['ProblemCode'];
export type WsEvent = Schemas['WsEvent'];
export type SettingsSession = Schemas['SettingsSessionView'];
export type SettingsView = Schemas['SettingsView'];
export type DeviceView = Schemas['DeviceView'];
export type NetworkView = Schemas['NetworkView'];
export type WifiView = Schemas['WifiView'];
export type WifiNetworkView = Schemas['WifiNetworkView'];
export type AudioView = Schemas['AudioView'];
export type OutputView = Schemas['OutputView'];
export type OutputKind = Schemas['OutputKind'];
export type PairedDevicesView = Schemas['PairedDevicesView'];
export type SettingsPatch = Schemas['SettingsPatch'];

export interface Envelope<T> {
  readonly version: string;
  readonly data: T;
}

export const SOURCE_ORDER: ReadonlyArray<SourceId> = ['airplay', 'bluetooth'];

export const SOURCE_LABELS: Readonly<Record<SourceId, string>> = {
  airplay: 'AirPlay',
  bluetooth: 'Bluetooth',
};

const PROBLEM_CODES: Readonly<Record<ProblemCode, true>> = {
  invalid_request: true,
  forbidden_origin: true,
  not_found: true,
  method_not_allowed: true,
  no_active_source: true,
  source_unavailable: true,
  unsupported_capability: true,
  conflict: true,
  adapter_failed: true,
  internal_error: true,
  unauthorized: true,
  wrong_pin: true,
  apply_failed: true,
  locked: true,
  wifi_unavailable: true,
  wifi_wrong_password: true,
  wifi_connect_failed: true,
  output_unavailable: true,
};

const SOURCE_IDS: Readonly<Record<SourceId, true>> = {
  airplay: true,
  bluetooth: true,
};

const PLAYBACK_STATES: Readonly<Record<PlaybackState, true>> = {
  stopped: true,
  paused: true,
  playing: true,
};

function isObject(value: unknown): value is object {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isProblemCode(value: unknown): value is ProblemCode {
  return typeof value === 'string' && Object.hasOwn(PROBLEM_CODES, value);
}

function isSourceId(value: unknown): value is SourceId {
  return typeof value === 'string' && Object.hasOwn(SOURCE_IDS, value);
}

function isPlaybackState(value: unknown): value is PlaybackState {
  return typeof value === 'string' && Object.hasOwn(PLAYBACK_STATES, value);
}

function isServerInfo(value: unknown): value is ServerInfo {
  return (
    isObject(value) &&
    'mock_mode' in value &&
    'server_version' in value &&
    typeof value.mock_mode === 'boolean' &&
    typeof value.server_version === 'string'
  );
}

function isVolumeState(value: unknown): value is VolumeState {
  return (
    isObject(value) &&
    'level' in value &&
    'muted' in value &&
    typeof value.level === 'number' &&
    typeof value.muted === 'boolean'
  );
}

function isTrackMetadata(value: unknown): value is TrackMetadata {
  return (
    isObject(value) &&
    'title' in value &&
    'artist' in value &&
    'album' in value &&
    'duration_ms' in value &&
    'position_ms' in value &&
    'artwork_url' in value &&
    typeof value.title === 'string' &&
    typeof value.artist === 'string' &&
    typeof value.album === 'string' &&
    (value.duration_ms === null || typeof value.duration_ms === 'number') &&
    (value.position_ms === null || typeof value.position_ms === 'number') &&
    (value.artwork_url === null || typeof value.artwork_url === 'string')
  );
}

function isSourceStatus(value: unknown): value is SourceStatus {
  return (
    isObject(value) &&
    'available' in value &&
    'enabled' in value &&
    'can_disable' in value &&
    'state' in value &&
    'capabilities' in value &&
    typeof value.available === 'boolean' &&
    typeof value.enabled === 'boolean' &&
    typeof value.can_disable === 'boolean' &&
    'pairing_until' in value &&
    (value.pairing_until === null || typeof value.pairing_until === 'number') &&
    isPlaybackState(value.state) &&
    isObject(value.capabilities) &&
    'can_play_pause' in value.capabilities &&
    'can_next' in value.capabilities &&
    'can_previous' in value.capabilities &&
    typeof value.capabilities.can_play_pause === 'boolean' &&
    typeof value.capabilities.can_next === 'boolean' &&
    typeof value.capabilities.can_previous === 'boolean'
  );
}

function isPlayerState(value: unknown): value is PlayerState {
  return (
    isObject(value) &&
    'active_source' in value &&
    (value.active_source === null || isSourceId(value.active_source)) &&
    'playback' in value &&
    isPlaybackState(value.playback) &&
    'track' in value &&
    (value.track === null || isTrackMetadata(value.track)) &&
    'volume' in value &&
    isVolumeState(value.volume) &&
    'sources' in value &&
    isObject(value.sources) &&
    'airplay' in value.sources &&
    isSourceStatus(value.sources.airplay) &&
    'bluetooth' in value.sources &&
    isSourceStatus(value.sources.bluetooth)
  );
}

function isSettingsSession(value: unknown): value is SettingsSession {
  return (
    isObject(value) &&
    'pin_set' in value &&
    'logged_in' in value &&
    typeof value.pin_set === 'boolean' &&
    typeof value.logged_in === 'boolean' &&
    'locked_until' in value &&
    (value.locked_until === null || typeof value.locked_until === 'number')
  );
}

function isSettingsView(value: unknown): value is SettingsView {
  return (
    isObject(value) &&
    'device_name' in value &&
    (value.device_name === null || typeof value.device_name === 'string')
  );
}

function isDeviceView(value: unknown): value is DeviceView {
  const nullableObject = (v: unknown): boolean => v === null || isObject(v);
  return (
    isObject(value) &&
    'board' in value &&
    'cpu' in value &&
    'memory' in value &&
    'disk' in value &&
    'lan' in value &&
    'wifi' in value &&
    'services' in value &&
    isObject(value.board) &&
    isObject(value.cpu) &&
    isObject(value.memory) &&
    nullableObject(value.disk) &&
    nullableObject(value.lan) &&
    nullableObject(value.wifi) &&
    Array.isArray(value.services)
  );
}

function isWifiView(value: unknown): value is WifiView {
  return (
    isObject(value) &&
    'present' in value &&
    'lan_connected' in value &&
    'hostname' in value &&
    'current' in value &&
    'networks' in value &&
    'saved' in value &&
    typeof value.present === 'boolean' &&
    typeof value.lan_connected === 'boolean' &&
    typeof value.hostname === 'string' &&
    (value.current === null || typeof value.current === 'string') &&
    Array.isArray(value.networks) &&
    Array.isArray(value.saved)
  );
}

function isAudioView(value: unknown): value is AudioView {
  return isObject(value) && 'outputs' in value && Array.isArray(value.outputs);
}

function isPairedDevicesView(value: unknown): value is PairedDevicesView {
  return isObject(value) && 'devices' in value && Array.isArray(value.devices);
}

/** Parses a versioned `{ version, data }` HTTP response envelope. */
export function parseEnvelope<T>(
  raw: unknown,
  checkData: (value: unknown) => value is T,
): Envelope<T> | null {
  if (
    !isObject(raw) ||
    !('version' in raw) ||
    !('data' in raw) ||
    typeof raw.version !== 'string' ||
    !checkData(raw.data)
  ) {
    return null;
  }
  return { version: raw.version, data: raw.data };
}

/** Parses a versioned WebSocket event frame (`hello` or `state`). */
export function parseWsEvent(raw: string): WsEvent | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }

  if (
    !isObject(parsed) ||
    !('version' in parsed) ||
    !('event' in parsed) ||
    !('data' in parsed) ||
    typeof parsed.version !== 'string'
  ) {
    return null;
  }

  if (parsed.event === 'hello' && isServerInfo(parsed.data)) {
    return {
      event: 'hello',
      version: parsed.version,
      data: parsed.data,
    };
  }

  if (parsed.event === 'state' && isPlayerState(parsed.data)) {
    return {
      event: 'state',
      version: parsed.version,
      data: parsed.data,
    };
  }

  return null;
}

/** Parses an RFC 9457 Problem Details error response body. */
export function parseProblem(raw: unknown): Problem | null {
  if (
    !isObject(raw) ||
    !('version' in raw) ||
    !('type' in raw) ||
    !('title' in raw) ||
    !('status' in raw) ||
    !('code' in raw) ||
    !('detail' in raw) ||
    typeof raw.version !== 'string' ||
    typeof raw.type !== 'string' ||
    typeof raw.title !== 'string' ||
    typeof raw.status !== 'number' ||
    !isProblemCode(raw.code) ||
    typeof raw.detail !== 'string'
  ) {
    return null;
  }
  return {
    version: raw.version,
    type: raw.type,
    title: raw.title,
    status: raw.status,
    code: raw.code,
    detail: raw.detail,
  };
}

export const guards = {
  isServerInfo,
  isPlayerState,
  isSourceStatus,
  isVolumeState,
  isSettingsSession,
  isSettingsView,
  isDeviceView,
  isWifiView,
  isAudioView,
  isPairedDevicesView,
} as const;
