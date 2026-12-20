<!-- An own group message: / and how many members have it, // when all do, /// when all read it. -->
<script lang="ts">
  import { receiptsLabel } from '../lib/format'
  import type { GroupReceipts } from '../lib/types'
  import Slashes from './Slashes.svelte'
  let { receipts: r }: { receipts: GroupReceipts } = $props()

  const label = $derived(receiptsLabel(r))
</script>

<span title={label} class="mark" role="img" aria-label={label}>
  {#if r.read >= r.members}
    <Slashes count={3} color="var(--accent)" />
  {:else if r.delivered >= r.members}
    <Slashes count={2} color="var(--success)" />
  {:else}
    <Slashes count={1} color="var(--text-2)" />{r.delivered} of {r.members}
  {/if}
</span>

<style>
  .mark { display: inline-flex; align-items: center; gap: 4px; }
</style>
