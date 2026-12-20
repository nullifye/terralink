// App state and actions: a port of the Mac app's AppModel (macos/TerraLink/App/AppModel.swift).
// The core keeps the data (messages, unread counts, known devices); this holds what is on screen.

import { attention, call, on, windowFocused } from './api'
import type {
  ActiveCall, BluetoothState, CallMode, CallStats, Connectivity, Fix, GroupInfo, GroupReceipts, KnownPeer, LocalIdentity, LoraState,
  MailboxUsage, Message, PeerInfo, PinnedSite, RadioStatus, UnreadCount,
} from './types'
import { EMERGENCY, groupIdOf, groupKey } from './types'
import { isLate, previewText, sentLate } from './format'
import { alerts } from './alerts.svelte'
import { updater } from './updater.svelte'

export type BeaconMode = 'emergency' | 'eco'
export const beaconSeconds = (m: BeaconMode) => (m === 'emergency' ? 5 : 30)
export const beaconLabel = (m: BeaconMode) => (m === 'emergency' ? 'Emergency (5 s)' : 'Eco (30 s)')

/** A question before something that can't be undone (deleting a message or a chat). */
export interface Confirmation {
  message: string
  confirm: string
  /** The button that backs out (default "Cancel"). */
  dismiss?: string
  run: () => void
}

