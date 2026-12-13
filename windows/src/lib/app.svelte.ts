// App state and actions: a port of the Mac app's AppModel (macos/TerraLink/App/AppModel.swift).
// The core keeps the data (messages, unread counts, known devices); this holds what is on screen.

import { attention, call, on, windowFocused } from './api'
import type {
  ActiveCall, BluetoothState, CallMode, CallStats, Connectivity, Fix, KnownPeer, LocalIdentity, LoraState, Message,
  PeerInfo, PinnedSite, RadioStatus, UnreadCount,
} from './types'
import { EMERGENCY } from './types'
import { updater } from './updater.svelte'

export type BeaconMode = 'emergency' | 'eco'
export const beaconSeconds = (m: BeaconMode) => (m === 'emergency' ? 5 : 30)
export const beaconLabel = (m: BeaconMode) => (m === 'emergency' ? 'Emergency (5 s)' : 'Eco (30 s)')

/** What the content pane shows: a conversation (Emergency or a peer), the mesh map or Settings. */
export type View = { kind: 'channel'; key: string } | { kind: 'map' } | { kind: 'settings' }

const PAGE = 200

class App {
  displayName = $state(localStorage.getItem('displayName') ?? '')
  beaconMode = $state<BeaconMode>((localStorage.getItem('beaconMode') as BeaconMode) ?? 'emergency')
  running = $state(false)
  identity = $state<LocalIdentity | null>(null)
  version = $state('')
  peers = $state<Record<string, PeerInfo>>({})
  known = $state<KnownPeer[]>([])
  view = $state<View>({ kind: 'channel', key: EMERGENCY })
  messages = $state<Record<string, Message[]>>({})
  hasEarlier = $state<Record<string, boolean>>({})
  unread = $state<Record<string, number>>({})
  call = $state<ActiveCall | null>(null)
  stats = $state<CallStats | null>(null)
  remoteTalking = $state(false)
  pttActive = $state(false)
  muted = $state(false)
  connectivity = $state<Connectivity>({ mode: 'Offline', address: null })
  trustedOnly = $state(false)
  readReceipts = $state(true)
  lastError = $state<string | null>(null)
  /** Peer awaiting the "Block?" confirmation. */
  blockCandidate = $state<string | null>(null)
  /** Peer whose info dialog is open. */
  infoPeer = $state<string | null>(null)
  showAddPeer = $state(false)
  showDiagnostics = $state(false)
  showSetupCheck = $state(false)
  showPinSite = $state(false)
  bluetooth = $state<BluetoothState | null>(null)
  lora = $state<LoraState>({ phase: 'none', name: '', detail: '', scanning: false, found: [], pinNeeded: false })
  /** The core's view of attached LoRa radios, and pinned sites (refreshed while Settings shows them). */
  radios = $state<RadioStatus[]>([])
  pinned = $state<PinnedSite[]>([])

  private statsTimer: ReturnType<typeof setInterval> | null = null
  private knownTimer: ReturnType<typeof setInterval> | null = null

  get selectedKey(): string | null {
    return this.view.kind === 'channel' ? this.view.key : null
  }

  get sortedPeers(): PeerInfo[] {
    return Object.values(this.peers).sort(
      (a, b) => a.hopCount - b.hopCount || a.displayName.toLowerCase().localeCompare(b.displayName.toLowerCase()),
    )
  }

  /** Known devices that are not nearby right now. */
  get offlineKnown(): KnownPeer[] {
    return this.known.filter((k) => !this.peers[k.peerId])
  }

  knownPeer(id: string): KnownPeer | undefined {
    return this.known.find((k) => k.peerId === id)
  }

  peerName(id: string): string {
    const p = this.peers[id]
    if (p) return p.displayName
    const k = this.knownPeer(id)
    if (k && k.displayName) return k.displayName
    return `Peer ${id.slice(0, 6)}`
  }

