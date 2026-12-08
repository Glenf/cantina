<script lang="ts">
  import { Button as UiButton } from '@ui-sdk/svelte/button';
  import type { Snippet } from 'svelte';

  interface Props {
    href?: string;
    label: string;
    title?: string;
    disabled?: boolean;
    onclick?: (event: MouseEvent) => void | Promise<void>;
    children: Snippet;
  }

  let { href, label, title = label, disabled = false, onclick, children }: Props = $props();
</script>

{#if href !== undefined}
  <!-- Callers pass paths produced by $app/paths resolve(). -->
  <!-- eslint-disable-next-line svelte/no-navigation-without-resolve -->
  <a class="ui-icon-btn" {href} aria-label={label} {title}>
    <span class="ui-icon-btn-inner">
      {@render children()}
    </span>
  </a>
{:else}
  <UiButton
    class="ui-icon-btn"
    aria-label={label}
    {title}
    {disabled}
    {...(onclick ? { onclick } : {})}
  >
    <span class="ui-icon-btn-inner">
      {@render children()}
    </span>
  </UiButton>
{/if}
