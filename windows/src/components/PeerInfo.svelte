<!-- Peer info (as the Mac's PeerInfoView): device, proximity, network, safety number, trust and history. -->
<script lang="ts">
  import { call } from '../lib/api'
  import { alerts } from '../lib/alerts.svelte'
  import { app } from '../lib/app.svelte'
  import { batteryColor, chunked, formatDateTime } from '../lib/format'
  import type { PeerDetails, PingResult } from '../lib/types'
  import Battery from './Battery.svelte'
  import Dialog from './Dialog.svelte'
  import HopBadge from './HopBadge.svelte'
  import Icon from './Icon.svelte'
  import ProfileAvatar from './ProfileAvatar.svelte'
  import Sound from './Sound.svelte'
  import ToggleSwitch from './ToggleSwitch.svelte'
  let { peerId }: { peerId: string } = $props()

  const peer = $derived(app.peers[peerId])
  let details = $state<PeerDetails | null>(null)
  let lastSeen = $state('')
  let nearbySince = $state('')

  async function reload() {
    details = await call<PeerDetails | null>('peer_details', { peerId })
  }

  $effect(() => {
    void app.knownPeer(peerId)?.isTrusted
    void app.knownPeer(peerId)?.isBlocked
    void (app.messages[peerId]?.length ?? 0)
    reload()
  })

  // "Last seen" ticks along while the dialog is open.
  $effect(() => {
    const p = peer
    if (!p) return
    const update = async () => {
      lastSeen = (await call<string | null>('relative_time', { epoch: p.lastSeenEpoch })) ?? formatDateTime(p.lastSeenEpoch)
      nearbySince = (await call<string | null>('relative_time', { epoch: p.firstSeenEpoch })) ?? formatDateTime(p.firstSeenEpoch)
    }
    update()
    const t = setInterval(update, 1000)
    return () => clearInterval(t)
  })

  const blocked = $derived(details?.blocked ?? app.knownPeer(peerId)?.isBlocked ?? false)
  const trusted = $derived(details?.trusted ?? app.knownPeer(peerId)?.isTrusted ?? false)
  const groups = $derived(details?.safetyNumber?.split(' ') ?? [])

  // ---- Ping ----
  let pinging = $state(false)
  let pingRows = $state<[string, string][]>([])

  /** Round trip, hops each way, route and signal, one row each (empty ones left out). */
  function rowsOf(r: PingResult): [string, string][] {
    if (r.rttMs == null) return [['Result', 'No reply']]
    const ms = r.rttMs < 10 ? r.rttMs.toFixed(1) : `${Math.round(r.rttMs)}`
    const rows: [string, string][] = [['Round trip', `${ms} ms`]]
    if (r.hopsThere || r.hopsBack) rows.push(['Hops', `${r.hopsThere} there · ${r.hopsBack} back`])
    if (r.route) rows.push(['Route', r.route])
    if (r.signal) rows.push(['Signal', r.signal])
    return rows
  }

  async function ping() {
    pinging = true
    try {
      pingRows = rowsOf(await call<PingResult>('ping_peer', { peerId }))
    } catch (e) {
      pingRows = [['Result', String(e)]]
    } finally {
      pinging = false
    }
    reload()
  }

  // ---- Ring ----
  const ring = $derived(alerts.rings[peerId])
  let ringProblem = $state<string | null>(null)
  const ringing = $derived(!ringProblem && (ring?.state === 'Waiting' || ring?.state === 'Sounding'))

  async function toggleRing() {
    if (ringing) await alerts.stopRing(peerId)
    else ringProblem = await alerts.ring(peerId)
  }

  const anyHistory = $derived(!!details && details.messagesSent + details.messagesReceived + details.calls > 0)

  function deleteChat() {
    app.confirmation = {
      message: `Delete your chat with ${app.peerName(peerId)}? Its messages and calls are removed from this device only.`,
      confirm: 'Delete',
      run: () => void app.deleteChat(peerId).then(reload),
    }
  }

  async function verify(v: boolean) {
    if (details && (await app.setVerified(peerId, v))) details.verified = v
  }
</script>

<Dialog width={480} onclose={() => (app.infoPeer = null)}>
  <div class="header">
    <ProfileAvatar value={peer?.avatar ?? app.knownPeer(peerId)?.avatar} size={72}>
      <span class="avatar"><Icon name="person" size={40} /></span>
    </ProfileAvatar>
    <div class="subtitle name">
      {app.peerName(peerId)}
      {#if details?.verified}<span style="color:var(--success)" title="Verified"><Icon name="shieldCheck" size={18} /></span>{/if}
    </div>
    <div class="badges">
      {#if peer}
        <HopBadge {peer} />
        <Battery percent={peer.batteryPercent} charging={peer.batteryCharging} level={peer.status.batteryLevel} label={peer.status.batteryLabel} />
        <Sound mode={peer.soundMode} quiet={peer.status.isQuiet} label={peer.status.soundLabel} />
      {:else}
        <span class="pill" style="background:var(--subtle-hover);color:var(--text-2)">Out of range</span>
      {/if}
    </div>
    <div class="caption tertiary mono selectable">{chunked(peerId, 8)}</div>
  </div>

  {#if peer}
    <h3 class="caption body-strong">Device</h3>
    <div class="card group">
      <div class="row"><span>Device</span><span class="v">{peer.status.deviceName}</span></div>
      <div class="row"><span>System</span><span class="v">{peer.osVersion || 'Unknown'}</span></div>
      <div class="row"><span>TerraLink</span><span class="v">{peer.appVersion || 'Older version'}</span></div>
      <div class="row"><span>Battery</span><span class="v" style="color:{batteryColor(peer.status.batteryLevel)}">{peer.status.batteryLabel}</span></div>
      <div class="row"><span>Sound</span><span class="v" style={peer.status.isQuiet ? 'color:var(--low)' : ''}>{peer.status.soundLabel}</span></div>
    </div>
    <h3 class="caption body-strong">Proximity</h3>
    <div class="card group">
      <div class="row"><span>Distance</span><span class="v">{peer.status.distanceLabel}</span></div>
      <div class="row"><span>Signal</span><span class="v">{peer.status.signalLabel}</span></div>
    </div>
    <p class="foot caption secondary">Estimated from Bluetooth signal strength. Walls, bodies and pockets can make a peer look farther away than it is.</p>
    <h3 class="caption body-strong">Network</h3>
    <div class="card group">
      <div class="row"><span>Route</span><span class="v">{peer.status.routeLabel}</span></div>
      <div class="row"><span>Route quality</span><span class="v">{peer.status.routeQuality}</span></div>
      <div class="row"><span>Their network</span><span class="v">{peer.networkMode || 'Unknown'}</span></div>
      <div class="row"><span>Latency</span><span class="v">{details?.rttMs != null ? `~${Math.round(details.rttMs)} ms` : '— (send a message or ping)'}</span></div>
      <div class="row"><span>Relay reach</span><span class="v">{peer.reachablePeers === 0 ? '—' : `${peer.directNeighbors} direct · reaches ${peer.reachablePeers}`}</span></div>
      <div class="row"><span>Beacon</span><span class="v">{peer.status.beaconLabel}</span></div>
      <div class="row"><span>Last seen</span><span class="v">{lastSeen}</span></div>
      <div class="row"><span>Nearby since</span><span class="v">{nearbySince}</span></div>
    </div>
    <h3 class="caption body-strong">Ping</h3>
    <div class="card group">
      {#each pingRows as [label, value] (label)}
        <div class="row"><span>{label}</span><span class="v selectable">{value}</span></div>
      {/each}
      <div class="row">
        <span class="ping">
          {#if pinging}
            <span class="spinner" aria-hidden="true"></span><span class="secondary">Pinging…</span>
          {:else}
            <button class="btn" onclick={ping}>{pingRows.length ? 'Ping again' : 'Ping'}</button>
          {/if}
        </span>
      </div>
    </div>
    <p class="foot caption secondary">Sends an encrypted ping and times the answer.</p>
    {#if app.knownPeer(peerId)?.isTrusted && !blocked}
      <h3 class="caption body-strong">Ring</h3>
      <div class="card group">
        {#if ringProblem || ring}<div class="row"><span class="secondary">{ringProblem ?? ring.label}</span></div>{/if}
        <div class="row">
          <button class="btn" class:danger={ringing} onclick={toggleRing}>{ringing ? 'Stop ringing' : ring || ringProblem ? 'Ring again' : 'Ring'}</button>
        </div>
      </div>
      <p class="foot caption secondary">Makes their device sound at full volume for up to a minute, even on silent, so that it or they can be found.</p>
    {/if}
  {/if}

  <h3 class="caption body-strong">Security</h3>
  <div class="card group">
    <div class="safety">
      <div class="caption secondary">Safety number</div>
      {#if groups.length}
        <div class="mono selectable number">
          {#each Array.from({ length: Math.ceil(groups.length / 3) }, (_, i) => groups.slice(i * 3, i * 3 + 3)) as line}
            <div>{line.join('   ')}</div>
          {/each}
        </div>
      {:else}
        <div class="secondary">Not available yet</div>
      {/if}
    </div>
    {#if details && groups.length}
      <div class="row"><span>Mark as verified</span><ToggleSwitch checked={details.verified} onchange={verify} label="Mark as verified" /></div>
    {/if}
  </div>
  <p class="foot caption secondary">
    {groups.length
      ? `Compare this number with the one on ${app.peerName(peerId)}'s screen, in person. If they match, your messages and calls are encrypted end to end with that device.`
      : 'Appears after the first encrypted message or emergency broadcast from this peer.'}
  </p>

  <h3 class="caption body-strong">Trust</h3>
  <div class="card group">
    {#if !blocked}
      <div class="row"><span>Trusted peer</span><ToggleSwitch checked={trusted} onchange={(v) => app.setTrusted(peerId, v).then(reload)} label="Trusted peer" /></div>
    {/if}
    <div class="row">
      {#if blocked}
        <button class="link" onclick={() => app.setBlocked(peerId, false).then(reload)}>Unblock</button>
      {:else}
        <button class="link" style="color:var(--critical)" onclick={() => (app.blockCandidate = peerId)}>Block…</button>
      {/if}
    </div>
  </div>
  <p class="foot caption secondary">
    {blocked
      ? "Blocked: their messages, broadcasts and calls don't reach you. You still relay their traffic for others."
      : 'Trusted peers skip spam limits, can reach you in Trusted Peers Only mode, and can make this device sound with Ring and SOS.'}
  </p>

  <h3 class="caption body-strong">History</h3>
  <div class="card group">
    <div class="row"><span>First contact</span><span class="v">{details?.firstContactEpoch ? formatDateTime(details.firstContactEpoch) : 'No messages yet'}</span></div>
    <div class="row"><span>Messages</span><span class="v">{details ? `${details.messagesSent} sent · ${details.messagesReceived} received` : '—'}</span></div>
    <div class="row"><span>Calls</span><span class="v">{details ? details.calls : '—'}</span></div>
    <div class="row"><span>Encounters</span><span class="v">{details?.connectionCount ? details.connectionCount : '—'}</span></div>
    <div class="row">
      <button class="link delete" disabled={!anyHistory} onclick={deleteChat}><Icon name="trash" size={16} /> Delete chat</button>
    </div>
  </div>
  <p class="foot caption secondary">Deleting the chat removes its messages and calls from this device only.</p>

  {#snippet footer()}
    <button class="btn accent" onclick={() => (app.infoPeer = null)}>Done</button>
  {/snippet}
</Dialog>

<style>
  .header {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    margin-bottom: 8px;
  }
  .avatar {
    display: grid;
    place-items: center;
    width: 72px;
    height: 72px;
    border-radius: 36px;
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    color: var(--accent-text);
  }
  .name { display: flex; align-items: center; gap: 6px; }
  .badges { display: flex; align-items: center; gap: 8px; }
  h3 { margin: 18px 0 6px 2px; color: var(--text); }
  .group { overflow: hidden; }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    min-height: 40px;
    padding: 8px 16px;
  }
  .row + .row, .safety + .row { border-top: 1px solid var(--divider); }
  .v { color: var(--text-2); text-align: right; }
  .safety { display: flex; flex-direction: column; align-items: center; gap: 6px; padding: 14px; }
  .number { font-size: 17px; line-height: 24px; text-align: center; }
  .foot { margin: 6px 2px 0; }
  .ping { display: flex; align-items: center; gap: 10px; min-width: 0; }
  .delete { display: inline-flex; align-items: center; gap: 6px; color: var(--critical); }
  .delete:disabled { color: var(--text-3); cursor: default; }
  .spinner {
    width: 16px;
    height: 16px;
    flex: none;
    border: 2px solid var(--accent);
    border-right-color: transparent;
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin { to { transform: rotate(360deg); } }
</style>
