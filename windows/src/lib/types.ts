// The core's records as the Rust shell sends them (serde, camelCase). See core-rust/src/lib.rs.

export type RouteKind = 'wifi' | 'bluetooth' | 'lora' | 'mesh' | 'meshLora'
export type BatteryLevel = 'unknown' | 'charging' | 'critical' | 'low' | 'normal'
export type SoundMode = 'unknown' | 'sound' | 'vibrate' | 'silent' | 'doNotDisturb'
export type LinkKind = 'ip' | 'bluetooth' | 'lora' | 'relayed'
/** `held`: another device keeps it in its mailbox for a recipient who is away (0.8.0). */
export type DeliveryStatus = 'pending' | 'sent' | 'delivered' | 'failed' | 'read' | 'held'
export type CallMode = 'fullDuplex' | 'pushToTalk'
export type CallState = 'ringingIncoming' | 'ringingOutgoing' | 'ringingRemote' | 'connected' | 'ended' | 'rejected'
export type CallOutcome = 'completed' | 'declined' | 'missed' | 'cancelled' | 'noAnswer' | 'failed'

export interface PeerStatus {
  route: RouteKind
  isDirect: boolean
  canCall: boolean
  callHint: string
  subtitle: string
  mapCaption: string
  chatDetail: string
  routeLabel: string
  routeQuality: string
  distanceLabel: string
  signalLabel: string
  deviceName: string
  batteryLabel: string
  batteryLevel: BatteryLevel
  soundLabel: string
  isQuiet: boolean
  beaconLabel: string
}

export interface PeerInfo {
  peerId: string
  displayName: string
  ipAddress: string
  port: number
  hopCount: number
  routeParent: string
  linkKind: LinkKind
  slowRoute: boolean
  lastSeenEpoch: number
  firstSeenEpoch: number
  deviceBrand: string
  deviceModel: string
  osVersion: string
  appVersion: string
  rssiDbm: number
  estimatedMeters: number
  batteryPercent: number
  batteryCharging: boolean
  beaconIntervalSecs: number
  networkMode: string
  directNeighbors: number
  reachablePeers: number
  soundMode: SoundMode
  volumePercent: number
  signalBars: number
  status: PeerStatus
  /** Profile icon: 0 = not set, else 1 + icon * 16 + colour (see avatars.ts). */
  avatar: number
}

export interface KnownPeer {
  peerId: string
  displayName: string
  lastIp: string
  lastPort: number
  firstSeenEpoch: number
  lastSeenEpoch: number
  connectionCount: number
  isTrusted: boolean
  isBlocked: boolean
  hasRequest: boolean
  batteryPercent: number
  batteryCharging: boolean
  soundMode: SoundMode
  volumePercent: number
  /** Last known profile icon (0 = not set). */
  avatar: number
  /** "5 min ago", worded by the core when the list was fetched. */
  lastSeenLabel: string
}

export interface CallRecord {
  mode: CallMode
  outcome: CallOutcome
  durationSecs: number
}

export interface SharedLocation {
  latitude: number
  longitude: number
  accuracyM: number | null
}

export interface VoiceInfo {
  durationMs: number
  /** 40 bars, 0–255, relative to the loudest. */
  waveform: number[]
}

export interface Message {
  messageId: string
  senderId: string
  senderName: string
  recipientId: string | null
  text: string
  timestampEpoch: number
  hops: number
  isOutgoing: boolean
  status: DeliveryStatus
  call: CallRecord | null
  isRequest: boolean
  /** Set in a group chat (messages and call-history entries); `recipientId` is then null. */
  groupId: string | null
  /** The text without its location line, and the location (split by the core). */
  body: string
  location: SharedLocation | null
  /** A voice message (`text` is then empty); its audio comes from `voice_clip`. */
  voice: VoiceInfo | null
  /** Who has an own group message; null for other messages, and those sent before 1.3.0. */
  receipts: GroupReceipts | null
}

/** How many of the members a group message was sent to have it, and how many read it. */
export interface GroupReceipts {
  members: number
  delivered: number
  read: number
}

/** One member in the Message Info of an own group message (times in epoch seconds). */
export interface MemberReceipt {
  peerId: string
  displayName: string
  deliveredAt: number | null
  readAt: number | null
  /** Runs a version older than 1.3.0, which doesn't confirm group messages. */
  needsUpdate: boolean
}

/** What a ping found; `rttMs` null = no reply in time. */
export interface PingResult {
  rttMs: number | null
  hopsThere: number
  hopsBack: number
  /** "Wi-Fi via Aina's Pixel", "Bluetooth, direct" … */
  route: string
  /** "−62 dBm" for a direct Bluetooth or LoRa link. */
  signal: string | null
}

/** The Message Info dialog's facts (times in epoch seconds). */
export interface MessageInfo {
  messageId: string
  isOutgoing: boolean
  sentAt: number
  receivedAt: number | null
  deliveredAt: number | null
  readAt: number | null
  hops: number
  arrival: string | null
  signal: string | null
  attempts: number
  fromMailbox: boolean
  mailboxHolders: number
  /** Own group messages: every member it was sent to, those who read it first. */
  members: MemberReceipt[]
}

/** Mail this PC keeps for others. */
export interface MailboxUsage {
  enabled: boolean
  messages: number
  recipients: number
  bytes: number
}

