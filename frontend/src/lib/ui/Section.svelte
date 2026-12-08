<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    title: string;
    caption?: string;
    actions?: Snippet;
    children: Snippet;
  }

  let { title, caption, actions, children }: Props = $props();
</script>

<section class="ui-section">
  <div class="ui-section-header">
    <div class="ui-section-heading">
      <h2 class="ui-section-title">{title}</h2>
      {#if caption}
        <p class="ui-section-caption">{caption}</p>
      {/if}
    </div>
    {#if actions}
      <div class="ui-section-actions">
        {@render actions()}
      </div>
    {/if}
  </div>
  <div class="ui-section-body">
    {@render children()}
  </div>
</section>
