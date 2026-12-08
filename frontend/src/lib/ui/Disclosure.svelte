<script lang="ts">
  import { ChevronRight } from '@lucide/svelte';
  import {
    Collapsible,
    CollapsiblePanel,
    CollapsibleTrigger,
  } from '@ui-sdk/svelte/collapsible';
  import type { Snippet } from 'svelte';

  interface Props {
    label: string;
    open?: boolean;
    children: Snippet;
  }

  let { label, open = $bindable(false), children }: Props = $props();
</script>

<Collapsible class="ui-disclosure" bind:open>
  <CollapsibleTrigger class="ui-disclosure-trigger">
    <span class="ui-disclosure-chevron" aria-hidden="true">
      <ChevronRight size={14} />
    </span>
    <span>{label}</span>
  </CollapsibleTrigger>
  <CollapsiblePanel class="ui-disclosure-panel">
    {@render children()}
  </CollapsiblePanel>
</Collapsible>
