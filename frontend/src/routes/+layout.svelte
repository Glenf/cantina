<script lang="ts">
  import '@ui-sdk/core/web.css';
  import '../app.css';
  import '#lib/ui/ui.css';
  import type { Snippet } from 'svelte';

  interface Props {
    children: Snippet;
  }

  let { children }: Props = $props();
</script>

<div class="shell">
  {@render children()}
</div>

<style>
  .shell {
    min-height: 100dvh;
    display: grid;
    place-items: center;
    padding: clamp(1rem, 3vw, 2.25rem);
  }
</style>
