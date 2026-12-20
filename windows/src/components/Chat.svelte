<!-- A conversation (the Emergency Channel, a peer or a group), as in the Mac's ChatView: header,
     banners, messages with "Show earlier", search (Ctrl+F), and the composer with "Share my location". -->
<script lang="ts" module>
  const drafts = new Map<string, string>()
</script>

<script lang="ts">
  import { tick } from 'svelte'
  import { call } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { chatSubtitle, coordinates, dayLabel, daysOf, formatDateTime } from '../lib/format'
  import { initials } from '../lib/meshLayout'
  import type { Fix, Message } from '../lib/types'
  import { EMERGENCY, groupIdOf } from '../lib/types'
  import Battery from './Battery.svelte'
  import CallNotice from './CallNotice.svelte'
  import Composer from './Composer.svelte'
  import HopBadge from './HopBadge.svelte'
  import Icon from './Icon.svelte'
  import InfoBar from './InfoBar.svelte'
  import MapPin from './MapPin.svelte'
  import MenuFlyout from './MenuFlyout.svelte'
  import MessageBubble from './MessageBubble.svelte'
  import ProfileAvatar from './ProfileAvatar.svelte'
  import Sound from './Sound.svelte'

  let { channelKey }: { channelKey: string } = $props()

  const emergency = $derived(channelKey === EMERGENCY)
  const groupId = $derived(groupIdOf(channelKey))
  const group = $derived(groupId ? app.groups[groupId] : undefined)
  const peerId = $derived(emergency || groupId ? null : channelKey)
  const peer = $derived(peerId ? app.peers[peerId] : undefined)
  const known = $derived(peerId ? app.knownPeer(peerId) : undefined)
  const messages = $derived(app.messages[channelKey] ?? [])
  const name = $derived(peerId ? app.peerName(peerId) : group ? group.name : '')
  /** Left or removed: the history stays, read-only. */
  const leftGroup = $derived(!!group?.left)
  const groupCallable = $derived(!!group && group.canCall && !group.left && !app.call)
  const groupCallHint = $derived(
    !group ? '' : group.left ? "You're no longer in this group" : group.canCall ? '' : 'No member can be reached for a call right now',
  )

  // App remounts this view for each conversation; drafts outlive it, while the app runs.
  // svelte-ignore state_referenced_locally
  let draft = $state(drafts.get(channelKey) ?? '')
  $effect(() => {
    drafts.set(channelKey, draft)
  })

  // ---- Header menu ----
  let more = $state<{ x: number; y: number } | null>(null)

  function openMore(e: MouseEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect()
    more = { x: r.right - 200, y: r.bottom + 4 }
  }

  /** The Emergency Channel has no info page, so its "Delete chat" is here. People's and groups' are there. */
  function deleteChat() {
    app.confirmation = {
      message: "Delete the Emergency Channel's messages? They're removed from this device only.",
      confirm: 'Delete',
      run: () => app.deleteChat(channelKey),
    }
  }

  // ---- Days ----
  const days = $derived(daysOf(messages))
  /** Moves on each minute, so "Today" becomes "Yesterday" at midnight in an open chat. */
  let now = $state(Date.now())
  $effect(() => {
    const timer = setInterval(() => (now = Date.now()), 60_000)
    return () => clearInterval(timer)
  })
  // A message may come just after midnight, before the minute is up.
  $effect(() => {
    if (messages.length) now = Date.now()
  })

  // ---- Scrolling ----
  let list: HTMLDivElement | undefined = $state()
  let highlighted = $state<string | null>(null)
  let scrollTarget: string | null = null
  let lastId: string | undefined

  $effect(() => {
    const id = messages[messages.length - 1]?.messageId
    if (id === lastId) return
    lastId = id
    // Only a new last message scrolls down; loading earlier ones keeps the place.
    tick().then(() => {
      if (scrollTarget) {
        show(scrollTarget)
        scrollTarget = null
      } else if (list) {
        list.scrollTop = list.scrollHeight
      }
    })
  })

  function show(id: string) {
    const el = list?.querySelector(`[data-id="${CSS.escape(id)}"]`)
    el?.scrollIntoView({ block: 'center' })
    highlighted = id
    setTimeout(() => highlighted === id && (highlighted = null), 2000)
  }

  async function earlier() {
    const first = await app.loadEarlier(channelKey)
    await tick()
    if (first) list?.querySelector(`[data-id="${CSS.escape(first)}"]`)?.scrollIntoView({ block: 'start' })
  }

  // ---- Search ----
  let searching = $state(false)
  let query = $state('')
  let results = $state<Message[]>([])
  let searchBox: HTMLInputElement | undefined = $state()

  $effect(() => {
    const q = query
    if (!searching || !q.trim()) {
      results = []
      return
    }
    const t = setTimeout(async () => (results = await app.search(channelKey, q)), 200)
    return () => clearTimeout(t)
  })

  async function openSearch() {
    searching = true
    await tick()
    searchBox?.focus()
  }

  function closeSearch() {
    searching = false
    query = ''
    results = []
  }

  async function pick(m: Message) {
    closeSearch()
    if (!messages.some((x) => x.messageId === m.messageId)) {
      scrollTarget = m.messageId
      await app.jump(channelKey, m.messageId)
    } else {
      await tick()
      show(m.messageId)
    }
  }

  function excerpt(text: string, q: string): { before: string; match: string; after: string } {
    const i = text.toLowerCase().indexOf(q.trim().toLowerCase())
    if (i < 0) return { before: text, match: '', after: '' }
    const start = Math.max(0, i - 40)
    return {
      before: (start > 0 ? '…' : '') + text.slice(start, i),
      match: text.slice(i, i + q.trim().length),
      after: text.slice(i + q.trim().length),
    }
  }

  // ---- Share my location (Emergency Channel) ----
  type Share = { kind: 'idle' } | { kind: 'locating' } | { kind: 'ready'; fix: Fix } | { kind: 'failed'; message: string; settings: boolean }
  let share = $state<Share>({ kind: 'idle' })
  let request = 0

  async function shareLocation() {
    const mine = ++request
    share = { kind: 'locating' }
    try {
      const fix = await call<Fix>('current_location')
      if (mine === request) share = { kind: 'ready', fix }
    } catch (e) {
      if (mine !== request) return
      share = String(e) === 'denied'
        ? { kind: 'failed', message: 'Location is off for desktop apps or TerraLink', settings: true }
        : { kind: 'failed', message: "Couldn't get a location fix. Without GPS, Windows finds its position from Wi-Fi, which usually needs the internet.", settings: true }
    }
  }

  function clearShare() {
    request++
    share = { kind: 'idle' }
  }

  function send() {
    const fix = share.kind === 'ready' ? share.fix : null
    if (!fix && !draft.trim()) return
    app.send(draft, fix)
    draft = ''
    clearShare()
  }

  function keys(e: KeyboardEvent) {
    // Search covers the Emergency Channel and direct conversations (the core has no group search).
    if (groupId) return
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
      e.preventDefault()
      searching ? closeSearch() : openSearch()
    } else if (e.key === 'Escape' && searching) {
      closeSearch()
    }
  }
