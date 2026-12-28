import { describe, expect, it } from 'vite-plus/test';
import { guards, parseEnvelope, parseProblem, parseWsEvent } from '#lib/types/cantina.ts';

const SAMPLE_PLAYER_STATE = {
  active_source: 'airplay',
  playback: 'playing',
  track: {
    title: 'Teardrop',
    artist: 'Massive Attack',
    album: 'Mezzanine',
    duration_ms: 330_000,
    position_ms: 42_000,
    artwork_url: '/api/artwork/airplay/abc123',
  },
  volume: { level: 55, muted: false },
  sources: {
    airplay: {
      available: true,
      enabled: true,
      can_disable: false,
      pairing_until: null,
      state: 'playing',
      capabilities: { can_play_pause: true, can_next: false, can_previous: false },
    },
    bluetooth: {
      available: true,
      enabled: false,
      can_disable: true,
      pairing_until: null,
      state: 'stopped',
      capabilities: { can_play_pause: true, can_next: true, can_previous: true },
    },
  },
};

const SAMPLE_SERVER_INFO = { mock_mode: true, server_version: '1.2.3' };

describe('wire contract decoders', () => {
  it('parses versioned hello and state WebSocket frames', () => {
    const hello = parseWsEvent(
      JSON.stringify({ event: 'hello', version: '1.0', data: SAMPLE_SERVER_INFO }),
    );
    expect(hello).toEqual({ event: 'hello', version: '1.0', data: SAMPLE_SERVER_INFO });

    const state = parseWsEvent(
      JSON.stringify({ event: 'state', version: '1.0', data: SAMPLE_PLAYER_STATE }),
    );
    expect(state?.event).toBe('state');
    expect(state?.version).toBe('1.0');
    if (state?.event === 'state') {
      expect(state.data.track?.artwork_url).toBe('/api/artwork/airplay/abc123');
    }
  });

  it('rejects unversioned, malformed, or unknown WebSocket frames', () => {
    expect(parseWsEvent('not json')).toBeNull();
    expect(parseWsEvent(JSON.stringify({ event: 'hello', data: SAMPLE_SERVER_INFO }))).toBeNull();
    expect(parseWsEvent(JSON.stringify({ event: 'unknown', version: '1.0', data: {} }))).toBeNull();
    expect(
      parseWsEvent(
        JSON.stringify({
          event: 'hello',
          version: '1.0',
          data: { ...SAMPLE_SERVER_INFO, mock_mode: 'yes' },
        }),
      ),
    ).toBeNull();
    expect(
      parseWsEvent(JSON.stringify({ event: 'hello', version: '1.0', data: { mock_mode: true } })),
    ).toBeNull();
    expect(
      parseWsEvent(
        JSON.stringify({
          event: 'state',
          version: '1.0',
          data: { ...SAMPLE_PLAYER_STATE, active_source: 'spotify' },
        }),
      ),
    ).toBeNull();
    expect(
      parseWsEvent(
        JSON.stringify({
          event: 'state',
          version: '1.0',
          data: {
            ...SAMPLE_PLAYER_STATE,
            sources: { airplay: { available: true } },
          },
        }),
      ),
    ).toBeNull();
    expect(
      parseWsEvent(
        JSON.stringify({
          event: 'state',
          version: '1.0',
          data: {
            ...SAMPLE_PLAYER_STATE,
            sources: { airplay: SAMPLE_PLAYER_STATE.sources.airplay },
          },
        }),
      ),
    ).toBeNull();
  });

  it('accepts Bluetooth as a Source', () => {
    const state = parseWsEvent(
      JSON.stringify({
        event: 'state',
        version: '1.0',
        data: { ...SAMPLE_PLAYER_STATE, active_source: 'bluetooth' },
      }),
    );
    expect(state?.event === 'state' && state.data.active_source).toBe('bluetooth');
  });

  it('parses versioned HTTP envelopes and RFC 9457 Problem payloads', () => {
    const env = parseEnvelope(
      { version: '1.0', data: { level: 70, muted: false } },
      guards.isVolumeState,
    );
    expect(env).toEqual({ version: '1.0', data: { level: 70, muted: false } });
    expect(parseEnvelope({ data: { level: 70, muted: false } }, guards.isVolumeState)).toBeNull();

    const problem = parseProblem({
      version: '1.0',
      type: 'urn:cantina:problem:unsupported_capability',
      title: 'Conflict',
      status: 409,
      code: 'unsupported_capability',
      detail: "active source does not support 'next'",
    });
    expect(problem?.code).toBe('unsupported_capability');
    expect(problem?.detail).toBe("active source does not support 'next'");
    expect(parseProblem({ error: 'legacy string' })).toBeNull();
  });
});
