<!-- The Mac's mappin.circle.fill: a round-headed pin with a small hole, on a thin needle that
     narrows near its tip, inside a filled circle (the same drawing as the Android app). -->
<script lang="ts">
  let { size = 20, fill = 'var(--critical)', pin = '#fff' }: { size?: number; fill?: string; pin?: string } = $props()
</script>

<svg width={size} height={size} viewBox="-50 -50 100 100" aria-hidden="true">
  <circle r="50" fill={fill} />
  <polygon fill={pin} points="-3.25,-19 3.25,-19 3.25,22 2.2,29.6 -2.2,29.6 -3.25,22" />
  <circle cy="29.6" r="2.2" fill={pin} />
  <circle cy="-18.75" r="11.5" fill={pin} />
  <circle cx="-4.75" cy="-21.75" r="3.2" fill={fill} />
</svg>
