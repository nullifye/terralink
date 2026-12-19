<!-- The NavigationView-style pane: app title and network, global commands, then Pinned, Groups,
     Nearby and Known Devices (as in the Mac's RadarSidebar), with you and Settings at the bottom. -->
<script lang="ts">
  import { app, beaconLabel, type BeaconMode } from '../lib/app.svelte'
  import { EMERGENCY, groupKey, type Message } from '../lib/types'
  import Dialog from './Dialog.svelte'
  import Icon from './Icon.svelte'
  import KnownRow from './KnownRow.svelte'
  import MenuFlyout, { type MenuItem } from './MenuFlyout.svelte'
  import PeerRow from './PeerRow.svelte'
  import ProfileAvatar from './ProfileAvatar.svelte'
  import { previewText } from '../lib/format'
  import { alerts } from '../lib/alerts.svelte'
  import { quickShare } from '../lib/quickshare.svelte'
  import { updater } from '../lib/updater.svelte'

  let showAllKnown = $state(false)
  let context = $state<{ x: number; y: number; items: MenuItem[] } | null>(null)
  let renaming = $state(false)
  let newName = $state('')

  const offline = $derived(app.offlineKnown)
  const selected = (key: string) => app.selectedKey === key
  const dot = $derived(app.connectivity.address ? 'var(--success)' : 'var(--caution)')

  function trustMenu(e: MouseEvent, peerId: string) {
    e.preventDefault()
    const k = app.knownPeer(peerId)
    const items: MenuItem[] = []
    if (!k?.isBlocked) {
      items.push(k?.isTrusted
        ? { label: 'Remove from Trusted', icon: 'shield', action: () => app.setTrusted(peerId, false) }
        : { label: 'Trust Peer', icon: 'shieldCheck', action: () => app.setTrusted(peerId, true) })
    }
    items.push(k?.isBlocked
      ? { label: 'Unblock', icon: 'block', action: () => app.setBlocked(peerId, false) }
      : { label: 'Block Spammer…', icon: 'block', danger: true, action: () => (app.blockCandidate = peerId) })
    items.push({ label: 'Peer info', icon: 'info', action: () => (app.infoPeer = peerId) })
    context = { x: e.clientX, y: e.clientY, items }
  }

  function startRename() {
    newName = app.identity?.displayName ?? app.displayName
    renaming = true
  }

  async function saveName() {
    if (await app.rename(newName)) renaming = false
  }

  /** "Aina: On my way", "You: …", or a call entry, for a group row's second line. */
  function preview(m: Message | undefined, memberCount: number): string {
    if (!m) return `${memberCount} member${memberCount === 1 ? '' : 's'}`
    if (m.call) return m.call.mode === 'pushToTalk' ? 'Group walkie-talkie' : 'Group call'
    return `${m.isOutgoing ? 'You' : m.senderName}: ${previewText(m)}`
  }

  function keyActivate(e: KeyboardEvent, key: string) {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault()
      app.open(key)
    }
  }
</script>

