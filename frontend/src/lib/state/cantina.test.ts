import { describe, expect, it } from 'vite-plus/test';
import { CantinaStore } from '#lib/state/cantina.svelte.ts';
import { CantinaRequestError } from '#lib/state/transport.ts';
import type { CantinaTransport, StreamHandlers } from '#lib/state/transport.ts';
import type {
  PlayerState,
  ServerInfo,
  SourceId,
  TransportAction,
  VolumePatch,
  VolumeState,
} from '#lib/types/cantina.ts';

function sampleState(volume: VolumeState = { level: 55, muted: false }): PlayerState {
  return {
    active_source: null,
    playback: 'stopped',
    track: null,
    volume,
    sources: {
      airplay: {
        available: true,
        enabled: true,
        can_disable: false,
        pairing_until: null,
        state: 'stopped',
        capabilities: { can_play_pause: true, can_next: true, can_previous: true },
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
}

class InMemoryTransport implements CantinaTransport {
  handlers: StreamHandlers | null = null;
  volumePatches: Array<VolumePatch> = [];
  transportActions: Array<TransportAction> = [];
  mockCasts: Array<SourceId> = [];
  nextError: Error | null = null;
  snapshotInfo: ServerInfo = { mock_mode: true, server_version: '1.2.3' };
  snapshotPlayer: PlayerState = sampleState();

  connect(handlers: StreamHandlers): () => void {
    this.handlers = handlers;
    return () => {
      this.handlers = null;
    };
  }

  async fetchSnapshot(): Promise<{ readonly info: ServerInfo; readonly player: PlayerState }> {
    if (this.nextError !== null) {
      const error = this.nextError;
      this.nextError = null;
      throw error;
    }
    return { info: this.snapshotInfo, player: this.snapshotPlayer };
  }

  async patchVolume(patch: VolumePatch): Promise<VolumeState> {
    if (this.nextError !== null) {
      const error = this.nextError;
      this.nextError = null;
      throw error;
    }
    this.volumePatches.push(patch);
    const next: VolumeState = {
      level: patch.level ?? this.snapshotPlayer.volume.level,
      muted: patch.muted ?? this.snapshotPlayer.volume.muted,
    };
    this.snapshotPlayer = { ...this.snapshotPlayer, volume: next };
    return next;
  }

  async selectSource(source: SourceId): Promise<PlayerState> {
    if (this.nextError !== null) {
      const error = this.nextError;
      this.nextError = null;
      throw error;
    }
    this.snapshotPlayer = { ...this.snapshotPlayer, active_source: source };
    return this.snapshotPlayer;
  }

  async sendTransport(action: TransportAction): Promise<void> {
    if (this.nextError !== null) {
      const error = this.nextError;
      this.nextError = null;
      throw error;
    }
    this.transportActions.push(action);
  }

  async triggerMockCast(source: SourceId): Promise<void> {
    this.mockCasts.push(source);
  }

  async setMockAvailability(_source: SourceId, _available: boolean): Promise<void> {
    // Recorded by caller assertion when needed.
  }
}

describe('CantinaStore over transport seam', () => {
  it('hydrates mockMode and live player state from snapshot and volume patches', async () => {
    const transport = new InMemoryTransport();
    const store = new CantinaStore(transport);

    await store.refreshSnapshot();
    expect(store.mockMode).toBe(true);
    expect(store.info?.server_version).toBe('1.2.3');
    expect(store.state?.active_source).toBeNull();

    await store.setVolume(72);
    expect(transport.volumePatches).toEqual([{ level: 72 }]);
    expect(store.state?.volume.level).toBe(72);

    await store.setMute(true);
    expect(transport.volumePatches).toEqual([{ level: 72 }, { muted: true }]);
    expect(store.state?.volume.muted).toBe(true);

    await store.sendTransport('play_pause');
    expect(transport.transportActions).toEqual(['play_pause']);

    await store.selectSource('airplay');
    expect(store.state?.active_source).toBe('airplay');

    await store.triggerMockCast('airplay');
    expect(transport.mockCasts).toEqual(['airplay']);
  });

  it('surfaces RFC 9457 Problem detail messages and clears them on the next success', async () => {
    const transport = new InMemoryTransport();
    const store = new CantinaStore(transport);

    transport.nextError = new CantinaRequestError("active source does not support 'next'", 409, {
      version: '1.0',
      type: 'urn:cantina:problem:unsupported_capability',
      title: 'Conflict',
      status: 409,
      code: 'unsupported_capability',
      detail: "active source does not support 'next'",
    });

    await store.sendTransport('next');
    expect(store.lastError).toBe("active source does not support 'next'");

    await store.sendTransport('play_pause');
    expect(store.lastError).toBeNull();
  });

  it('ignores stale HTTP volume responses when a newer WebSocket state arrives first', async () => {
    const deferred = Promise.withResolvers<VolumeState>();
    const transport = new InMemoryTransport();
    transport.patchVolume = () => deferred.promise;

    const store = new CantinaStore(transport);
    await store.refreshSnapshot();

    const disconnect = store.connect();
    expect(transport.handlers).not.toBeNull();
    try {
      transport.handlers?.onOpen();
      expect(store.connected).toBe(true);

      const pendingPatch = store.setVolume(40);
      transport.handlers?.onEvent({
        event: 'state',
        version: '1.0',
        data: sampleState({ level: 85, muted: false }),
      });
      expect(store.state?.volume.level).toBe(85);

      deferred.resolve({ level: 40, muted: false });
      await pendingPatch;
      expect(store.state?.volume.level).toBe(85);

      transport.handlers?.onClose();
      expect(store.connected).toBe(false);
    } finally {
      disconnect();
    }
  });
});
