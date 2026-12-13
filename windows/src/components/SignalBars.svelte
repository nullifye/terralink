<!-- 0–3 bars for how well a peer is reached (worked out by the core from its route). -->
<script lang="ts">
  let { bars, title = '' }: { bars: number; title?: string } = $props()
  const color = $derived(bars >= 3 ? 'var(--success)' : bars === 2 ? 'var(--low)' : bars === 1 ? 'var(--critical)' : 'var(--text-3)')
</script>

<span class="bars" {title} aria-label="Signal {bars} of 3">
  {#each [1, 2, 3] as i}
    <span style="height:{3 + i * 3}px;background:{i <= bars ? color : 'var(--divider)'}"></span>
  {/each}
</span>

<style>
  .bars { display: inline-flex; align-items: flex-end; gap: 1.5px; height: 12px; }
  .bars span { width: 3px; border-radius: 1px; }
</style>
