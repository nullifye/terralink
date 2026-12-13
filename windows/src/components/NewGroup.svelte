<!-- New group: a name and the trusted peers to add. The group opens once it is made. -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import Dialog from './Dialog.svelte'
  import PeerPicker from './PeerPicker.svelte'

  let name = $state('')
  let members = $state<string[]>([])
  let busy = $state(false)
  const candidates = $derived(app.trustedPeers)
  const ready = $derived(!!name.trim() && members.length > 0 && !busy)

  async function create() {
    if (!ready) return
    busy = true
    if (await app.createGroup(name.trim(), members)) app.showNewGroup = false
    busy = false
  }
</script>

<Dialog title="New group" width={480} onclose={() => (app.showNewGroup = false)}>
  <p class="secondary intro">
    Messages reach every member through the mesh, like the Emergency Channel, but only members can read them.
  </p>
  <label class="caption body-strong" for="group-name">Name</label>
  <!-- svelte-ignore a11y_autofocus -->
  <input id="group-name" class="textbox" maxlength="48" placeholder="Search team" bind:value={name} autofocus
    onkeydown={(e) => e.key === 'Enter' && create()} />
  <div class="caption body-strong members">Members</div>
  <PeerPicker candidates={candidates} bind:selected={members} max={31} />
  {#snippet footer()}
    <button class="btn accent" disabled={!ready} onclick={create}>Create</button>
    <button class="btn" onclick={() => (app.showNewGroup = false)}>Cancel</button>
  {/snippet}
</Dialog>

<style>
  .intro { margin: 0 0 16px; }
  label { display: block; margin-bottom: 6px; }
  .members { margin: 16px 0 6px; }
</style>
