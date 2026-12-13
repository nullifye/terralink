<!-- The message box: grows to six lines, Enter sends, Shift+Enter adds a line. In the Emergency
     Channel it has the "Share my location" pin. Disabled in a group this PC has left. -->
<script lang="ts">
  import Icon from './Icon.svelte'
  import MapPin from './MapPin.svelte'
  let {
    text = $bindable(), placeholder, emergency, canSendEmpty = false, onsend, onlocation = undefined, locating = false,
    disabled = false,
  }: {
    text: string; placeholder: string; emergency: boolean; canSendEmpty?: boolean; onsend: () => void
    onlocation?: () => void; locating?: boolean; disabled?: boolean
  } = $props()

  let area: HTMLTextAreaElement | undefined = $state()
  const canSend = $derived(!disabled && (canSendEmpty || text.trim().length > 0))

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

<div class="composer" class:emergency class:disabled>
  {#if onlocation}
    <button class="subtle square pin" disabled={locating} title="Share my location" aria-label="Share my location" onclick={onlocation}>
      <MapPin size={22} fill={locating ? 'var(--text-disabled)' : 'var(--critical)'} pin={locating ? 'var(--text-2)' : '#fff'} />
    </button>
  {/if}
  <textarea bind:this={area} bind:value={text} rows="1" maxlength="2000" {placeholder} {disabled} onkeydown={key}></textarea>
  <button class="send" disabled={!canSend} title="Send (Enter) · new line (Shift+Enter)" aria-label="Send" onclick={onsend}>
    <Icon name="send" size={16} />
  </button>
</div>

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
</style>