/** What the content pane shows: a conversation (Emergency, a peer or a group), the mesh map, Quick Share, SOS or Settings. */
export type View = { kind: 'channel'; key: string } | { kind: 'map' } | { kind: 'quickshare' } | { kind: 'sos' } | { kind: 'settings' }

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
  /** Groups by id, including ones this PC left (their history stays readable). */
  groups = $state<Record<string, GroupInfo>>({})
  /** Each group's latest message, for the sidebar preview. */
  groupPreviews = $state<Record<string, Message>>({})
  call = $state<ActiveCall | null>(null)
  stats = $state<CallStats | null>(null)
  /** Who is in the group call now, the host first (this PC included). */
  participants = $state<string[]>([])
  /** Who is talking in a walkie-talkie call (in a group, possibly more than one). */
  talking = $state<string[]>([])
  pttActive = $state(false)
  muted = $state(false)
  connectivity = $state<Connectivity>({ mode: 'Offline', address: null })
  trustedOnly = $state(false)
  readReceipts = $state(true)
  /** This PC's profile icon (0 = not set). */
  avatar = $state(0)
  /** The mailbox kept here for others (null until the radio starts). */
  mailbox = $state<MailboxUsage | null>(null)
  /** Message whose info dialog is open. */
  infoMessage = $state<string | null>(null)
  confirmation = $state<Confirmation | null>(null)
  lastError = $state<string | null>(null)
  /** Peer awaiting the "Block?" confirmation. */
  blockCandidate = $state<string | null>(null)
  /** Peer whose info dialog is open. */
  infoPeer = $state<string | null>(null)
  /** Group whose info dialog is open. */
  infoGroup = $state<string | null>(null)
  showNewGroup = $state(false)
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

  get remoteTalking(): boolean {
    return this.talking.length > 0
  }

  /** Groups with the most recent conversation first. */
  get sortedGroups(): GroupInfo[] {
    const last = (g: GroupInfo) => this.groupPreviews[g.groupId]?.timestampEpoch ?? 0
    return Object.values(this.groups).sort((a, b) => last(b) - last(a) || a.name.toLowerCase().localeCompare(b.name.toLowerCase()))
  }

  /** Peers that can be added to a group: trusted and not blocked, by name. */
  get trustedPeers(): KnownPeer[] {
    return this.known
      .filter((k) => k.isTrusted && !k.isBlocked)
      .sort((a, b) => this.peerName(a.peerId).toLowerCase().localeCompare(this.peerName(b.peerId).toLowerCase()))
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

  /** "You", a group member's name, or the peer's name. */
  memberName(id: string, groupId: string | null = null): string {
    if (id === this.identity?.peerId) return 'You'
    if (groupId) {
      const m = this.groups[groupId]?.members.find((x) => x.peerId === id)
      if (m?.displayName && !this.peers[id]) return m.displayName
    }
    return this.peerName(id)
  }

  /** The peer id behind a conversation key: null for the Emergency Channel (groups never get here). */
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
    await on('status', (s: { messageId: string; status: Message['status'] }) => this.changeMessage(s.messageId, (m) => (m.status = s.status)))
    await on('group-receipts', (r: { messageId: string; receipts: GroupReceipts }) =>
      this.changeMessage(r.messageId, (m) => (m.receipts = r.receipts)))
    await on('call', (c: ActiveCall) => this.callStateChanged(c))
    await on('ptt', (p: { peerId: string; talking: boolean }) => this.remotePtt(p.peerId, p.talking))
    await on('call-participants', (list: string[]) => (this.participants = list))
    await on('group', (g: GroupInfo) => this.groupUpdated(g))
    await on('group-removed', (id: string) => this.groupRemoved(id))
    await on('error', (e: string) => (this.lastError = e))
    await on('open-channel', (key: string) => this.open(key))
    await on('call-action', (a: string) => (a === 'answer' ? this.acceptIncoming() : a === 'decline' ? this.declineIncoming() : null))
    await on('bluetooth', (b: BluetoothState) => (this.bluetooth = b))
    await on('lora', (l: LoraState) => (this.lora = l))
    await alerts.init()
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
      this.avatar = await call<number>('avatar')
      await alerts.started()
      await this.refreshMailbox()
      this.bluetooth = await call<BluetoothState>('bluetooth_state')
      this.lora = await call<LoraState>('lora_state')
      // The first time the radio starts, show what is ready and what still needs a hand.
      if (!localStorage.getItem('setupCheckShown')) {
        localStorage.setItem('setupCheckShown', '1')
        this.showSetupCheck = true
      }
      await this.refreshKnown()
      await this.refreshGroups()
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

  async setAvatar(avatar: number) {
    if (!this.running) return
    this.avatar = await call<number>('set_avatar', { avatar })
  }

  async refreshMailbox() {
    if (!this.running) return
    this.mailbox = await call<MailboxUsage | null>('mailbox_usage')
  }

  async setMailboxEnabled(enabled: boolean) {
    if (!this.running) return
    this.mailbox = await call<MailboxUsage | null>('set_mailbox_enabled', { enabled })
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

  openSos() {
    this.view = { kind: 'sos' }
  }

  openQuickShare() {
    this.view = { kind: 'quickshare' }
  }

  private async loadView() {
    const key = this.selectedKey
    if (!this.running || !key) return
    const groupId = groupIdOf(key)
    const list = groupId
      ? await call<Message[]>('group_history', { groupId, limit: PAGE })
      : await call<Message[]>('history', { peerId: this.peerIdOf(key), limit: PAGE })
    this.messages[key] = list
    this.hasEarlier[key] = list.length === PAGE
    this.markSeenIfVisible()
  }

  /** Loads the page before the oldest message shown; returns the id that was oldest. */
  async loadEarlier(key: string): Promise<string | null> {
    const first = this.messages[key]?.[0]?.messageId
    if (!first) return null
    const groupId = groupIdOf(key)
    const older = groupId
      ? await call<Message[]>('group_history_before', { groupId, before: first, limit: PAGE })
      : await call<Message[]>('history_before', { peerId: this.peerIdOf(key), before: first, limit: PAGE })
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
    const groupId = groupIdOf(key)
    try {
      if (groupId) await call('send_group_message', { groupId, text })
      else await call('send', { peerId: this.peerIdOf(key), text, location })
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

  /** Deletes a message from this PC (an outgoing one still waiting is no longer sent). */
  async deleteMessage(m: Message) {
    try {
      await call<boolean>('delete_message', { messageId: m.messageId })
    } catch (e) {
      this.lastError = `Couldn't delete the message: ${e}`
      return
    }
    for (const [key, list] of Object.entries(this.messages)) {
      if (list.some((x) => x.messageId === m.messageId)) this.messages[key] = list.filter((x) => x.messageId !== m.messageId)
    }
    if (m.groupId && this.groupPreviews[m.groupId]?.messageId === m.messageId) {
      delete this.groupPreviews[m.groupId]
      this.refreshPreview(m.groupId)
    }
    await this.refreshUnread()
  }

  /** Deletes a conversation's messages from this PC (the Emergency Channel, a peer or a group). */
  async deleteChat(key: string) {
    const groupId = groupIdOf(key)
    try {
      if (groupId) await call('delete_group_history', { groupId })
      else if (key === EMERGENCY) await call('delete_emergency_history')
      else await call('delete_conversation', { peerId: key })
    } catch (e) {
      this.lastError = `Couldn't delete the chat: ${e}`
      return
    }
    this.messages[key] = []
    this.hasEarlier[key] = false
    if (groupId) delete this.groupPreviews[groupId]
    call('clear_notifications', { channelKey: key })
    await this.refreshUnread()
  }

  /** Unread counts come from the core, so they survive restarts. Blocked peers don't show. */
  private async refreshUnread() {
    const counts: Record<string, number> = {}
    for (const u of await call<UnreadCount[]>('unread_counts')) {
      if (u.groupId) {
        counts[groupKey(u.groupId)] = u.count
        continue
      }
      if (u.peerId && this.knownPeer(u.peerId)?.isBlocked) continue
      counts[u.peerId ?? EMERGENCY] = u.count
    }
    this.unread = counts
  }

  private async markSeen(key: string) {
    const groupId = groupIdOf(key)
    if (groupId) await call('mark_group_read', { groupId })
    else await call('mark_read', { peerId: this.peerIdOf(key) })
    await this.refreshUnread()
    call('clear_notifications', { channelKey: key })
  }

  private async markSeenIfVisible() {
    const key = this.selectedKey
    if (key && this.running && (await windowFocused())) await this.markSeen(key)
  }

  /** A group first: group messages have no recipient, like the Emergency Channel's. */
  private channelKeyOf(m: Message): string {
    if (m.groupId) return groupKey(m.groupId)
    if (!m.recipientId) return EMERGENCY
    return m.isOutgoing ? m.recipientId : m.senderId
  }

  private async messageReceived(m: Message) {
    const key = this.channelKeyOf(m)
    const list = this.messages[key]
    if (list && !list.some((x) => x.messageId === m.messageId)) {
      // One brought late goes where it belongs by time; from before the first shown, it comes
      // with its page.
      const late = isLate(m, list.at(-1))
      let at = list.length
      while (late && at > 0 && list[at - 1].timestampEpoch > m.timestampEpoch) at--
      if (!late || at > 0 || !this.hasEarlier[key]) list.splice(at, 0, m)
    }
    if (m.groupId) {
      if (!isLate(m, this.groupPreviews[m.groupId])) this.groupPreviews[m.groupId] = m
      // A message from a group this PC hasn't heard of yet (the invite is on its way).
      if (!this.groups[m.groupId]) this.refreshGroup(m.groupId)
    }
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
    const group = m.groupId ? this.groups[m.groupId] : undefined
    const emergency = !m.groupId && !m.recipientId
    const text = m.call
      ? `Missed ${m.groupId ? 'group ' : ''}${m.call.mode === 'pushToTalk' ? 'walkie-talkie' : 'voice'} call`
      : m.voice ? previewText(m) : m.text
    call('notify_message', {
      title: m.groupId ? (group?.name ?? 'Group') : emergency ? `Emergency${sentLate(m)} · ${m.senderName}` : m.senderName,
      body: m.groupId ? `${m.senderName}: ${text}` : text,
      channelKey: key,
      emergency,
    })
    attention(emergency)
  }

  private changeMessage(id: string, change: (m: Message) => void) {
    for (const list of Object.values(this.messages)) {
      const m = list.find((x) => x.messageId === id)
      if (m) {
        change(m)
        return
      }
    }
  }

  // ---- Groups ----

  /** The group open in the content pane, if any. */
  get selectedGroupId(): string | null {
    const key = this.selectedKey
    return key ? groupIdOf(key) : null
  }

  private async refreshGroups() {
    const list = await call<GroupInfo[]>('list_groups')
    this.groups = Object.fromEntries(list.map((g) => [g.groupId, g]))
    await Promise.all(list.map((g) => this.refreshPreview(g.groupId)))
  }

  private async refreshPreview(groupId: string) {
    const [last] = await call<Message[]>('group_history', { groupId, limit: 1 })
    if (last) this.groupPreviews[groupId] = last
  }

  private async refreshGroup(groupId: string) {
    const g = await call<GroupInfo | null>('get_group', { groupId })
    if (g) this.groupUpdated(g)
  }

  private groupUpdated(g: GroupInfo) {
    const isNew = !this.groups[g.groupId]
    this.groups[g.groupId] = g
    if (isNew) {
      this.refreshPreview(g.groupId)
      this.refreshUnread()
    }
  }

  /** This PC left or was removed: the group stays, read-only (`left`). */
  private async groupRemoved(groupId: string) {
    const g = await call<GroupInfo | null>('get_group', { groupId })
    if (g) {
      this.groups[groupId] = g
      return
    }
    // Deleted: nothing of it stays.
    const key = groupKey(groupId)
    delete this.groups[groupId]
    delete this.groupPreviews[groupId]
    delete this.messages[key]
    delete this.hasEarlier[key]
    if (this.infoGroup === groupId) this.infoGroup = null
    if (this.selectedGroupId === groupId) this.open(EMERGENCY)
  }

  /** Creates a group with trusted peers and opens it; false (and an error shown) if it failed. */
  async createGroup(name: string, memberIds: string[]): Promise<boolean> {
    try {
      const g = await call<GroupInfo>('create_group', { name, memberIds })
      this.groupUpdated(g)
      this.open(groupKey(g.groupId))
      return true
    } catch (e) {
      this.lastError = `Couldn't create the group: ${e}`
      return false
    }
  }

  async addGroupMembers(groupId: string, memberIds: string[]): Promise<boolean> {
    try {
      this.groupUpdated(await call<GroupInfo>('add_group_members', { groupId, memberIds }))
      return true
    } catch (e) {
      this.lastError = `Couldn't add members: ${e}`
      return false
    }
  }

  async removeGroupMember(groupId: string, peerId: string) {
    try {
      this.groupUpdated(await call<GroupInfo>('remove_group_member', { groupId, peerId }))
    } catch (e) {
      this.lastError = `Couldn't remove ${this.memberName(peerId, groupId)}: ${e}`
    }
  }

  async renameGroup(groupId: string, name: string): Promise<boolean> {
    try {
      this.groupUpdated(await call<GroupInfo>('rename_group', { groupId, name }))
      return true
    } catch (e) {
      this.lastError = `Couldn't rename the group: ${e}`
      return false
    }
  }

  async leaveGroup(groupId: string): Promise<boolean> {
    try {
      await call('leave_group', { groupId })
      await this.groupRemoved(groupId)
      return true
    } catch (e) {
      this.lastError = `Couldn't leave the group: ${e}`
      return false
    }
  }

  /** Leaves the group if still in it (its creator ends it for everyone), then removes it and its
   *  messages from this PC. Works with the creator gone. */
  async deleteGroup(groupId: string): Promise<boolean> {
    try {
      await call('delete_group', { groupId })
    } catch (e) {
      this.lastError = `Couldn't delete the group: ${e}`
      return false
    }
    await this.groupRemoved(groupId)
    call('clear_notifications', { channelKey: groupKey(groupId) })
    await this.refreshUnread()
    return true
  }

  /** What deleting a group does, for the confirmation. */
  deleteGroupWarning(g: GroupInfo): string {
    if (g.left) return 'The group and its messages are removed from this PC.'
    return g.isAdmin
      ? 'You created this group, so this ends it for everyone. Its messages are removed from this PC.'
      : "You'll leave the group, and its messages are removed from this PC."
  }

  async placeGroupCall(groupId: string, mode: CallMode) {
    try {
      await call('start_group_call', { groupId, mode })
    } catch (e) {
      this.lastError = `Group call failed: ${e}`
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

  private remotePtt(peerId: string, talking: boolean) {
    const others = this.talking.filter((id) => id !== peerId)
    this.talking = talking ? [...others, peerId] : others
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
        this.participants = []
        this.talking = []
        this.pttActive = false
        break
    }
  }
}

export const app = new App()
