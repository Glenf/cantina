<script lang="ts">
  import { Eye, EyeOff } from '@lucide/svelte';
  import { Field, FieldError, FieldLabel } from '@ui-sdk/svelte/field';
  import {
    PasswordInput,
    PasswordInputControl,
    PasswordInputToggle,
  } from '@ui-sdk/svelte/password-input';

  interface Props {
    label?: string;
    ariaLabel?: string;
    value?: string;
    placeholder?: string;
    error?: string;
    disabled?: boolean;
    maxlength?: number;
    inputmode?: 'numeric' | 'text';
    autocomplete?: 'off' | 'current-password' | 'new-password';
  }

  let {
    label,
    ariaLabel,
    value = $bindable(''),
    placeholder,
    error = '',
    disabled = false,
    maxlength,
    inputmode,
    autocomplete = 'off',
  }: Props = $props();
</script>

<Field class="ui-field" {...(error ? { invalid: true } : {})}>
  {#if label}
    <FieldLabel class="ui-field-label">{label}</FieldLabel>
  {/if}
  <PasswordInput class="ui-password-wrap" bind:value {disabled} {autocomplete}>
    <PasswordInputControl
      class="ui-password-control"
      {placeholder}
      {maxlength}
      {inputmode}
      aria-label={ariaLabel}
    />
    <PasswordInputToggle class="ui-password-toggle" aria-label="Show value">
      {#snippet children(state)}
        {#if state.visible}
          <EyeOff size={15} aria-hidden="true" />
        {:else}
          <Eye size={15} aria-hidden="true" />
        {/if}
      {/snippet}
    </PasswordInputToggle>
  </PasswordInput>
  {#if error}
    <FieldError class="ui-field-error">{error}</FieldError>
  {/if}
</Field>
