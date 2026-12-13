<!-- Shown only when the peer probably won't hear an alert (vibrate, silent, Do Not Disturb, volume 0). -->
<script lang="ts">
  import type { SoundMode } from '../lib/types'
  import Icon from './Icon.svelte'
  let { mode, quiet, label = '' }: { mode: SoundMode; quiet: boolean; label?: string } = $props()
</script>

{#if quiet}
  <span class="sound" title={label}>
    <Icon name={mode === 'vibrate' ? 'vibrate' : mode === 'doNotDisturb' ? 'moon' : 'muted'} size={13} label={label} />
  </span>
{/if}

<style>
  .sound { display: inline-flex; color: var(--low); }
</style>
