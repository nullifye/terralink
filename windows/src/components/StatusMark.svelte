<script lang="ts">
  import type { DeliveryStatus } from '../lib/types'
  import Icon from './Icon.svelte'
  import Slashes from './Slashes.svelte'
  let { status }: { status: DeliveryStatus } = $props()
</script>

{#if status === 'pending'}
  <span title="Queued: waiting for a route" class="mark"><Icon name="clock" size={12} label="Queued" /></span>
{:else if status === 'sent'}
  <span title="Sent into the mesh" class="mark" aria-label="Sent"><Slashes count={1} color="var(--text-2)" /></span>
{:else if status === 'held'}
  <span title="In a mailbox" class="mark" style="color:var(--text-2)"><Icon name="mailbox" size={12} label="In a mailbox" /></span>
{:else if status === 'delivered'}
  <span title="Delivered" class="mark" aria-label="Delivered"><Slashes count={2} color="var(--success)" /></span>
{:else if status === 'read'}
  <span title="Read" class="mark" aria-label="Read"><Slashes count={3} color="var(--accent)" /></span>
{:else}
  <span title="Not delivered" class="mark" style="color:var(--critical)"><Icon name="error" size={12} label="Not delivered" /></span>
{/if}

<style>
  .mark { display: inline-flex; align-items: center; }
</style>