<nav class="pane" aria-label="Conversations">
  <header class="head">
    <div class="app-title">
      <span class="name">TerraLink</span><sup class="caption tertiary">{app.version}</sup>
      {#if updater.visible}
        <button class="btn accent update" title="A new version of TerraLink is available" onclick={() => (updater.showDialog = true)}>
          <Icon name="history" size={14} />
          {updater.state.kind === 'downloading' ? `${Math.round(updater.state.progress * 100)}%` : updater.state.kind === 'downloaded' ? 'Install update' : updater.state.kind === 'failed' ? 'Update failed' : 'Update'}
        </button>
      {/if}
    </div>
    <div class="net caption" title="This PC's network">
      <span class="dot" style="background:{dot}"></span>
      <span class="body-strong">{app.connectivity.mode}</span>
      {#if app.connectivity.address}<span class="secondary mono">{app.connectivity.address}</span>{/if}
    </div>
    <div class="commands">
      <button class="toggle-btn" class:on={app.trustedOnly} disabled={!app.running} aria-pressed={app.trustedOnly}
        title={app.trustedOnly
          ? "Trusted Peers Only is on: strangers' messages arrive silently as requests and their calls are declined"
          : "Trusted Peers Only: turn on to silence messages and calls from peers you haven't trusted"}
        onclick={() => app.setTrustedOnly(!app.trustedOnly)}>
        <Icon name={app.trustedOnly ? 'shieldCheck' : 'shield'} size={16} /> Trusted only
      </button>
      <select class="combo" aria-label="Discovery beacon interval" value={app.beaconMode}
        title="Discovery beacon interval: Emergency for fastest discovery, Eco to save battery"
        onchange={(e) => app.setBeaconMode(e.currentTarget.value as BeaconMode)}>
        {#each ['emergency', 'eco'] as m}<option value={m}>{beaconLabel(m as BeaconMode)}</option>{/each}
      </select>
    </div>
  </header>

  <div class="list scroll">
    <div class="section caption body-strong">Pinned</div>
    <div class="item" class:selected={selected(EMERGENCY)} role="button" tabindex="0"
      onclick={() => app.open(EMERGENCY)} onkeydown={(e) => keyActivate(e, EMERGENCY)}>
      <div class="row-icon" style="color:var(--critical)"><Icon name="warning" size={18} /></div>
      <div class="text">
        <div class="body-strong">Emergency Broadcast</div>
        <div class="caption secondary">All reachable nodes</div>
      </div>
      {#if app.unread[EMERGENCY]}<span class="info-badge critical">{app.unread[EMERGENCY]}</span>{/if}
    </div>
    <div class="item" class:selected={app.view.kind === 'sos'} role="button" tabindex="0"
      onclick={() => app.openSos()} onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), app.openSos())}>
      <div class="row-icon"><span class="sos">SOS</span></div>
      <div class="text">
        <div class="body-strong">SOS</div>
        <div class="caption" style="color:{alerts.sos ? 'var(--critical)' : 'var(--text-2)'}">{alerts.sos ? 'Active: click to see who answered' : 'Siren on the devices of people you trust'}</div>
      </div>
    </div>
    <div class="item" class:selected={app.view.kind === 'map'} role="button" tabindex="0"
      onclick={() => app.openMap()} onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), app.openMap())}>
      <div class="row-icon" style="color:var(--accent-text)"><Icon name="mesh" size={18} /></div>
      <div class="text">
        <div class="body-strong">Mesh Map</div>
        <div class="caption secondary">Who's reachable and how</div>
      </div>
    </div>
    <div class="item" class:selected={quickShare.open} role="button" tabindex="0"
      onclick={() => quickShare.show()} onkeydown={(e) => (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), quickShare.show())}>
      <div class="row-icon" style="color:var(--accent-text)"><Icon name="quickShare" size={18} /></div>
      <div class="text">
        <div class="body-strong">Quick Share</div>
        <div class="caption secondary">{quickShare.busy ? 'Sharing…' : quickShare.receivingUntil !== null ? 'Visible to nearby devices' : 'Files and text, to and from nearby devices'}</div>
      </div>
    </div>

    <div class="section caption body-strong with-action">
      <span>Groups{app.sortedGroups.length ? ` (${app.sortedGroups.length})` : ''}</span>
      <button class="subtle square small" title="New group" aria-label="New group" onclick={() => (app.showNewGroup = true)}>
        <Icon name="peopleAdd" size={16} />
      </button>
    </div>
    {#if app.sortedGroups.length === 0}
      <div class="empty caption secondary">
        Chat and call with several trusted peers at once.
        <button class="link caption" onclick={() => (app.showNewGroup = true)}>New group</button>
      </div>
    {/if}
    {#each app.sortedGroups as g (g.groupId)}
      {@const key = groupKey(g.groupId)}
      <div class="item" class:selected={selected(key)} role="button" tabindex="0"
        onclick={() => app.open(key)} onkeydown={(e) => keyActivate(e, key)}>
        <div class="row-icon" style="color:{g.left ? 'var(--text-3)' : 'var(--accent-text)'}"><Icon name="people" size={18} /></div>
        <div class="text">
          <div class="body-strong ellipsis">{g.name}</div>
          <div class="caption secondary ellipsis">{g.left ? "You're no longer in this group" : preview(app.groupPreviews[g.groupId], g.members.length)}</div>
        </div>
        {#if app.unread[key]}<span class="info-badge">{app.unread[key]}</span>{/if}
      </div>
    {/each}

    <div class="section caption body-strong">Nearby ({app.sortedPeers.length})</div>
    {#if app.sortedPeers.length === 0}
      <div class="empty caption secondary">
        <div class="body-strong" style="font-size:14px">Scanning…</div>
        Devices on the same Wi-Fi, hotspot or Wi-Fi Direct group appear automatically.
      </div>
    {/if}
    {#each app.sortedPeers as peer (peer.peerId)}
      <div class="item" class:selected={selected(peer.peerId)} role="button" tabindex="0"
        onclick={() => app.open(peer.peerId)} onkeydown={(e) => keyActivate(e, peer.peerId)}
        oncontextmenu={(e) => trustMenu(e, peer.peerId)}>
        <PeerRow {peer} />
      </div>
    {/each}

    {#if offline.length}
      <div class="section caption body-strong">Known Devices ({offline.length})</div>
      {#each showAllKnown ? offline : offline.slice(0, 8) as record (record.peerId)}
        <div class="item" class:selected={selected(record.peerId)} role="button" tabindex="0"
          onclick={() => app.open(record.peerId)} onkeydown={(e) => keyActivate(e, record.peerId)}
          oncontextmenu={(e) => trustMenu(e, record.peerId)}>
          <KnownRow {record} />
        </div>
      {/each}
      {#if offline.length > 8}
        <button class="link caption more" onclick={() => (showAllKnown = !showAllKnown)}>
          {showAllKnown ? 'Show fewer' : `Show all ${offline.length}`}
        </button>
      {/if}
    {/if}
  </div>

  <footer class="foot">
    <button class="subtle me" title="Change your display name" onclick={startRename}>
      <ProfileAvatar value={app.avatar} size={28}>
        <span class="avatar"><Icon name="person" size={16} /></span>
      </ProfileAvatar>
      <span class="who">
        <span class="body-strong ellipsis">{app.identity?.displayName ?? app.displayName}</span>
        <span class="caption tertiary mono ellipsis">ID {app.identity?.peerId.slice(0, 8) ?? ''}</span>
      </span>
    </button>
    <button class="subtle square" title="Connect to a device by IP address" aria-label="Add device" onclick={() => (app.showAddPeer = true)}>
      <Icon name="add" size={18} />
    </button>
    <button class="subtle square" class:active={app.view.kind === 'settings'} title="Settings" aria-label="Settings" onclick={() => app.openSettings()}>
      <Icon name="settings" size={18} />
    </button>
  </footer>
</nav>

{#if context}
  <MenuFlyout x={context.x} y={context.y} items={context.items} onclose={() => (context = null)} />
{/if}

{#if renaming}
  <Dialog title="Display name" onclose={() => (renaming = false)}>
    <p class="secondary" style="margin:0 0 12px">This is how you appear to nearby TerraLink devices.</p>
    <!-- svelte-ignore a11y_autofocus -->
    <input class="textbox" maxlength="48" bind:value={newName} autofocus onkeydown={(e) => e.key === 'Enter' && saveName()} />
    {#snippet footer()}
      <button class="btn accent" disabled={!newName.trim()} onclick={saveName}>Save</button>
      <button class="btn" onclick={() => (renaming = false)}>Cancel</button>
    {/snippet}
  </Dialog>
{/if}

<style>
  .pane {
    display: flex;
    flex-direction: column;
    width: 320px;
    min-width: 320px;
    height: 100%;
  }
  .head {
    padding: 14px 16px 8px;
  }
  .app-title { display: flex; align-items: baseline; }
  .update {
    margin-left: auto;
    align-self: center;
    min-height: 26px;
    padding: 2px 10px;
    gap: 6px;
    font-size: 12px;
  }
  .app-title .name {
    font: 600 18px/24px var(--font-display);
  }
  .app-title sup {
    margin-left: 4px;
    vertical-align: 6px;
    font-size: 10px;
  }
  .net {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-top: 4px;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 4px;
  }
  .commands {
    display: flex;
    gap: 8px;
    margin-top: 12px;
  }
  .commands .combo {
    flex: 1;
    min-width: 0;
  }
  .toggle-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 32px;
    padding: 0 10px;
    border: 1px solid var(--control-stroke);
    border-bottom-color: var(--control-stroke-bottom);
    border-radius: var(--radius);
    background: var(--control);
    white-space: nowrap;
  }
  .toggle-btn:hover:not(:disabled) { background: var(--control-hover); }
  .toggle-btn.on {
    background: var(--success);
    color: #fff;
    border-color: transparent;
  }
  /* Stay green on hover and press, like an accent button, so the label keeps its contrast. */
  .toggle-btn.on:hover:not(:disabled) { background: color-mix(in srgb, var(--success) 90%, #000); }
  .toggle-btn.on:active:not(:disabled) { background: color-mix(in srgb, var(--success) 80%, #000); }
  :root[data-theme='dark'] .toggle-btn.on { color: #000; }
  :root[data-theme='dark'] .toggle-btn.on:hover:not(:disabled) { background: color-mix(in srgb, var(--success) 90%, #fff); }
  :root[data-theme='dark'] .toggle-btn.on:active:not(:disabled) { background: color-mix(in srgb, var(--success) 80%, #000); }
  .toggle-btn:disabled { color: var(--text-disabled); }
  .list {
    flex: 1;
    padding: 0 0 8px;
  }
  .section {
    padding: 14px 16px 4px;
    color: var(--text-2);
  }
  .item {
    position: relative;
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 2px 6px;
    padding: 6px 8px 6px 10px;
    min-height: 48px;
    border-radius: var(--radius);
    outline: none;
  }
  .item:hover { background: var(--subtle-hover); }
  .item:active { background: var(--subtle-pressed); }
  .item:focus-visible { box-shadow: inset 0 0 0 2px var(--text); }
  .item.selected { background: var(--subtle-hover); }
  /* WinUI's selection indicator: a short accent pill at the left edge. */
  .item.selected::before {
    content: '';
    position: absolute;
    left: 0;
    top: 50%;
    width: 3px;
    height: 16px;
    border-radius: 2px;
    background: var(--accent);
    transform: translateY(-50%);
  }
  .sos { display: grid; place-items: center; flex: none; width: 22px; height: 22px; border-radius: 11px; background: #c42b1c; color: #fff; font: 700 8px/1 var(--font); }
  .row-icon { width: 20px; display: flex; justify-content: center; }
  .with-action {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding-top: 8px;
    padding-bottom: 0;
    padding-right: 10px;
  }
  .small { min-height: 28px; width: 28px; color: var(--accent-text); }
  .text { flex: 1; min-width: 0; }
  .empty { padding: 4px 16px 8px; }
  .more { margin: 4px 16px; }
  .foot {
    display: flex;
    align-items: center;
    gap: 4px;
    height: 56px;
    padding: 0 8px;
    border-top: 1px solid var(--divider);
  }
  .me {
    flex: 1;
    min-width: 0;
    justify-content: flex-start;
    gap: 10px;
    height: 44px;
    text-align: left;
  }
  .avatar {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: 14px;
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    color: var(--accent-text);
    flex: none;
  }
  .who {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .ellipsis { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .active { background: var(--subtle-hover); }
</style>
