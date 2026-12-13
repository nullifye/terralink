<!-- WinUI ContentDialog: centred over a smoke backdrop, title, content, and a footer with the
     primary (accent) button on the left of the close button. Esc closes. -->
<script lang="ts">
  import type { Snippet } from 'svelte'
  let {
    title, width = 448, onclose, children, footer,
  }: { title?: string; width?: number; onclose: () => void; children: Snippet; footer?: Snippet } = $props()

  function key(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.stopPropagation()
      onclose()
    }
  }
</script>

<svelte:window onkeydown={key} />

<div class="smoke" role="presentation">
  <div class="dialog" role="dialog" aria-modal="true" aria-label={title} style="width:{width}px">
    <div class="content scroll">
      {#if title}<h2 class="subtitle">{title}</h2>{/if}
      {@render children()}
    </div>
    {#if footer}
      <div class="footer">{@render footer()}</div>
    {/if}
  </div>
</div>

<style>
  .smoke {
    position: fixed;
    inset: 0;
    z-index: 50;
    display: grid;
    place-items: center;
    background: var(--smoke);
    animation: fade 0.12s ease-out;
  }
  .dialog {
    display: flex;
    flex-direction: column;
    max-width: calc(100vw - 48px);
    max-height: calc(100vh - 48px);
    border: 1px solid var(--layer-stroke);
    border-radius: var(--radius-lg);
    background: var(--dialog);
    box-shadow: var(--shadow-dialog);
    overflow: hidden;
    animation: rise 0.18s cubic-bezier(0.1, 0.9, 0.2, 1);
  }
  .content {
    padding: 24px;
    min-height: 0;
  }
  h2 {
    margin: 0 0 12px;
  }
  .footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 24px;
    border-top: 1px solid var(--card-stroke);
    background: var(--dialog-footer);
  }
  .footer :global(.btn) {
    flex: 1;
  }
  @keyframes fade { from { opacity: 0; } }
  @keyframes rise { from { opacity: 0; transform: scale(1.05); } }
</style>
