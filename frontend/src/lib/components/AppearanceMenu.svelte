<script lang="ts">
  import { Check, Moon, Palette, Sun } from '@lucide/svelte';
  import { appearance, MODES } from '#lib/state/appearance.svelte.ts';
  import { THEMES } from '#lib/themes/index.ts';

  let open = $state(false);
  let container: HTMLDivElement | undefined = $state();

  function handleWindowPointerDown(event: PointerEvent): void {
    if (!open || !container) {
      return;
    }
    const target = event.target as Node | null;
    if (target !== null && !container.contains(target)) {
      open = false;
    }
  }

  function handleWindowKeyDown(event: KeyboardEvent): void {
    if (open && event.key === 'Escape') {
      open = false;
    }
  }
</script>

<svelte:window onpointerdown={handleWindowPointerDown} onkeydown={handleWindowKeyDown} />

<div class="appearance-wrap" data-theme={appearance.theme} bind:this={container}>
  <button
    type="button"
    class="trigger"
    aria-label="Appearance"
    aria-haspopup="dialog"
    aria-expanded={open}
    title="Appearance"
    onclick={() => {
      open = !open;
    }}
  >
    <span class="trigger-inner">
      <Palette size={16} />
    </span>
  </button>

  {#if open}
    <div class="popover" role="dialog" aria-label="Appearance">
      <div class="group">
        <span class="group-label">Theme</span>
        <div class="theme-list" role="radiogroup" aria-label="Theme">
          {#each THEMES as item (item.id)}
            {@const selected = appearance.theme === item.id}
            <button
              type="button"
              role="radio"
              aria-checked={selected}
              class="theme-option"
              data-selected={selected ? 'true' : 'false'}
              onclick={() => appearance.setTheme(item.id)}
            >
              <span class="swatch" style:background={item.swatch} aria-hidden="true"></span>
              <span class="option-label">{item.label}</span>
              {#if selected}
                <Check size={14} class="check" />
              {/if}
            </button>
          {/each}
        </div>
      </div>

      <div class="group">
        <span class="group-label">Mode</span>
        <div class="mode-row" role="radiogroup" aria-label="Mode">
          {#each MODES as item (item.id)}
            {@const selected = appearance.mode === item.id}
            <button
              type="button"
              role="radio"
              aria-checked={selected}
              class="mode-option"
              data-selected={selected ? 'true' : 'false'}
              onclick={() => appearance.setMode(item.id)}
            >
              {#if item.id === 'dark'}
                <Moon size={13} />
              {:else}
                <Sun size={13} />
              {/if}
              <span>{item.label}</span>
            </button>
          {/each}
        </div>
        {#if appearance.mode === undefined}
          <span class="mode-note">
            Following device · {appearance.resolvedMode === 'dark' ? 'Dark' : 'Light'}
          </span>
        {/if}
      </div>
    </div>
  {/if}
</div>

<style>
  .appearance-wrap {
    position: relative;
    display: inline-flex;
  }

  .trigger {
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--fg-muted);
    cursor: pointer;
    display: inline-flex;
  }

  .trigger-inner {
    width: 2.1rem;
    height: 2.1rem;
    display: inline-grid;
    place-items: center;
    border-radius: var(--radius-full);
    transition:
      color var(--transition-fast),
      background var(--transition-fast),
      border-color var(--transition-fast);
  }

  .trigger:hover .trigger-inner {
    color: var(--fg);
    background: var(--bg-surface-hover);
  }

  .appearance-wrap[data-theme='hifi'] .trigger-inner {
    width: 2rem;
    height: 2rem;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
  }

  .appearance-wrap[data-theme='hifi'] .trigger:hover .trigger-inner {
    border-color: var(--accent);
    background: var(--bg-surface-hover);
  }

  .appearance-wrap[data-theme='imperial'] .trigger {
    padding: 1px;
    background: var(--border-strong);
    clip-path: polygon(
      6px 0,
      100% 0,
      100% calc(100% - 6px),
      calc(100% - 6px) 100%,
      0 100%,
      0 6px
    );
    transition: background var(--transition-fast);
  }

  .appearance-wrap[data-theme='imperial'] .trigger:hover {
    background: var(--accent);
    color: var(--fg);
  }

  .appearance-wrap[data-theme='imperial'] .trigger-inner {
    width: 1.95rem;
    height: 1.95rem;
    border-radius: 0;
    background: var(--bg-elevated);
    clip-path: polygon(
      5px 0,
      100% 0,
      100% calc(100% - 5px),
      calc(100% - 5px) 100%,
      0 100%,
      0 5px
    );
  }

  .popover {
    position: absolute;
    top: calc(100% + 0.5rem);
    right: 0;
    z-index: 60;
    width: 14.5rem;
    padding: 0.85rem;
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
    border-radius: var(--radius-md);
    background: var(--bg-elevated);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow-card);
    color: var(--fg);
    text-align: left;
  }

  .group {
    display: flex;
    flex-direction: column;
    gap: 0.42rem;
  }

  .group-label {
    font-family: var(--font-mono);
    font-size: 0.66rem;
    letter-spacing: 0.1em;
    text-transform: uppercase;
    color: var(--fg-dim);
  }

  .theme-list {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }

  .theme-option {
    display: flex;
    align-items: center;
    gap: 0.55rem;
    width: 100%;
    padding: 0.46rem 0.55rem;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--fg-muted);
    font-size: 0.84rem;
    font-weight: 500;
    cursor: pointer;
    text-align: left;
    transition:
      background var(--transition-fast),
      color var(--transition-fast),
      border-color var(--transition-fast);
  }

  .theme-option:hover {
    background: var(--bg-surface);
    color: var(--fg);
  }

  .theme-option[data-selected='true'] {
    background: var(--bg-surface);
    border-color: oklch(from var(--accent) l c h / 0.45);
    color: var(--fg);
  }

  .swatch {
    width: 0.55rem;
    height: 0.55rem;
    border-radius: var(--radius-full);
    flex-shrink: 0;
  }

  .option-label {
    flex: 1;
  }

  .theme-option :global(.check) {
    color: var(--accent);
    flex-shrink: 0;
  }

  .mode-row {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 0.35rem;
    padding: 0.22rem;
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    border: 1px solid var(--border-subtle);
  }

  .mode-option {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 0.38rem;
    padding: 0.38rem 0.5rem;
    border: 0;
    border-radius: calc(var(--radius-sm) - 2px);
    background: transparent;
    color: var(--fg-muted);
    font-size: 0.78rem;
    font-weight: 600;
    cursor: pointer;
    transition:
      background var(--transition-fast),
      color var(--transition-fast);
  }

  .mode-note {
    font-size: 0.72rem;
    color: var(--fg-dim);
  }

  .mode-option:hover {
    color: var(--fg);
  }

  .mode-option[data-selected='true'] {
    background: var(--bg-elevated);
    color: var(--fg);
    box-shadow: 0 1px 4px oklch(from var(--shadow-ink) l c h / 0.22);
  }
</style>