  private peerIdOf(key: string): string | null {
    return key === EMERGENCY ? null : key
  }

  private async guarded(what: string, action: () => Promise<unknown>) {
    try {
      await action()
    } catch (e) {
      this.lastError = `Could not ${what}: ${e}`
    }
    await this.refreshKnown()
  }

  // ---- Lifecycle ----

  async init() {
    this.version = await call<string>('app_version')
    this.connectivity = await call<Connectivity>('connectivity')
    await on('connectivity', (c: Connectivity) => (this.connectivity = c))
    await on('peer', (p: PeerInfo) => this.peerUpserted(p))
    await on('peer-lost', (id: string) => this.peerLost(id))
    await on('message', (m: Message) => this.messageReceived(m))
    await on('status', (s: { messageId: string; status: Message['status'] }) => this.messageStatus(s.messageId, s.status))
    await on('call', (c: ActiveCall) => this.callStateChanged(c))
    await on('ptt', (talking: boolean) => (this.remoteTalking = talking))
    await on('error', (e: string) => (this.lastError = e))
    await on('open-channel', (key: string) => this.open(key))
    await on('call-action', (a: string) => (a === 'answer' ? this.acceptIncoming() : a === 'decline' ? this.declineIncoming() : null))
    await on('bluetooth', (b: BluetoothState) => (this.bluetooth = b))
    await on('lora', (l: LoraState) => (this.lora = l))
    updater.init()
    // The open conversation is read once the window is back in front.
    window.addEventListener('focus', () => this.markSeenIfVisible())
    document.addEventListener('visibilitychange', () => this.markSeenIfVisible())
    if (this.displayName.trim()) await this.start()
  }

  async start() {
    const name = this.displayName.trim()
    if (!name || this.running) return
    try {
      this.identity = await call<LocalIdentity>('start', { name, beaconSecs: beaconSeconds(this.beaconMode) })
      localStorage.setItem('displayName', name)
      this.running = true
      this.lastError = null
      const list = await call<PeerInfo[]>('list_peers')
      this.peers = Object.fromEntries(list.map((p) => [p.peerId, p]))
      this.trustedOnly = await call<boolean>('trusted_only')
      this.readReceipts = await call<boolean>('read_receipts')
      this.bluetooth = await call<BluetoothState>('bluetooth_state')
      this.lora = await call<LoraState>('lora_state')
      // The first time the radio starts, show what is ready and what still needs a hand.
      if (!localStorage.getItem('setupCheckShown')) {
        localStorage.setItem('setupCheckShown', '1')
        this.showSetupCheck = true
      }
      await this.refreshKnown()
      await this.refreshUnread()
      await this.loadView()
      // "Last seen" labels age; refresh them now and then.
      this.knownTimer = setInterval(() => this.refreshKnown(), 30_000)
    } catch (e) {
      this.lastError = String(e)
    }
  }

  async rename(newName: string): Promise<boolean> {
    const name = newName.trim().slice(0, 48)
    if (!name) return false
    if (this.running) {
      try {
        this.identity = await call<LocalIdentity>('set_display_name', { name })
      } catch (e) {
        this.lastError = `Could not rename: ${e}`
        return false
      }
    }
    this.displayName = name
    localStorage.setItem('displayName', name)
    return true
  }

  setBeaconMode(m: BeaconMode) {
    this.beaconMode = m
    localStorage.setItem('beaconMode', m)
    call('set_beacon_interval', { secs: beaconSeconds(m) })
  }

  async setTrustedOnly(enabled: boolean) {
    if (!this.running) return
    this.trustedOnly = await call<boolean>('set_trusted_only', { enabled })
  }

  async setReadReceipts(enabled: boolean) {
    if (!this.running) return
    this.readReceipts = await call<boolean>('set_read_receipts', { enabled })
  }

  // ---- Peers, trust ----

  async refreshKnown() {
    if (!this.running) return
    this.known = await call<KnownPeer[]>('known_peers')
  }

