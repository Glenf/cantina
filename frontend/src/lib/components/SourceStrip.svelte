<script lang="ts">
  import { Button } from '@ui-sdk/svelte/button';
  import { Power } from '@lucide/svelte';
  import SourceIcon from '#lib/components/SourceIcon.svelte';
  import type { SourceId, SourceStatus } from '#lib/types/cantina.ts';
  import { SOURCE_LABELS, SOURCE_ORDER } from '#lib/types/cantina.ts';

  interface Props {
    activeSource: SourceId | null;
    sources: Record<SourceId, SourceStatus>;
    theme: string;
    mockMode: boolean;
    onMockCast: (source: SourceId) => Promise<void>;
    onToggleAvailability: (source: SourceId, available: boolean) => Promise<void>;
  }

  let { activeSource, sources, theme, mockMode, onMockCast, onToggleAvailability }: Props =
    $props();

  function describeSource(source: SourceId): string {
    const status = sources[source];
    const label = SOURCE_LABELS[source];
    if (!status.enabled) {
      return `${label} — Off`;
    }
    if (!status.available) {
      return `${label} — Offline`;
    }
    if (activeSource === source) {
      return `${label} — ${status.state}`;
    }
    return `${label} — Ready`;
  }
</script>

<footer class="source-strip" data-theme={theme} aria-label="Audio sources">
  {#each SOURCE_ORDER as source (source)}
    {@const status = sources[source]}
    {@const isActive = activeSource === source}
    {@const title = describeSource(source)}
    <div
      class="source-slot"
      data-source={source}
      data-active={isActive ? 'true' : 'false'}
      data-available={status.available && status.enabled ? 'true' : 'false'}
      style:--source-color="var(--source-{source})"
      {title}
    >
      <span class="source-frame" role="img" aria-label={title}>
        <span class="source-badge">
          <SourceIcon {source} size={theme === 'imperial' ? 21 : 22} />
          <span class="status-indicator" aria-hidden="true"></span>
        </span>
      </span>

      {#if mockMode}
        <div class="mock-actions">
          <Button
            class="mock-btn"
            disabled={!status.available}
            onclick={() => onMockCast(source)}
          >
            Cast
          </Button>
          <Button
            class="mock-icon-btn"
            aria-label={status.available
              ? `Simulate ${SOURCE_LABELS[source]} offline`
              : `Bring ${SOURCE_LABELS[source]} online`}
            onclick={() => onToggleAvailability(source, !status.available)}
          >
            <Power size={12} />
          </Button>
        </div>
      {/if}
    </div>
  {/each}
</footer>

<style>
  .source-strip {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 1.25rem 2.75rem;
    width: min(560px, 100%);
    margin: 0 auto;
    padding-top: 1rem;
    border-top: 1px solid var(--border-subtle);
  }

  .source-strip[data-theme='imperial'] {
    gap: 1.25rem 2.25rem;
  }

  .source-slot {
    display: inline-flex;
    align-items: center;
    gap: 0.55rem;
  }

  .source-frame {
    display: inline-flex;
    color: var(--fg-muted);
    transition:
      color var(--transition-fast),
      background var(--transition-fast);
  }

  .source-badge {
    display: inline-flex;
    flex-direction: column;
    align-items: center;
    gap: 0.42rem;
    transition:
      opacity var(--transition-fast),
      filter var(--transition-fast);
  }

  .source-slot[data-available='true'][data-active='false'] .source-badge {
    opacity: 0.72;
  }

  .source-slot[data-available='false'] .source-badge {
    color: var(--fg-dim);
    opacity: 0.46;
  }

  .source-slot[data-active='true'] .source-frame {
    color: var(--source-color);
  }

  .status-indicator {
    width: 6px;
    height: 6px;
    border-radius: var(--radius-full);
    background: var(--border-strong);
    transition:
      width var(--transition-fast),
      background var(--transition-fast),
      box-shadow var(--transition-fast);
  }

  .source-slot[data-available='false'] .status-indicator {
    background: var(--status-offline);
    opacity: 1;
  }

  .source-slot[data-active='true'] .status-indicator {
    width: 18px;
    background: currentColor;
    box-shadow: 0 0 8px currentColor;
  }

  /* Imperial: chamfered cut-corner receiver bays matching switches and scope */
  .source-strip[data-theme='imperial'] .source-frame {
    padding: 1px;
    background: var(--border-strong);
    clip-path: polygon(
      9px 0,
      100% 0,
      100% calc(100% - 9px),
      calc(100% - 9px) 100%,
      0 100%,
      0 9px
    );
  }

  .source-strip[data-theme='imperial'] .source-badge {
    opacity: 1;
    padding: 0.5rem 0.85rem 0.38rem;
    background: var(--bg-elevated);
    clip-path: polygon(
      8px 0,
      100% 0,
      100% calc(100% - 8px),
      calc(100% - 8px) 100%,
      0 100%,
      0 8px
    );
  }

  .source-strip[data-theme='imperial'] .source-slot[data-available='false'] .source-frame {
    background: var(--border-subtle);
    color: var(--fg-dim);
  }

  .source-strip[data-theme='imperial'] .source-slot[data-available='false'] .source-badge {
    opacity: 0.58;
  }

  .source-strip[data-theme='imperial'] .source-slot[data-active='true'] .source-frame {
    background: color-mix(in oklch, var(--source-color) 65%, transparent);
  }

  .source-strip[data-theme='imperial'] .source-slot[data-active='true'] .source-badge {
    background: color-mix(in oklch, var(--source-color) 10%, var(--bg-elevated));
  }

  .source-strip[data-theme='imperial'] .status-indicator {
    width: 16px;
    height: 2px;
    border-radius: 0;
  }

  .source-strip[data-theme='imperial'] .source-slot[data-available='true'] .status-indicator {
    background: color-mix(in oklch, var(--accent) 55%, var(--border-strong));
  }

  .source-strip[data-theme='imperial'] .source-slot[data-active='true'] .status-indicator {
    width: 24px;
    background: currentColor;
  }

  .mock-actions {
    display: inline-flex;
    align-items: center;
    gap: 0.28rem;
  }

  .mock-actions :global(.mock-btn) {
    padding: 0.2rem 0.5rem;
    font-size: 0.68rem;
    font-weight: 600;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-strong);
    background: var(--bg-elevated);
    color: var(--fg);
    cursor: pointer;
  }

  .mock-actions :global(.mock-btn:hover:not(:disabled)) {
    background: var(--bg-surface-hover);
  }

  .mock-actions :global(.mock-btn:disabled) {
    opacity: 0.35;
    cursor: not-allowed;
  }

  .mock-actions :global(.mock-icon-btn) {
    width: 1.55rem;
    height: 1.55rem;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: transparent;
    color: var(--fg-dim);
    display: inline-grid;
    place-items: center;
    cursor: pointer;
  }

  .mock-actions :global(.mock-icon-btn:hover) {
    color: var(--fg);
    border-color: var(--border-strong);
  }
</style>
