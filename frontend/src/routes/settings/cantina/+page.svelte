<script lang="ts">
  import { toast } from '@ui-sdk/svelte/toast';
  import { onDestroy } from 'svelte';
  import { beforeNavigate } from '$app/navigation';
  import AudioOutputSettings from '#lib/components/AudioOutputSettings.svelte';
  import { cantina } from '#lib/state/cantina.svelte.ts';
  import {
    describeSettingsError,
    settingsStore,
    validateDeviceName,
  } from '#lib/state/settings.svelte.ts';
  import Row from '#lib/ui/Row.svelte';
  import SaveStatus from '#lib/ui/SaveStatus.svelte';
  import { createSaver } from '#lib/ui/saver.svelte.ts';
  import Section from '#lib/ui/Section.svelte';
  import TextField from '#lib/ui/TextField.svelte';

  const savedName = $derived(settingsStore.view?.device_name ?? '');
  let draft = $state(settingsStore.view?.device_name ?? '');
  let dirty = $state(false);

  // Sync draft when server view loads or updates while not actively editing.
  $effect(() => {
    if (!dirty) {
      draft = savedName;
    }
  });

  const validationError = $derived(dirty ? (validateDeviceName(draft) ?? '') : '');
  const isPlaying = $derived(cantina.state?.playback === 'playing');

  const saver = createSaver<string>(async (value) => {
    await settingsStore.patch({ device_name: value });
    dirty = false;
    toast('Name saved', {
      description: 'Phones may show the old name in AirPlay for a while.',
    });
  }, describeSettingsError);

  onDestroy(() => {
    saver.dispose();
  });

  function handleInput(): void {
    if (draft === savedName) {
      dirty = false;
      saver.reset();
    } else {
      dirty = true;
      saver.markEdited();
    }
  }

  function revert(): void {
    draft = savedName;
    dirty = false;
    saver.reset();
  }

  async function commit(): Promise<void> {
    if (!dirty || draft === savedName) {
      dirty = false;
      saver.reset();
      return;
    }
    if (validateDeviceName(draft) !== null) {
      return;
    }
    await saver.commit(draft);
  }

  function handleKeyDown(event: KeyboardEvent): void {
    if (event.key === 'Enter') {
      event.preventDefault();
      void commit();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      revert();
    }
  }

  beforeNavigate(() => {
    if (dirty && validateDeviceName(draft) === null) {
      void commit();
    }
  });
</script>

<p class="save-note">Changes save immediately when you press Enter or leave a field.</p>

<Section title="Identity" caption="Shown in AirPlay on your phones.">
  {#snippet actions()}
    <SaveStatus
      phase={saver.phase}
      error={saver.error}
      onRetry={() => void saver.retry()}
      onUndo={revert}
    />
  {/snippet}

  <Row label="Name">
    <TextField
      bind:value={draft}
      maxlength={50}
      placeholder="Cantina"
      ariaLabel="Name"
      error={validationError}
      oninput={handleInput}
      onkeydown={handleKeyDown}
      onblur={() => void commit()}
    />
  </Row>

  {#if isPlaying}
    <p class="playing-warn">
      Playing now — saving a new name restarts AirPlay briefly.
    </p>
  {/if}
</Section>

<AudioOutputSettings onExpired={() => void settingsStore.refresh()} />

<style>
  .save-note {
    margin: 0;
    font-size: 0.78rem;
    color: var(--fg-dim);
  }

  .playing-warn {
    margin: 0;
    padding: 0.55rem 1.1rem 0.85rem;
    border-top: 1px solid var(--border-subtle);
    font-size: 0.8rem;
    color: var(--status-warn);
  }
</style>
