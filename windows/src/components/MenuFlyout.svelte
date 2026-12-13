<!-- WinUI MenuFlyout at a point (a button's corner or the mouse). Closes on outside click or Esc. -->
<script lang="ts">
  import Icon, { type IconName } from './Icon.svelte'
  export interface MenuItem { label: string; icon?: IconName; danger?: boolean; disabled?: boolean; action: () => void }
  let { items, x, y, onclose }: { items: MenuItem[]; x: number; y: number; onclose: () => void } = $props()
  let el: HTMLDivElement | undefined = $state()
  let pos = $state({ left: 0, top: 0 })

  $effect(() => {
    const w = el?.offsetWidth ?? 200, h = el?.offsetHeight ?? 100
    pos = { left: Math.min(x, window.innerWidth - w - 8), top: y + h > window.innerHeight - 8 ? Math.max(8, y - h) : y }
  })
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onclose()} />

<div class="catcher" role="presentation" onpointerdown={onclose} oncontextmenu={(e) => { e.preventDefault(); onclose() }}></div>
<div class="flyout" role="menu" bind:this={el} style="left:{pos.left}px;top:{pos.top}px">
  {#each items as item}
    <button role="menuitem" class="item" class:danger={item.danger} disabled={item.disabled}
      onclick={() => { onclose(); item.action() }}>
      {#if item.icon}<Icon name={item.icon} size={16} />{/if}
      <span>{item.label}</span>
    </button>
  {/each}
</div>

<style>
  .catcher { position: fixed; inset: 0; z-index: 40; }
  .flyout {
    position: fixed;
    z-index: 41;
    min-width: 200px;
    padding: 4px 0;
    border: 1px solid var(--layer-stroke);
    border-radius: var(--radius-lg);
    background: var(--flyout);
    box-shadow: var(--shadow-flyout);
    animation: open 0.15s cubic-bezier(0.1, 0.9, 0.2, 1);
  }
  .item {
    display: flex;
    align-items: center;
    gap: 12px;
    width: calc(100% - 8px);
    margin: 0 4px;
    padding: 0 12px;
    height: 32px;
    border: 0;
    border-radius: var(--radius);
    background: none;
    text-align: left;
  }
  .item:hover:not(:disabled) { background: var(--subtle-hover); }
  .item:disabled { color: var(--text-disabled); }
  .danger { color: var(--critical); }
  @keyframes open { from { opacity: 0; transform: translateY(-6px); } }
</style>
