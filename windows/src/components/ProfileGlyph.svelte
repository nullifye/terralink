<!-- A profile icon's glyph (Material, as on Android), drawn in the current text colour. -->
<script lang="ts">
  import { AVATAR_ICONS } from '../lib/avatars'
  let { icon, size = 18 }: { icon: number; size?: number } = $props()
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
  {#each AVATAR_ICONS[icon]?.paths ?? [] as d}<path {d} />{/each}
</svg>
