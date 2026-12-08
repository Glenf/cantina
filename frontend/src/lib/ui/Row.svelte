<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    label: string;
    description?: string;
    children: Snippet;
  }

  let { label, description, children }: Props = $props();
</script>

<div class="ui-row">
  <div class="ui-row-label">
    <span>{label}</span>
    {#if description}
      <span class="ui-row-desc">{description}</span>
    {/if}
  </div>
  <div class="ui-row-control">
    {@render children()}
  </div>
</div>
