<script lang="ts">
  import { X } from '@lucide/svelte';
  import {
    Toast,
    ToastClose,
    ToastDescription,
    ToastRegion,
    ToastTitle,
  } from '@ui-sdk/svelte/toast';
</script>

<ToastRegion class="ui-toast-region" aria-label="Notifications">
  <Toast class="ui-toast">
    <div class="ui-toast-body">
      <ToastTitle class="ui-toast-title" />
      <ToastDescription class="ui-toast-desc" />
    </div>
    <ToastClose class="ui-toast-close" aria-label="Dismiss">
      <X size={14} aria-hidden="true" />
    </ToastClose>
  </Toast>
</ToastRegion>
