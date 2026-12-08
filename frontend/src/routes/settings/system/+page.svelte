<script lang="ts">
  import { toast } from '@ui-sdk/svelte/toast';
  import DeviceDetails from '#lib/components/DeviceDetails.svelte';
  import { describeSettingsError, settingsStore } from '#lib/state/settings.svelte.ts';
  import { CantinaRequestError } from '#lib/state/transport.ts';
  import Button from '#lib/ui/Button.svelte';
  import Dialog from '#lib/ui/Dialog.svelte';
  import PasswordField from '#lib/ui/PasswordField.svelte';
  import Row from '#lib/ui/Row.svelte';
  import Section from '#lib/ui/Section.svelte';

  let pinDialogOpen = $state(false);
  let currentPin = $state('');
  let newPin = $state('');
  let repeatPin = $state('');
  let pinError = $state('');
  let pinSaving = $state(false);

  function openPinDialog(): void {
    currentPin = '';
    newPin = '';
    repeatPin = '';
    pinError = '';
    pinDialogOpen = true;
  }

  async function submitPin(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    pinError = '';
    if (newPin !== repeatPin) {
      pinError = 'PINs do not match.';
      currentPin = '';
      newPin = '';
      repeatPin = '';
      return;
    }

    pinSaving = true;
    try {
      await settingsStore.changePin(currentPin, newPin);
      pinDialogOpen = false;
      toast('PIN changed', {
        description: 'Other devices must enter the new PIN.',
      });
    } catch (error) {
      const code = error instanceof CantinaRequestError ? error.problem?.code : undefined;
      if (code === 'wrong_pin') {
        pinError = 'The current PIN is wrong.';
      } else if (code === 'locked') {
        pinError = 'Too many wrong PINs. Try again later.';
      } else if (code === 'invalid_request') {
        pinError = 'The new PIN must be 4 to 8 digits.';
      } else {
        pinError = describeSettingsError(error);
      }
    } finally {
      pinSaving = false;
      currentPin = '';
      newPin = '';
      repeatPin = '';
    }
  }
</script>

<DeviceDetails onExpired={() => void settingsStore.refresh()} showNetworks={false} />

<Section title="Security" caption="Protects settings on this Cantina.">
  <Row label="Settings PIN">
    <Button variant="secondary" size="sm" onclick={openPinDialog}>Change PIN…</Button>
  </Row>
</Section>

<Dialog
  open={pinDialogOpen}
  title="Change settings PIN"
  description="Use 4 to 8 digits. Other devices will need to enter the new PIN."
  onClose={() => {
    pinDialogOpen = false;
  }}
>
  <form class="dialog-form" onsubmit={submitPin}>
    <PasswordField
      label="Current PIN"
      inputmode="numeric"
      autocomplete="current-password"
      maxlength={8}
      placeholder="Current PIN"
      disabled={pinSaving}
      bind:value={currentPin}
    />
    <PasswordField
      label="New PIN"
      inputmode="numeric"
      autocomplete="new-password"
      maxlength={8}
      placeholder="4 to 8 digits"
      disabled={pinSaving}
      bind:value={newPin}
    />
    <PasswordField
      label="Repeat new PIN"
      inputmode="numeric"
      autocomplete="new-password"
      maxlength={8}
      placeholder="Repeat new PIN"
      disabled={pinSaving}
      bind:value={repeatPin}
    />
    {#if pinError}
      <p class="error" role="alert">{pinError}</p>
    {/if}
    <div class="ui-dialog-actions">
      <Button
        variant="ghost"
        disabled={pinSaving}
        onclick={() => {
          pinDialogOpen = false;
        }}
      >
        Cancel
      </Button>
      <Button type="submit" variant="primary" disabled={pinSaving}>
        {pinSaving ? 'Changing…' : 'Change PIN'}
      </Button>
    </div>
  </form>
</Dialog>

<style>
  .dialog-form {
    display: flex;
    flex-direction: column;
    gap: 0.85rem;
  }

  .error {
    margin: 0;
    font-size: 0.85rem;
    color: var(--status-error);
  }
</style>
