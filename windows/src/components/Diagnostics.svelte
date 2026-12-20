<!-- Every peer's route, recently lost peers and why, and link trouble: for answering "why can't
     X see Y" (the Mac's DiagnosticsView). Refreshes every 2 s; Copy report puts it all on the
     clipboard. -->
<script lang="ts">
  import { call } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import type { NodeDiagnostics, PeerDiagnostics } from '../lib/types'
  import Dialog from './Dialog.svelte'
  import Icon from './Icon.svelte'
  import SignalBars from './SignalBars.svelte'

  let diag = $state<NodeDiagnostics | null>(null)
  let copied = $state(false)

  $effect(() => {
    const load = async () => (diag = await call<NodeDiagnostics | null>('diagnostics'))
    load()
    const t = setInterval(load, 2000)
    return () => clearInterval(t)
  })

  const present = $derived(diag?.peers.filter((p) => p.present) ?? [])
  const gone = $derived(diag?.peers.filter((p) => !p.present) ?? [])

  const ago = (s: number) => (s < 60 ? `${s} s ago` : s < 3600 ? `${Math.floor(s / 60)} min ago` : `${Math.floor(s / 3600)} h ago`)

  function heard(p: PeerDiagnostics) {
    const parts = [`heard ${ago(p.heardSecsAgo)}`]
    if (p.ipHeardSecsAgo != null) parts.push(`IP ${ago(p.ipHeardSecsAgo)}`)
    if (p.loraHeardSecsAgo != null) parts.push(`LoRa ${ago(p.loraHeardSecsAgo)}`)
    if (p.rttMs != null) parts.push(`round trip ${Math.round(p.rttMs)} ms`)
    if (p.rssiDbm > -127) parts.push(`${p.rssiDbm} dBm`)
    return parts.join(' · ')
  }

  const trouble = (p: PeerDiagnostics) => p.queuedMessages > 0 || p.connectFailures > 0 || p.refused > 0 || p.bluetoothDrops > 0
  const counters = (p: PeerDiagnostics) =>
    `queued ${p.queuedMessages} · link restarts ${p.linkRestarts} · failed connects ${p.connectFailures} · refused ${p.refused} · Bluetooth drops ${p.bluetoothDrops}`

  async function copy() {
    if (!diag) return
    await navigator.clipboard.writeText(diag.report)
    copied = true
    setTimeout(() => (copied = false), 2000)
  }
</script>

{#snippet row(p: PeerDiagnostics)}
  <div class="peer">
    <span class="bars" style:opacity={p.present ? 1 : 0.4}><SignalBars bars={p.signalBars} /></span>
    <div class="selectable">
      <div><span class="body-strong">{p.displayName}</span> <span class="caption mono secondary">{p.peerId.slice(0, 8)}</span></div>
      {#if p.present}
        <div>{p.route}</div>
        <div class="caption secondary">{heard(p)}</div>
        <div class="caption" style="color:{trouble(p) ? 'var(--low)' : 'var(--text-2)'}">{counters(p)}</div>
      {:else}
        <div>Lost {ago(p.heardSecsAgo)}: {p.note}</div>
        {#if p.queuedMessages > 0}<div class="caption" style="color:var(--low)">{p.queuedMessages} messages waiting for it</div>{/if}
      {/if}
    </div>
  </div>
{/snippet}

<Dialog title="Diagnostics" width={640} onclose={() => (app.showDiagnostics = false)}>
  {#if diag}
    <div class="summary caption secondary">
      <span><Icon name="wifi" size={14} /> {diag.networkMode || 'Unknown network'}</span>
      <span><Icon name="radar" size={14} /> Beacons every {diag.beaconIntervalSecs} s{diag.fastBeacons ? ' (fast for now)' : ''}</span>
      <span><Icon name="bluetooth" size={14} /> Bluetooth: {app.bluetooth?.advertising ? 'beacon on' : app.bluetooth?.scanning ? 'listening' : 'off'}, {diag.bluetoothLinks} {diag.bluetoothLinks === 1 ? 'link' : 'links'}</span>
    </div>
    <h3 class="caption body-strong">Nearby ({present.length})</h3>
    <div class="card list">
      {#each present as p (p.peerId)}{@render row(p)}{:else}<div class="peer secondary">No peers right now.</div>{/each}
    </div>
    {#if gone.length}
      <h3 class="caption body-strong">Recently lost</h3>
      <div class="card list">{#each gone as p (p.peerId)}{@render row(p)}{/each}</div>
    {/if}
  {:else}
    <p class="secondary">Start the radio to see diagnostics.</p>
  {/if}
  {#snippet footer()}
    <button class="btn" disabled={!diag} onclick={copy}>{copied ? 'Copied' : 'Copy report'}</button>
    <button class="btn accent" onclick={() => (app.showDiagnostics = false)}>Done</button>
  {/snippet}
</Dialog>

<style>
  .summary { display: flex; flex-wrap: wrap; gap: 16px; }
  .summary span { display: inline-flex; align-items: center; gap: 6px; }
  h3 { margin: 18px 0 6px 2px; color: var(--text); }
  .list { overflow: hidden; }
  .peer { display: flex; gap: 12px; padding: 10px 14px; }
  .peer + .peer { border-top: 1px solid var(--divider); }
  .bars { padding-top: 3px; }
</style>
