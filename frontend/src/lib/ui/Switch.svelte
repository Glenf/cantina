<script lang="ts">
  import { Switch as UiSwitch, SwitchThumb } from '@ui-sdk/svelte/switch';

  interface Props {
    label: string;
    checked?: boolean;
    disabled?: boolean;
    onCheckedChange?: (checked: boolean) => void;
  }

  let { label, checked = $bindable(false), disabled = false, onCheckedChange }: Props = $props();
</script>

<label class="ui-switch-label">
  <UiSwitch
    class="ui-switch"
    bind:checked
    {disabled}
    onCheckedChange={(next) => {
      onCheckedChange?.(next);
    }}
  >
    <SwitchThumb class="ui-switch-thumb" />
  </UiSwitch>
  <span>{label}</span>
</label>