export interface LocalIdentity {
  peerId: string
  displayName: string
  listenPort: number
}

export interface UnreadCount {
  /** Null for the Emergency Channel, or for a group (`groupId` set). */
  peerId: string | null
  count: number
  groupId: string | null
}

export interface GroupMember {
  peerId: string
  displayName: string
  isMe: boolean
  isReachable: boolean
  canCall: boolean
}

export interface GroupInfo {
  groupId: string
  name: string
  adminId: string
  isAdmin: boolean
  /** Everyone in the group (this PC included), the admin first. */
  members: GroupMember[]
  /** This PC left or was removed: the history stays, nothing new arrives. */
  left: boolean
  /** At least one other member can be called now. */
  canCall: boolean
}

export interface PeerDetails {
  peerId: string
  safetyNumber: string | null
  verified: boolean
  rttMs: number | null
  firstContactEpoch: number | null
  messagesSent: number
  messagesReceived: number
  calls: number
  trusted: boolean
  blocked: boolean
  connectionCount: number
  knownSinceEpoch: number | null
}

export interface CallStats {
  peerId: string
  mode: CallMode
  durationSecs: number
  packetLossPct: number
  bitrateKbps: number
  bufferMs: number
  packetsSent: number
  packetsReceived: number
  transmitting: boolean
  muted: boolean
  /** What carries the voice: "Wi-Fi", "Bluetooth", "Wi-Fi · 2 hops" … or "Reconnecting". */
  transport: string
  /** Set for a group call. */
  groupId: string | null
  /** Everyone in the call now (this PC included), the host first. */
  participants: string[]
}

export interface Connectivity {
  mode: string
  address: string | null
}

export interface Fix {
  latitude: number
  longitude: number
  accuracy: number | null
}

export interface ActiveCall {
  /** The other device, or the host of a group call (this PC's own id when it hosts). */
  peerId: string
  state: CallState
  mode: CallMode
  groupId: string | null
}

/** The Emergency Channel's key; a peer's conversation uses the peer id, a group `group:<id>`. */
export const EMERGENCY = '#emergency'
const GROUP = 'group:'
export const groupKey = (groupId: string) => GROUP + groupId
/** The group id of a conversation key, or null for the Emergency Channel and peers. */
export const groupIdOf = (key: string) => (key.startsWith(GROUP) ? key.slice(GROUP.length) : null)

// ---- Phase 2: diagnostics, long range, Bluetooth, setup check, updates ----

export interface PeerDiagnostics {
  peerId: string
  displayName: string
  present: boolean
  route: string
  heardSecsAgo: number
  ipHeardSecsAgo: number | null
  loraHeardSecsAgo: number | null
  signalBars: number
  rttMs: number | null
  rssiDbm: number
  queuedMessages: number
  linkRestarts: number
  connectFailures: number
  refused: number
  bluetoothDrops: number
  note: string
}

export interface NodeDiagnostics {
  networkMode: string
  beaconIntervalSecs: number
  fastBeacons: boolean
  bluetoothLinks: number
  peers: PeerDiagnostics[]
  report: string
}

export interface RadioStatus {
  radioId: number
  name: string
  nodeNum: number
  ready: boolean
  loraPeers: number
  queued: number
}

export interface PinnedSite {
  address: string
  port: number
  label: string
  peerId: string
  peerName: string
  connected: boolean
}

export interface FoundRadio {
  address: string
  name: string
  rssi: number
}

export interface LoraState {
  phase: 'none' | 'connecting' | 'connected' | 'waiting'
  name: string
  detail: string
  scanning: boolean
  found: FoundRadio[]
  pinNeeded: boolean
}

export interface BluetoothState {
  available: boolean
  on: boolean
  scanning: boolean
  advertising: boolean
  listenOnly: boolean
  /** Phones and Macs can connect to this PC and exchange messages without a network. */
  links: boolean
}

export interface SetupStatus {
  network: Connectivity
  bluetooth: BluetoothState
  firewall: 'allowed' | 'blocked' | 'missing' | 'off' | 'unknown'
  microphone: boolean
  location: boolean
  notifications: boolean
}

// ---- Ring and SOS ----

/** As the core names them. */
export type AlertState =
  | 'Waiting' | 'Sounding' | 'OnScreen' | 'TotalSilence' | 'Silenced' | 'OnMyWay' | 'Finished' | 'NoAnswer' | 'MessageOnly' | 'Stopped'

/** From someone else. */
export interface LoudAlert {
  id: number
  peerId: string
  name: string
  kind: 'Ring' | 'Sos'
  loud: boolean
  soundSecs: number
  startedEpoch: number
  location: SharedLocation | null
  active: boolean
}

export interface ShownAlerts {
  alerts: LoudAlert[]
  sounding: number | null
}

/** `hush` stops the sound only; `close` also takes the alert off the screen. */
export type AlertAction = 'hush' | 'close' | 'onMyWay'

/** This PC's own SOS. */
export interface ActiveSos {
  startedEpoch: number
  location: SharedLocation | null
  people: { peerId: string; name: string; state: AlertState; label: string }[]
}

export interface Release {
  version: string
  notes: string
  pageUrl: string
  url: string
  name: string
  size: number
  newer: boolean
}

export interface Downloaded {
  path: string
  installable: boolean
}