  setTrusted(peerId: string, trusted: boolean) {
    return this.guarded('update trust', () => call('set_trusted', { peerId, trusted }))
  }

  setBlocked(peerId: string, blocked: boolean) {
    return this.guarded(blocked ? 'block' : 'unblock', async () => {
      await call('set_blocked', { peerId, blocked })
      if (blocked) {
        delete this.peers[peerId]
        delete this.unread[peerId]
        call('clear_notifications', { channelKey: peerId })
      }
    })
  }

  async setVerified(peerId: string, verified: boolean): Promise<boolean> {
    try {
      await call('set_verified', { peerId, verified })
      return true
    } catch (e) {
      this.lastError = `Could not update verification: ${e}`
      return false
    }
  }

  async addPeer(ip: string, port: number, keep: boolean): Promise<boolean> {
    try {
      if (keep) await call('pin_site', { ip, port, label: '' })
      else await call('register_peer', { ip, port })
      return true
    } catch (e) {
      this.lastError = keep ? `Could not pin ${ip}: ${e}` : `Invalid address: ${e}`
      return false
    }
  }

  // ---- Long range ----

  async refreshLongRange() {
    if (!this.running) {
      this.radios = []
      this.pinned = []
      return
    }
    this.radios = await call<RadioStatus[]>('radio_status')
    this.pinned = await call<PinnedSite[]>('pinned_sites')
  }

  async pinSite(ip: string, port: number, label: string): Promise<boolean> {
    try {
      await call('pin_site', { ip, port, label })
      await this.refreshLongRange()
      return true
    } catch (e) {
      this.lastError = `Could not pin ${ip}: ${e}`
      return false
    }
  }

  async unpinSite(site: PinnedSite) {
    await call('unpin_site', { ip: site.address, port: site.port })
    await this.refreshLongRange()
  }

  private peerUpserted(p: PeerInfo) {
    const isNew = !this.peers[p.peerId]
    this.peers[p.peerId] = p
    if (isNew) this.refreshKnown()
  }

  private peerLost(id: string) {
    delete this.peers[id]
    this.refreshKnown()
  }

  // ---- Conversations ----

  open(key: string) {
    this.view = { kind: 'channel', key }
    this.loadView()
  }

  openSettings() {
    this.view = { kind: 'settings' }
  }

  openMap() {
    this.view = { kind: 'map' }
  }

  private async loadView() {
    const key = this.selectedKey
    if (!this.running || !key) return
    const list = await call<Message[]>('history', { peerId: this.peerIdOf(key), limit: PAGE })
    this.messages[key] = list
    this.hasEarlier[key] = list.length === PAGE
    this.markSeenIfVisible()
  }

  /** Loads the page before the oldest message shown; returns the id that was oldest. */
  async loadEarlier(key: string): Promise<string | null> {
    const first = this.messages[key]?.[0]?.messageId
    if (!first) return null
    const older = await call<Message[]>('history_before', { peerId: this.peerIdOf(key), before: first, limit: PAGE })
    this.hasEarlier[key] = older.length === PAGE
    if (older.length) this.messages[key] = [...older, ...(this.messages[key] ?? [])]
    return first
  }

  search(key: string, query: string): Promise<Message[]> {
    return call<Message[]>('search', { peerId: this.peerIdOf(key), query })
  }

  /** Shows the conversation from `messageId` on (a search result). */
  async jump(key: string, messageId: string) {
    const list = await call<Message[]>('history_from', { peerId: this.peerIdOf(key), messageId, limit: 2000 })
    if (!list.length) return
    this.messages[key] = list
    this.hasEarlier[key] = true
  }

  async send(text: string, location: Fix | null = null) {
    const key = this.selectedKey
    if (!key || (!text.trim() && !location)) return
    try {
      await call('send', { peerId: this.peerIdOf(key), text, location })
    } catch (e) {
      this.lastError = `Message not sent: ${e}`
    }
  }

