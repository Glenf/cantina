<script lang="ts">
  import type { SourceId } from '#lib/types/cantina.ts';

  interface Props {
    source: SourceId;
    size?: number;
  }

  let { source, size = 22 }: Props = $props();
</script>

{#if source === 'airplay'}
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" aria-hidden="true">
    <path
      d="M5 17H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-1"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
    />
    <path d="M12 14.5 17 20.5H7l5-6Z" fill="currentColor" />
  </svg>
{:else if source === 'bluetooth'}
  <svg width={size} height={size} viewBox="0 0 24 24" fill="none" aria-hidden="true">
    <path
      d="m7 7 10 10-5 5V2l5 5L7 17"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
    />
  </svg>
{/if}
