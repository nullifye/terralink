<!-- A profile icon: a white glyph on its colour's circle. When none is set (0) it shows
     `children`, the place's usual look. -->
<script lang="ts">
  import type { Snippet } from 'svelte'
  import { AVATAR_COLORS, AVATAR_ICONS, avatarParts } from '../lib/avatars'
  import ProfileGlyph from './ProfileGlyph.svelte'
  let { value, size = 28, children = undefined }: { value: number | null | undefined; size?: number; children?: Snippet } = $props()
  const parts = $derived(avatarParts(value))
</script>

{#if parts}
  <span class="avatar" style="width:{size}px;height:{size}px;background:{AVATAR_COLORS[parts.color].color}"
    title={AVATAR_ICONS[parts.icon].label}>
    <ProfileGlyph icon={parts.icon} size={Math.round(size * 0.56)} />
  </span>
{:else if children}
  {@render children()}
{/if}

<style>
  .avatar {
    display: grid;
    place-items: center;
    flex: none;
    border-radius: 50%;
    color: #fff;
  }
</style>
