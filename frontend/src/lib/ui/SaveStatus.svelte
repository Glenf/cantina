<script lang="ts">
  import { Check, TriangleAlert } from '@lucide/svelte';
  import Button from '#lib/ui/Button.svelte';
  import type { SavePhase } from '#lib/ui/saver.svelte.ts';

  interface Props {
    phase: SavePhase;
    error?: string;
    onRetry?: () => void;
    onUndo?: () => void;
  }

  let { phase, error = '', onRetry, onUndo }: Props = $props();
</script>

<span class="ui-save-status" data-state={phase} role="status" aria-live="polite">
  {#if phase === 'edited'}
    <span class="ui-save-dot" aria-hidden="true"></span>
    <span>Enter to save</span>
  {:else if phase === 'saving'}
    <span>Saving…</span>
  {:else if phase === 'saved'}
    <Check size={14} aria-hidden="true" />
    <span>Saved</span>
  {:else if phase === 'failed'}
    <TriangleAlert size={14} aria-hidden="true" />
    <span>{error || 'Save failed'}</span>
    {#if onRetry}
      <Button variant="link" size="sm" onclick={onRetry}>Retry</Button>
    {/if}
    {#if onUndo}
      <Button variant="link" size="sm" onclick={onUndo}>Undo</Button>
    {/if}
  {/if}
</span>
