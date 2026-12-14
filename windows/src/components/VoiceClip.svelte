<!-- A voice message in its bubble: play/pause, the 40-bar waveform (played part in the accent
     colour) and the length, counting down while it plays. One clip plays at a time. -->
<script lang="ts">
  import { minSec } from '../lib/format'
  import type { VoiceInfo } from '../lib/types'
  import { player } from '../lib/voice.svelte'
  import Icon from './Icon.svelte'
  let { id, voice }: { id: string; voice: VoiceInfo } = $props()

  const current = $derived(player.current?.id === id ? player.current : null)
  const playing = $derived(!!current?.playing)
  const progress = $derived(current && voice.durationMs > 0 ? Math.min(1, current.positionMs / voice.durationMs) : 0)
  const label = $derived(
    current
      ? minSec(Math.ceil(Math.max(0, voice.durationMs - current.positionMs) / 1000))
      : minSec(Math.round(voice.durationMs / 1000)),
  )
  const bars = $derived(voice.waveform.length ? voice.waveform : new Array<number>(40).fill(0))
</script>

<div class="voice">
  <button class="play" disabled={player.loading === id} aria-label={playing ? 'Pause' : 'Play voice message'}
    title={playing ? 'Pause' : 'Play'} onclick={() => player.toggle(id)}>
    <Icon name={playing ? 'pause' : 'play'} size={16} />
  </button>
  <div class="wave" aria-hidden="true">
    {#each bars as b, i}
      <span class="bar" class:done={i / bars.length < progress} style="height:{Math.max(10, (b / 255) * 100)}%"></span>
    {/each}
  </div>
  <span class="time caption mono" aria-label="Length {label}">{label}</span>
</div>

<style>
  .voice {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 240px;
  }
  .play {
    display: grid;
    place-items: center;
    flex: none;
    width: 32px;
    height: 32px;
    border: 0;
    border-radius: 50%;
    background: var(--accent);
    color: var(--on-accent);
  }
  .play:hover:not(:disabled) { background: var(--accent-hover); }
  .play:disabled { opacity: 0.6; }
  .wave {
    flex: 1;
    display: flex;
    align-items: center;
    gap: 2px;
    height: 28px;
  }
  .bar {
    flex: 1;
    min-width: 2px;
    border-radius: 1px;
    background: color-mix(in srgb, var(--text-2) 40%, transparent);
  }
  .bar.done { background: var(--accent); }
  .time {
    flex: none;
    min-width: 32px;
    text-align: right;
    color: var(--text-2);
  }
</style>
