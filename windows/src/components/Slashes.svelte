<!-- `count` slashes rising left to right: / sent, // delivered, /// read (as on the Mac and Android). -->
<script lang="ts">
  let { count, color }: { count: number; color: string } = $props()
  const heights = [0.5, 0.75, 1]
  const h = 11, gap = 3.5, lean = 0.4, line = 1.5
  const pad = line / 2
  const full = h - 2 * pad
  const width = $derived(gap * (count - 1) + h * lean + line)
</script>

<svg width={width} height={h} viewBox="0 0 {width} {h}" aria-hidden="true">
  {#each heights.slice(0, count) as k, i}
    <line x1={pad + i * gap} y1={h - pad} x2={pad + i * gap + full * k * lean} y2={h - pad - full * k}
      stroke={color} stroke-width={line} stroke-linecap="round" />
  {/each}
</svg>
