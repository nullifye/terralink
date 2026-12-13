<!-- The LoRa radio asked for its pairing PIN (shown on its screen, or 123456 by default). -->
<script lang="ts">
  import { call } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import Dialog from './Dialog.svelte'
  let pin = $state('')
  // An empty box means the default PIN the placeholder shows.
  const value = $derived(pin.trim() || '123456')

  function answer(value: string | null) {
    call('lora_pin', { pin: value })
    app.lora.pinNeeded = false
  }
</script>

<Dialog title="Pair the LoRa radio" onclose={() => answer(null)}>
  <p class="secondary" style="margin:0 0 16px">
    Enter the PIN shown on {app.lora.name || 'the radio'}'s screen. Radios without a screen use 123456 unless it was changed.
  </p>
  <!-- svelte-ignore a11y_autofocus -->
  <input class="textbox mono" style="width:100%" inputmode="numeric" maxlength="6" placeholder="123456" bind:value={pin} autofocus
    onkeydown={(e) => e.key === 'Enter' && answer(value)} />
  {#snippet footer()}
    <button class="btn accent" onclick={() => answer(value)}>Pair</button>
    <button class="btn" onclick={() => answer(null)}>Cancel</button>
  {/snippet}
</Dialog>
