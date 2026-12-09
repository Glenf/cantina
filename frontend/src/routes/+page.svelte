<script lang="ts">
  import { Settings } from '@lucide/svelte';
  import { resolve } from '$app/paths';
  import AppearanceMenu from '#lib/components/AppearanceMenu.svelte';
  import ImperialSpectrum from '#lib/components/ImperialSpectrum.svelte';
  import LoungeAtmosphere from '#lib/components/LoungeAtmosphere.svelte';
  import NowPlaying from '#lib/components/NowPlaying.svelte';
  import SourceStrip from '#lib/components/SourceStrip.svelte';
  import TransportControls from '#lib/components/TransportControls.svelte';
  import VolumeControl from '#lib/components/VolumeControl.svelte';
  import { appearance } from '#lib/state/appearance.svelte.ts';
  import { cantina } from '#lib/state/cantina.svelte.ts';
  import type { SourceId } from '#lib/types/cantina.ts';
  import { SOURCE_LABELS, SOURCE_ORDER } from '#lib/types/cantina.ts';
  import IconButton from '#lib/ui/IconButton.svelte';
  import TopBar from '#lib/ui/TopBar.svelte';

  let app = $derived(cantina.state);

  let playFrom = $derived(
    SOURCE_ORDER.filter((source) => app?.sources[source].enabled === true)
      .map((source) => SOURCE_LABELS[source])
      .join(' or '),
  );

  let activeCapabilities = $derived(
    app?.active_source ? app.sources[app.active_source].capabilities : null,
  );
  let connLabel = $derived(
    appearance.theme === 'imperial'
      ? cantina.connected
        ? 'link'
        : 'no link'
      : appearance.theme === 'hifi'
        ? cantina.connected
          ? 'online'
          : 'offline'
        : cantina.connected
          ? 'live'
          : 'offline',
  );

  async function handlePlayPause(): Promise<void> {
    await cantina.sendTransport('play_pause');
  }

  async function handlePrevious(): Promise<void> {
    await cantina.sendTransport('previous');
  }

  async function handleNext(): Promise<void> {
    await cantina.sendTransport('next');
  }

  async function handleSetVolume(level: number): Promise<void> {
    await cantina.setVolume(level);
  }

  async function handleSetMute(muted: boolean): Promise<void> {
    await cantina.setMute(muted);
  }

  async function handleMockCast(source: SourceId): Promise<void> {
    await cantina.triggerMockCast(source);
  }

  async function handleToggleAvailability(source: SourceId, available: boolean): Promise<void> {
    await cantina.setMockAvailability(source, available);
  }
</script>

