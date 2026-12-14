<!-- The message box: grows to six lines, Enter sends, Shift+Enter adds a line. In the Emergency
     Channel it has the "Share my location" pin. Disabled in a group this PC has left.
     With `voiceKey` (a peer's or a group's conversation) an empty box shows the mic: recording
     shows a red dot, the time, Cancel and Send. -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import { minSec } from '../lib/format'
  import { recorder } from '../lib/voice.svelte'
  import Icon from './Icon.svelte'
  import MapPin from './MapPin.svelte'
  let {
    text = $bindable(), placeholder, emergency, canSendEmpty = false, onsend, onlocation = undefined, locating = false,
    disabled = false, voiceKey = null,
  }: {
    text: string; placeholder: string; emergency: boolean; canSendEmpty?: boolean; onsend: () => void
    onlocation?: () => void; locating?: boolean; disabled?: boolean; voiceKey?: string | null
  } = $props()

  let area: HTMLTextAreaElement | undefined = $state()
  const canSend = $derived(!disabled && (canSendEmpty || text.trim().length > 0))
  const showMic = $derived(!!voiceKey && !disabled && !canSend)
  const recording = $derived(!!voiceKey && recorder.active?.key === voiceKey)
  const hint = $derived(voiceKey && recorder.hint?.key === voiceKey ? recorder.hint.text : null)

  let elapsed = $state(0)
  $effect(() => {
    const since = recording ? recorder.active?.since : undefined
    if (!since) return
    const update = () => (elapsed = Math.floor((Date.now() - since) / 1000))
    update()
    const t = setInterval(update, 250)
    return () => clearInterval(t)
  })

  // Leaving the conversation drops a recording that wasn't sent.
  $effect(() => {
    const key = voiceKey
    return () => {
      if (key && recorder.active?.key === key) recorder.cancel()
    }
  })

  function voiceKeys(e: KeyboardEvent) {
    if (!recording) return
    if (e.key === 'Escape') {
      e.preventDefault()
      recorder.cancel()
    } else if (e.key === 'Enter') {
      e.preventDefault()
      recorder.send()
    }
  }

  $effect(() => {
    void text
    if (!area) return
    area.style.height = 'auto'
    area.style.height = `${Math.min(area.scrollHeight, 6 * 20 + 10)}px`
  })

  function key(e: KeyboardEvent) {
    if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) {
      e.preventDefault()
      if (canSend) onsend()
    }
  }

  export function focus() {
    area?.focus()
  }
</script>

<svelte:window onkeydown={voiceKeys} />

{#if recording}
  <div class="composer recording" role="status" aria-label="Recording a voice message">
    <span class="dot" aria-hidden="true"></span>
    <span class="mono elapsed">{minSec(elapsed)}</span>
    <span class="caption secondary">Recording · up to 1:00</span>
    <span class="spacer"></span>
    <button class="subtle square" title="Cancel (Esc)" aria-label="Cancel recording" onclick={() => recorder.cancel()}>
      <Icon name="trash" size={16} />
    </button>
    <button class="send" title="Send voice message (Enter)" aria-label="Send voice message" onclick={() => recorder.send()}>
      <Icon name="send" size={16} />
    </button>
  </div>
{:else}
  <div class="composer" class:emergency class:disabled>
    {#if onlocation}
      <button class="subtle square pin" disabled={locating} title="Share my location" aria-label="Share my location" onclick={onlocation}>
        <MapPin size={22} fill={locating ? 'var(--text-disabled)' : 'var(--critical)'} pin={locating ? 'var(--text-2)' : '#fff'} />
      </button>
    {/if}
    <textarea bind:this={area} bind:value={text} rows="1" maxlength="2000" {placeholder} {disabled} onkeydown={key}></textarea>
    {#if showMic}
      <button class="subtle square mic" disabled={!!app.call || recorder.starting || recorder.sending}
        title={app.call ? "Voice messages can't be recorded during a call" : 'Record a voice message'}
        aria-label="Record a voice message" onclick={() => recorder.start(voiceKey!)}>
        <Icon name="mic" size={18} />
      </button>
    {:else}
      <button class="send" disabled={!canSend} title="Send (Enter) · new line (Shift+Enter)" aria-label="Send" onclick={onsend}>
        <Icon name="send" size={16} />
      </button>
    {/if}
  </div>
{/if}
{#if hint}<div class="hint caption secondary" role="status">{hint}</div>{/if}

<style>
  .composer {
    display: flex;
    align-items: flex-end;
    gap: 4px;
    padding: 4px;
    border: 1px solid var(--control-stroke);
    border-bottom: 1px solid var(--strong-fill);
    border-radius: var(--radius);
    background: var(--input);
  }
  .composer:focus-within {
    background: var(--input-focus);
    border-bottom: 2px solid var(--accent);
    padding-bottom: 3px;
  }
  .composer.emergency:focus-within { border-bottom-color: var(--critical); }
  textarea {
    flex: 1;
    min-height: 30px;
    padding: 5px 8px;
    border: 0;
    outline: none;
    resize: none;
    background: transparent;
    color: var(--text);
    font: 14px/20px var(--font);
    user-select: text;
    cursor: text;
  }
  textarea::placeholder { color: var(--text-2); }
  textarea:disabled { cursor: default; }
  .composer.disabled { opacity: 0.6; }
  .send {
    display: grid;
    place-items: center;
    width: 32px;
    height: 30px;
    border: 0;
    border-radius: var(--radius);
    background: var(--accent);
    color: var(--on-accent);
  }
  .emergency .send { background: var(--critical); color: #fff; }
  .send:hover:not(:disabled) { background: var(--accent-hover); }
  .emergency .send:hover:not(:disabled) { background: color-mix(in srgb, var(--critical) 90%, transparent); }
  .send:disabled { background: transparent; color: var(--text-disabled); }
  .pin { height: 30px; }
  .mic { height: 30px; color: var(--accent-text); }
  .recording {
    align-items: center;
    gap: 10px;
    min-height: 40px;
    padding-left: 14px;
  }
  .dot {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: var(--critical);
    animation: pulse 1.2s ease-in-out infinite;
  }
  .elapsed { font-size: 14px; }
  .spacer { flex: 1; }
  .hint { padding: 6px 4px 0; }
  @keyframes pulse { 50% { opacity: 0.35; } }
</style>