</script>

<svelte:window onkeydown={keys} />

<section class="chat">
  <header class="head">
    {#if emergency}
      <span class="lead" style="color:var(--critical)"><Icon name="warning" size={24} /></span>
      <div class="titles">
        <div class="body-strong t">Community Emergency Channel</div>
        <div class="caption secondary">Signed broadcast relayed up to 5 hops to every reachable node</div>
      </div>
    {:else if groupId}
      <button class="subtle who" title="Group info" onclick={() => (app.infoGroup = groupId)}>
        <span class="avatar"><Icon name="people" size={18} /></span>
        <span class="titles">
          <span class="body-strong t ellipsis">{group?.name ?? 'Group'}</span>
          <span class="caption secondary ellipsis">
            {group ? `${group.members.length} member${group.members.length === 1 ? '' : 's'}` : ''}
          </span>
        </span>
      </button>
    {:else if peerId}
      <button class="subtle who" title="Peer info" onclick={() => (app.infoPeer = peerId)}>
        <ProfileAvatar value={peer?.avatar ?? known?.avatar} size={36}>
          <span class="avatar"><Icon name="person" size={18} /></span>
        </ProfileAvatar>
        <span class="titles">
          <span class="line">
            <span class="body-strong t">{name}</span>
            {#if peer}
              <HopBadge {peer} />
              <Battery percent={peer.batteryPercent} charging={peer.batteryCharging} level={peer.status.batteryLevel} label={peer.status.batteryLabel} />
              <Sound mode={peer.soundMode} quiet={peer.status.isQuiet} label={peer.status.soundLabel} />
            {/if}
          </span>
          <span class="caption secondary ellipsis">
            {peer ? chatSubtitle(peer) : 'Out of range: messages are queued and delivered when a route appears'}
          </span>
        </span>
      </button>
    {/if}
    <span class="spacer"></span>
    {#if groupId}
      <button class="btn" disabled={!groupCallable} title={groupCallHint} onclick={() => app.placeGroupCall(groupId, 'fullDuplex')}>
        <Icon name="call" size={16} /> Call group
      </button>
      <button class="btn" disabled={!groupCallable} title={groupCallHint} onclick={() => app.placeGroupCall(groupId, 'pushToTalk')}>
        <Icon name="walkie" size={16} /> Group walkie-talkie
      </button>
    {:else if peer && peerId}
      {@const hint = peer.status.canCall ? '' : peer.status.callHint}
      <button class="btn" disabled={!!app.call || !peer.status.canCall} title={hint} onclick={() => app.placeCall(peerId, 'fullDuplex')}>
        <Icon name="call" size={16} /> Call
      </button>
      <button class="btn" disabled={!!app.call || !peer.status.canCall} title={hint} onclick={() => app.placeCall(peerId, 'pushToTalk')}>
        <Icon name="walkie" size={16} /> Walkie-talkie
      </button>
    {/if}
    {#if !groupId}
      <button class="subtle square" class:on={searching} title="Search messages (Ctrl+F)" aria-label="Search messages" onclick={() => (searching ? closeSearch() : openSearch())}>
        <Icon name="search" size={16} />
      </button>
    {/if}
    {#if emergency}
      <button class="subtle square" class:on={!!more} title="More" aria-label="More options" onclick={openMore}>
        <Icon name="more" size={16} />
      </button>
    {/if}
  </header>
  {#if more}
    <MenuFlyout x={more.x} y={more.y} onclose={() => (more = null)} items={[
      { label: 'Delete chat', icon: 'trash', danger: true, disabled: messages.length === 0 && !app.hasEarlier[channelKey], action: deleteChat },
    ]} />
  {/if}

  {#if peer?.slowRoute}
    <div class="banner"><InfoBar severity="caution" message="LoRa link: text only, and messages can take a minute. Keep them short." /></div>
  {:else if peer?.status.route === 'bluetooth'}
    <div class="banner"><InfoBar message={peer.status.canCall ? 'Bluetooth link: encrypted messages and calls work.' : `Bluetooth link: encrypted messages work. ${peer.status.callHint}.`} /></div>
  {/if}
  {#if leftGroup}
    <div class="banner"><InfoBar severity="caution" message="You're no longer in this group. Its history stays here, read-only." /></div>
  {:else if groupId}
    <div class="slim caption secondary"><Icon name="info" size={14} /> Members who are away may get messages up to a day later</div>
  {/if}
  {#if peerId && known?.isBlocked}
    <div class="banner">
      <InfoBar severity="critical" message="You blocked {name}. Their messages and calls don't reach you; yours stay queued.">
        {#snippet actions()}<button class="btn" onclick={() => app.setBlocked(peerId!, false)}>Unblock</button>{/snippet}
      </InfoBar>
    </div>
  {:else if peerId && known?.hasRequest && !known.isTrusted}
    <div class="banner">
      <InfoBar message="Message request: {name} isn't one of your trusted peers. Their messages arrive silently.">
        {#snippet actions()}
          <button class="btn accent" onclick={() => app.setTrusted(peerId!, true)}>Trust</button>
          <button class="btn" onclick={() => (app.blockCandidate = peerId)}>Block…</button>
        {/snippet}
      </InfoBar>
    </div>
  {/if}

  {#if searching}
    <div class="searchbar">
      <Icon name="search" size={16} />
      <input class="textbox" bind:this={searchBox} bind:value={query}
        placeholder={emergency ? 'Search the Emergency Channel' : 'Search this conversation'} />
      <button class="btn" onclick={closeSearch}>Done</button>
    </div>
    <div class="results scroll">
      {#if !query.trim()}
        <div class="placeholder secondary">Type to search messages.</div>
      {:else if results.length === 0}
        <div class="placeholder secondary">No messages match “{query}”.</div>
      {:else}
        {#each results as r (r.messageId)}
          {@const x = excerpt(r.text, query)}
          <button class="result" onclick={() => pick(r)}>
            <span class="r-head caption"><span class="body-strong">{r.isOutgoing ? 'You' : r.senderName}</span><span class="secondary">{formatDateTime(r.timestampEpoch)}</span></span>
            <span class="r-text">{x.before}<b>{x.match}</b>{x.after}</span>
          </button>
        {/each}
      {/if}
    </div>
  {:else}
    <div class="messages scroll" bind:this={list}>
      {#if app.hasEarlier[channelKey]}
        <div class="earlier"><button class="link" onclick={earlier}>Show earlier messages</button></div>
      {/if}
      {#if messages.length === 0}
        <div class="placeholder secondary">
          <Icon name={emergency ? 'warning' : groupId ? 'people' : 'chat'} size={32} />
          {emergency ? 'No broadcasts yet. Messages here reach every TerraLink device in the mesh.' : groupId ? `No messages in ${name} yet.` : `No messages with ${name} yet.`}
        </div>
      {/if}
      {#each days as day (day.key)}
        <section>
          <!-- Stays at the top while the day's messages scroll under it. -->
          <h3 class="day"><span>{dayLabel(day.epoch, now)}</span></h3>
          {#each day.messages as m (m.messageId)}
            <div data-id={m.messageId}>
              {#if m.call}
                <CallNotice message={m} record={m.call} peerName={name || 'Peer'} highlighted={highlighted === m.messageId} />
              {:else}
                <div class="row">
                  <!-- In a group, the sender's avatar sits beside the bubble's last line (never our own). -->
                  {#if groupId && !m.isOutgoing}
                    <ProfileAvatar value={app.peers[m.senderId]?.avatar || app.knownPeer(m.senderId)?.avatar} size={36}>
                      <span class="avatar sender" title={m.senderName}>{initials(m.senderName)}</span>
                    </ProfileAvatar>
                  {/if}
                  <div class="cell">
                    <MessageBubble message={m} showSender={emergency || !!groupId || !m.isOutgoing} highlighted={highlighted === m.messageId} />
                  </div>
                </div>
              {/if}
            </div>
          {/each}
        </section>
      {/each}
    </div>
  {/if}

  {#if emergency && share.kind !== 'idle'}
    <div class="chip">
      {#if share.kind === 'locating'}
        <span class="spinner" aria-hidden="true"></span><span>Getting your location…</span>
      {:else if share.kind === 'ready'}
        <MapPin size={18} />
        <span class="mono">{coordinates(share.fix.latitude, share.fix.longitude)}{share.fix.accuracy != null ? ` · ±${Math.round(share.fix.accuracy)} m` : ''}</span>
      {:else if share.kind === 'failed'}
        <span style="color:var(--critical);display:inline-flex"><Icon name="error" size={16} /></span>
        <span class="failed">{share.message}</span>
        {#if share.settings}
          <button class="link" onclick={() => call('open_url', { url: 'ms-settings:privacy-location' })}>Location settings</button>
        {/if}
      {/if}
      <span class="spacer"></span>
      <button class="subtle square" aria-label={share.kind === 'locating' ? 'Cancel' : 'Remove location'} onclick={clearShare}>
        <Icon name="dismiss" size={14} />
      </button>
    </div>
  {/if}

  <div class="compose">
    <Composer bind:text={draft} emergency={emergency} disabled={leftGroup}
      placeholder={emergency ? 'Broadcast to everyone in range' : leftGroup ? "You're no longer in this group" : groupId ? `Message ${name}` : 'Message'}
      canSendEmpty={share.kind === 'ready'} onsend={send} voiceKey={emergency || leftGroup ? null : channelKey}
      onlocation={emergency ? shareLocation : undefined} locating={share.kind === 'locating'} />
  </div>
</section>

<style>
  .chat {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-width: 0;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 64px;
    padding: 8px 16px;
    border-bottom: 1px solid var(--divider);
  }
  .lead { display: inline-flex; padding: 0 4px; }
  .who {
    justify-content: flex-start;
    gap: 10px;
    min-width: 0;
    height: 48px;
    padding: 0 8px;
    text-align: left;
  }
  .avatar {
    display: grid;
    place-items: center;
    width: 36px;
    height: 36px;
    border-radius: 18px;
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    color: var(--accent-text);
    flex: none;
  }
  .titles { display: flex; flex-direction: column; min-width: 0; }
  .t { font-size: 15px; }
  .line { display: flex; align-items: center; gap: 6px; }
  .ellipsis { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .spacer { flex: 1; }
  .on { background: var(--subtle-hover); }
  .banner { padding: 8px 16px 0; }
  .slim {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 20px;
    border-bottom: 1px solid var(--divider);
    background: var(--card-secondary);
  }
  .messages {
    flex: 1;
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 16px 20px;
  }
  section { display: flex; flex-direction: column; gap: 10px; }
  /* Brought to the top, a message stops below the day's label. */
  section > div { scroll-margin-top: 36px; }
  .day {
    position: sticky;
    top: -8px;
    z-index: 1;
    margin: 0;
    display: flex;
    justify-content: center;
    pointer-events: none;
  }
  .day span {
    padding: 2px 10px;
    border: 1px solid var(--divider);
    border-radius: 999px;
    background: var(--flyout);
    color: var(--text-2);
    font-size: 12px;
    font-weight: 600;
    line-height: 16px;
  }
  .row { display: flex; align-items: flex-end; gap: 8px; }
  .cell { flex: 1; min-width: 0; }
  .sender {
    background: var(--accent);
    color: var(--on-accent);
    font-size: 13px;
    font-weight: 600;
  }
  .earlier { display: flex; justify-content: center; }
  .placeholder {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 40px;
    text-align: center;
  }
  .searchbar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 16px;
    border-bottom: 1px solid var(--divider);
    color: var(--text-2);
  }
  .results {
    flex: 1;
    display: flex;
    flex-direction: column;
    padding: 8px;
  }
  .result {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 8px 12px;
    border: 0;
    border-radius: var(--radius);
    background: none;
    text-align: left;
  }
  .result:hover { background: var(--subtle-hover); }
  .r-head { display: flex; justify-content: space-between; }
  .r-text {
    display: -webkit-box;
    -webkit-line-clamp: 3;
    line-clamp: 3;
    -webkit-box-orient: vertical;
    overflow: hidden;
  }
  .r-text b { color: var(--accent-text); }
  .chip {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0 16px;
    padding: 4px 4px 4px 12px;
    border: 1px solid var(--card-stroke);
    border-bottom: 0;
    border-radius: var(--radius-lg) var(--radius-lg) 0 0;
    background: var(--card);
    font-size: 13px;
  }
  .failed { color: var(--critical); }
  .spinner {
    width: 16px;
    height: 16px;
    border: 2px solid var(--critical);
    border-right-color: transparent;
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }
  @keyframes spin { to { transform: rotate(360deg); } }
  .compose { padding: 0 16px 16px; }
</style>
