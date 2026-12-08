<script lang="ts">
  import { X } from '@lucide/svelte';
  import {
    Dialog as UiDialog,
    DialogBackdrop,
    DialogClose,
    DialogContent,
    DialogDescription,
    DialogTitle,
  } from '@ui-sdk/svelte/dialog';
  import type { Snippet } from 'svelte';

  interface Props {
    open: boolean;
    title: string;
    description?: string;
    onClose: () => void;
    children: Snippet;
  }

  let { open, title, description, onClose, children }: Props = $props();
</script>

<UiDialog
  {open}
  onOpenChange={(next) => {
    if (!next) {
      onClose();
    }
  }}
>
  <DialogBackdrop class="ui-dialog-backdrop" />
  <DialogContent class="ui-dialog-content">
    <div class="ui-dialog-head">
      <div class="ui-dialog-head-text">
        <DialogTitle class="ui-dialog-title">{title}</DialogTitle>
        {#if description}
          <DialogDescription class="ui-dialog-desc">{description}</DialogDescription>
        {/if}
      </div>
      <DialogClose class="ui-dialog-x" aria-label="Close">
        <X size={16} aria-hidden="true" />
      </DialogClose>
    </div>
    {@render children()}
  </DialogContent>
</UiDialog>
