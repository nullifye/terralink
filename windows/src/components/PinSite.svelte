<!-- Pin a site: an always-on device across a routed long-range Wi-Fi link, kept connected. -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import Dialog from './Dialog.svelte'
  let ip = $state('')
  let port = $state(String(app.identity?.listenPort ?? 45001))
  let label = $state('')

  async function pin() {
    if (await app.pinSite(ip.trim(), Number(port) || 45001, label.trim())) app.showPinSite = false
  }
</script>

<Dialog title="Pin a site" onclose={() => (app.showPinSite = false)}>
  <p class="secondary" style="margin:0 0 16px">TerraLink keeps this address connected.</p>
  <div class="row">
    <!-- svelte-ignore a11y_autofocus -->
    <input class="textbox" placeholder="10.20.0.5" bind:value={ip} autofocus />
    <input class="textbox port" placeholder="Port" bind:value={port} />
  </div>
  <input class="textbox" style="margin-top:8px;width:100%" placeholder="Name (Hill clinic)" bind:value={label}
    onkeydown={(e) => e.key === 'Enter' && ip.trim() && pin()} />
  {#snippet footer()}
    <button class="btn accent" disabled={!ip.trim()} onclick={pin}>Pin</button>
    <button class="btn" onclick={() => (app.showPinSite = false)}>Cancel</button>
  {/snippet}
</Dialog>

<style>
  .row { display: flex; gap: 8px; }
  .port { width: 96px; flex: none; }
</style>