{#if appearance.theme === 'imperial'}
  <ImperialSpectrum playback={app?.playback ?? 'stopped'} />
{:else if appearance.theme !== 'hifi'}
  <LoungeAtmosphere playback={app?.playback ?? 'stopped'} />
{/if}

<div class="player-stage" data-theme={appearance.theme}>
  <TopBar>
    {#snippet start()}
      {#if appearance.theme === 'imperial'}
        <span class="imperial-pip" aria-hidden="true"></span>
      {:else if appearance.theme === 'hifi'}
        <svg class="hifi-emblem" viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="9.5" cy="12" r="5.5" fill="none" stroke="currentColor" stroke-width="1.6" />
          <circle cx="15.8" cy="9.5" r="3.2" fill="currentColor" opacity="0.82" />
          <line
            x1="3"
            y1="18.5"
            x2="21"
            y2="18.5"
            stroke="currentColor"
            stroke-width="1.3"
            opacity="0.45"
          />
        </svg>
      {/if}
      <span class="ui-topbar-title">Cantina</span>
      {#if cantina.mockMode}
        <span class="mode-tag">mock</span>
      {/if}
    {/snippet}

    {#snippet end()}
      <span class="conn" data-connected={cantina.connected ? 'true' : 'false'}>
        <span class="conn-indicator" aria-hidden="true"></span>
        {connLabel}
      </span>

      <AppearanceMenu />

      <IconButton href={resolve('/settings')} label="Settings">
        <Settings size={16} />
      </IconButton>
    {/snippet}
  </TopBar>

  <main class="shrine">
    <NowPlaying
      activeSource={app?.active_source ?? null}
      playback={app?.playback ?? 'stopped'}
      track={app?.track ?? null}
      connected={cantina.connected}
      theme={appearance.theme}
      {playFrom}
    />

    <div class="controls">
      <TransportControls
        playback={app?.playback ?? 'stopped'}
        capabilities={activeCapabilities}
        theme={appearance.theme}
        onPlayPause={handlePlayPause}
        onPrevious={handlePrevious}
        onNext={handleNext}
      />

      <VolumeControl
        volume={app?.volume ?? { level: 55, muted: false }}
        theme={appearance.theme}
        onSetVolume={handleSetVolume}
        onSetMute={handleSetMute}
      />
    </div>

    {#if cantina.lastError}
      <p class="error-banner" role="alert">{cantina.lastError}</p>
    {/if}
  </main>

  <div class="dock-wrap">
    {#if app}
      <SourceStrip
        activeSource={app.active_source}
        sources={app.sources}
        theme={appearance.theme}
        mockMode={cantina.mockMode}
        onMockCast={handleMockCast}
        onToggleAvailability={handleToggleAvailability}
      />
    {/if}
  </div>
</div>

<style>
  .player-stage {
    position: relative;
    z-index: 1;
    width: min(920px, 100%);
    min-height: calc(100dvh - 2 * clamp(1rem, 3vw, 2.25rem));
    display: grid;
    grid-template-rows: auto 1fr auto;
    /* minmax(0, …): keep long nowrap titles from widening the implicit auto column past the stage. */
    grid-template-columns: minmax(0, 1fr);
    align-items: center;
  }

  .imperial-pip {
    width: 9px;
    height: 9px;
    background: var(--accent);
    clip-path: polygon(25% 0, 100% 0, 100% 75%, 75% 100%, 0 100%, 0 25%);
  }

  .hifi-emblem {
    width: 1.2rem;
    height: 1.2rem;
    color: var(--accent);
  }

  .mode-tag {
    font-family: var(--font-mono);
    font-size: 0.64rem;
    text-transform: uppercase;
    letter-spacing: 0.08em;
    padding: 0.12rem 0.42rem;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    color: var(--fg-dim);
  }

  .conn {
    display: inline-flex;
    align-items: center;
    gap: 0.42rem;
    font-family: var(--font-mono);
    font-size: 0.68rem;
    text-transform: uppercase;
    letter-spacing: 0.11em;
    color: var(--fg-dim);
    margin-right: 0.25rem;
  }

  .conn-indicator {
    width: 6px;
    height: 6px;
    border-radius: var(--radius-full);
    background: var(--status-offline);
  }

  .conn[data-connected='true'] .conn-indicator {
    background: var(--accent);
    box-shadow: 0 0 8px var(--accent-glow);
  }

  .player-stage[data-theme='hifi'] .conn[data-connected='true'] .conn-indicator {
    background: var(--status-online);
    box-shadow: 0 0 8px color-mix(in oklch, var(--status-online) 55%, transparent);
  }

  .player-stage[data-theme='imperial'] .conn-indicator {
    width: 14px;
    height: 3px;
    border-radius: 0;
  }

  .player-stage[data-theme='imperial'] .conn[data-connected='true'] .conn-indicator {
    background: var(--source-airplay);
    box-shadow: 0 0 8px color-mix(in oklch, var(--source-airplay) 60%, transparent);
  }

  .shrine {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 1.25rem;
    width: min(520px, 100%);
    margin: 0 auto;
    padding-block: 1.25rem;
  }

  .controls {
    width: min(400px, 100%);
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 1.25rem;
  }

  .dock-wrap {
    width: 100%;
    min-height: 3.6rem;
    display: flex;
    align-items: flex-end;
  }

  .error-banner {
    margin: 0;
    padding: 0.6rem 0.9rem;
    border-radius: var(--radius-sm);
    font-size: 0.82rem;
    color: var(--status-offline);
    background: color-mix(in oklch, var(--status-offline) 12%, transparent);
    border: 1px solid color-mix(in oklch, var(--status-offline) 35%, transparent);
  }
</style>
