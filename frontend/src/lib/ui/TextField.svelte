<script lang="ts">
  import { Field, FieldDescription, FieldError, FieldLabel } from '@ui-sdk/svelte/field';
  import { Input } from '@ui-sdk/svelte/input';

  interface Props {
    label?: string;
    ariaLabel?: string;
    value?: string;
    placeholder?: string;
    description?: string;
    error?: string;
    maxlength?: number;
    disabled?: boolean;
    autocomplete?: AutoFill;
    oninput?: () => void;
    onkeydown?: (event: KeyboardEvent) => void;
    onblur?: (event: FocusEvent) => void;
  }

  let {
    label,
    ariaLabel,
    value = $bindable(''),
    placeholder,
    description,
    error = '',
    maxlength,
    disabled = false,
    autocomplete,
    oninput,
    onkeydown,
    onblur,
  }: Props = $props();
</script>

<Field class="ui-field" {...(error ? { invalid: true } : {})}>
  {#if label}
    <FieldLabel class="ui-field-label">{label}</FieldLabel>
  {/if}
  <Input
    class="ui-input"
    bind:value
    {placeholder}
    {maxlength}
    {disabled}
    {autocomplete}
    aria-label={ariaLabel}
    {...(onkeydown ? { onkeydown } : {})}
    {...(onblur ? { onblur } : {})}
    onValueChange={() => {
      oninput?.();
    }}
  />
  {#if description}
    <FieldDescription class="ui-field-desc">{description}</FieldDescription>
  {/if}
  {#if error}
    <FieldError class="ui-field-error">{error}</FieldError>
  {/if}
</Field>
