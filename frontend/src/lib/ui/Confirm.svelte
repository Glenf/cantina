<script lang="ts">
  import {
    AlertDialog,
    AlertDialogBackdrop,
    AlertDialogClose,
    AlertDialogContent,
    AlertDialogDescription,
    AlertDialogTitle,
  } from '@ui-sdk/svelte/alert-dialog';

  interface Props {
    open: boolean;
    title: string;
    description: string;
    confirmLabel?: string;
    cancelLabel?: string;
    danger?: boolean;
    onConfirm: () => void;
    onCancel: () => void;
  }

  let {
    open,
    title,
    description,
    confirmLabel = 'Continue',
    cancelLabel = 'Cancel',
    danger = false,
    onConfirm,
    onCancel,
  }: Props = $props();
</script>

<AlertDialog
  {open}
  onOpenChange={(next, details) => {
    if (!next) {
      if (details.returnValue === 'confirm') {
        onConfirm();
      } else {
        onCancel();
      }
    }
  }}
>
  <AlertDialogBackdrop class="ui-dialog-backdrop" />
  <AlertDialogContent class="ui-dialog-content">
    <AlertDialogTitle class="ui-dialog-title">{title}</AlertDialogTitle>
    <AlertDialogDescription class="ui-dialog-desc">{description}</AlertDialogDescription>
    <div class="ui-dialog-actions">
      <AlertDialogClose class="ui-btn" data-variant="ghost">{cancelLabel}</AlertDialogClose>
      <AlertDialogClose
        class="ui-btn"
        data-variant={danger ? 'danger' : 'primary'}
        value="confirm"
      >
        {confirmLabel}
      </AlertDialogClose>
    </div>
  </AlertDialogContent>
</AlertDialog>
