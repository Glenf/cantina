<script lang="ts">
  import { Button as UiButton } from '@ui-sdk/svelte/button';
  import type { Snippet } from 'svelte';

  interface Props {
    variant?: 'primary' | 'secondary' | 'ghost' | 'danger' | 'link';
    size?: 'md' | 'sm';
    type?: 'button' | 'submit' | 'reset';
    disabled?: boolean;
    ariaLabel?: string;
    class?: string;
    onclick?: (event: MouseEvent) => void | Promise<void>;
    children: Snippet;
  }

  let {
    variant = 'secondary',
    size = 'md',
    type = 'button',
    disabled = false,
    ariaLabel,
    class: className = '',
    onclick,
    children,
  }: Props = $props();
</script>

<UiButton
  class="ui-btn {className}"
  data-variant={variant}
  data-size={size}
  {type}
  {disabled}
  aria-label={ariaLabel}
  {...(onclick ? { onclick } : {})}
>
  {@render children()}
</UiButton>
