<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    start: Snippet;
    end?: Snippet;
  }

  let { start, end }: Props = $props();
</script>

<header class="ui-topbar">
  <div class="ui-topbar-start">
    {@render start()}
  </div>
  {#if end}
    <div class="ui-topbar-end">
      {@render end()}
    </div>
  {/if}
</header>