  async retry(messageId: string) {
    try {
      await call('retry', { messageId })
    } catch (e) {
      this.lastError = `Couldn't retry: ${e}`
    }
  }

  /** Unread counts come from the core, so they survive restarts. Blocked peers don't show. */
  private async refreshUnread() {
    const counts: Record<string, number> = {}
    for (const u of await call<UnreadCount[]>('unread_counts')) {
      if (u.peerId && this.knownPeer(u.peerId)?.isBlocked) continue
      counts[u.peerId ?? EMERGENCY] = u.count
    }
    this.unread = counts
  }

  private async markSeen(key: string) {
    await call('mark_read', { peerId: this.peerIdOf(key) })
    await this.refreshUnread()
    call('clear_notifications', { channelKey: key })
  }

  private async markSeenIfVisible() {
    const key = this.selectedKey
    if (key && this.running && (await windowFocused())) await this.markSeen(key)
  }

  private channelKeyOf(m: Message): string {
    if (!m.recipientId) return EMERGENCY
    return m.isOutgoing ? m.recipientId : m.senderId
  }

  private async messageReceived(m: Message) {
    const key = this.channelKeyOf(m)
    const list = this.messages[key]
    if (list && !list.some((x) => x.messageId === m.messageId)) list.push(m)
    // Message requests (strangers in Trusted Peers Only mode) arrive silently.
    if (m.isRequest) this.refreshKnown()
    // Call-history entries only alert for calls the user missed.
    const alerts = !m.isOutgoing && !m.isRequest && (!m.call || m.call.outcome === 'missed')
    if (!alerts) return
    if (this.selectedKey === key && (await windowFocused())) {
      await this.markSeen(key)
      return
    }
    await this.refreshUnread()
    const emergency = !m.recipientId
    const body = m.call ? `Missed ${m.call.mode === 'pushToTalk' ? 'walkie-talkie' : 'voice'} call` : m.text
    call('notify_message', {
      title: emergency ? `Emergency · ${m.senderName}` : m.senderName,
      body,
      channelKey: key,
      emergency,
    })
    attention(emergency)
  }

  private messageStatus(id: string, status: Message['status']) {
    for (const list of Object.values(this.messages)) {
      const m = list.find((x) => x.messageId === id)
      if (m) {
        m.status = status
        return
      }
    }
  }

  // ---- Calls ----

  async placeCall(peerId: string, mode: CallMode) {
    try {
      await call('start_call', { peerId, mode })
    } catch (e) {
      this.lastError = `Call failed: ${e}`
    }
  }

  async acceptIncoming() {
    try {
      await call('accept_call')
    } catch (e) {
      this.lastError = `Could not answer: ${e}`
    }
  }

  declineIncoming() {
    call('reject_call')
  }

  hangUp() {
    call('end_call')
  }

  setMuted(muted: boolean) {
    this.muted = muted
    call('set_muted', { muted })
  }

  setPtt(active: boolean) {
    if (this.call?.mode !== 'pushToTalk' || this.call.state !== 'connected' || this.pttActive === active) return
    this.pttActive = active
    call('set_ptt', { active })
  }

  private callStateChanged(c: ActiveCall) {
    switch (c.state) {
      case 'ringingIncoming':
      case 'ringingOutgoing':
      case 'ringingRemote':
        this.call = c
        if (c.state === 'ringingIncoming') attention(true)
        break
      case 'connected':
        this.call = c
        this.muted = false
        this.pttActive = false
        if (this.statsTimer) clearInterval(this.statsTimer)
        this.statsTimer = setInterval(async () => (this.stats = await call<CallStats | null>('call_stats')), 1000)
        break
      case 'ended':
      case 'rejected':
        if (this.statsTimer) clearInterval(this.statsTimer)
        this.statsTimer = null
        this.call = null
        this.stats = null
        this.remoteTalking = false
        this.pttActive = false
        break
    }
  }
}

export const app = new App()
