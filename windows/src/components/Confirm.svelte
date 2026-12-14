<!-- "Delete this message?" and the like: the question, the action (in red) and Cancel. -->
<script lang="ts">
  import { app, type Confirmation } from '../lib/app.svelte'
  import Dialog from './Dialog.svelte'
  let { confirmation: c }: { confirmation: Confirmation } = $props()
  const close = () => (app.confirmation = null)
</script>

<Dialog onclose={close}>
  <p style="margin:0">{c.message}</p>
  {#snippet footer()}
    <button class="btn danger" onclick={() => { close(); c.run() }}>{c.confirm}</button>
    <button class="btn" onclick={close}>{c.dismiss ?? 'Cancel'}</button>
  {/snippet}
</Dialog>
