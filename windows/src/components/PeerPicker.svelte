<!-- A checklist of trusted peers for a group (New group, Add members), with a reachable dot. Groups
     hold trusted peers only; with none to pick, it says how to get some. -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import type { KnownPeer } from '../lib/types'
  let { candidates, selected = $bindable(), max }: { candidates: KnownPeer[]; selected: string[]; max: number } = $props()

  function toggle(id: string, on: boolean) {
    selected = on ? [...selected, id] : selected.filter((x) => x !== id)
  }
</script>

{#if candidates.length === 0}
  <p class="none secondary">Mark peers as trusted to add them to a group. Right-click a peer in the list and choose Trust Peer.</p>
{:else}
  <div class="picker card scroll" role="group" aria-label="Trusted peers">
    {#each candidates as k (k.peerId)}
      {@const on = selected.includes(k.peerId)}
      {@const nearby = !!app.peers[k.peerId]}
      <label class="check row" class:off={!on && selected.length >= max}>
        <input type="checkbox" checked={on} disabled={!on && selected.length >= max} onchange={(e) => toggle(k.peerId, e.currentTarget.checked)} />
        <span class="name ellipsis">{app.peerName(k.peerId)}</span>
        <span class="caption secondary state">
          <span class="dot" class:nearby></span>{nearby ? 'Nearby' : k.lastSeenLabel}
        </span>
      </label>
    {/each}
  </div>
  <p class="caption tertiary count">{selected.length} selected{selected.length >= max ? ` · groups hold up to 32 people` : ''}</p>
{/if}

<style>
  .none { margin: 0; }
  .picker {
    display: flex;
    flex-direction: column;
    max-height: 260px;
    padding: 4px 0;
  }
  .row {
    display: flex;
    min-height: 40px;
    padding: 6px 14px;
  }
  .row + .row { border-top: 1px solid var(--divider); }
  .row.off { color: var(--text-disabled); }
  .name { flex: 1; min-width: 0; }
  .state { display: inline-flex; align-items: center; gap: 6px; }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 4px;
    background: var(--text-3);
  }
  .dot.nearby { background: var(--success); }
  .count { margin: 6px 2px 0; }
</style>
