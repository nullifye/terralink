<!-- Connect by IP address, for networks that block discovery; optionally keep reconnecting. -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import Dialog from './Dialog.svelte'
  let ip = $state('')
  let port = $state('45001')
  let keep = $state(false)

  async function connect() {
    if (await app.addPeer(ip.trim(), Number(port) || 45001, keep)) app.showAddPeer = false
  }
</script>

<Dialog title="Connect by IP address" onclose={() => (app.showAddPeer = false)}>
  <p class="secondary" style="margin:0 0 16px">Use this when discovery is blocked, for example on some hotspots.</p>
  <div class="row">
    <!-- svelte-ignore a11y_autofocus -->
    <input class="textbox" placeholder="192.168.49.1" bind:value={ip} autofocus onkeydown={(e) => e.key === 'Enter' && ip.trim() && connect()} />
    <input class="textbox port" placeholder="Port" bind:value={port} />
  </div>
  <label class="check" style="margin-top:16px">
    <input type="checkbox" bind:checked={keep} />
    Keep reconnecting (a device across a long-range Wi-Fi link)
  </label>
  {#snippet footer()}
    <button class="btn accent" disabled={!ip.trim()} onclick={connect}>Connect</button>
    <button class="btn" onclick={() => (app.showAddPeer = false)}>Cancel</button>
  {/snippet}
</Dialog>

<style>
  .row { display: flex; gap: 8px; }
  .port { width: 96px; flex: none; }
</style>
