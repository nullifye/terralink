<script lang="ts">
  import { app } from '../lib/app.svelte'
  import Dialog from './Dialog.svelte'
  let { peerId }: { peerId: string } = $props()
</script>

<Dialog title="Block {app.peerName(peerId)}?" onclose={() => (app.blockCandidate = null)}>
  <p style="margin:0">
    You won't see them or receive their messages, broadcasts or calls. This PC still relays their
    traffic for other people in the mesh.
  </p>
  {#snippet footer()}
    <button class="btn danger" onclick={() => { app.setBlocked(peerId, true); app.blockCandidate = null }}>Block</button>
    <button class="btn" onclick={() => (app.blockCandidate = null)}>Cancel</button>
  {/snippet}
</Dialog>
