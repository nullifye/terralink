// The core's records as the Rust shell sends them (serde, camelCase). See core-rust/src/lib.rs.

export type RouteKind = 'wifi' | 'bluetooth' | 'lora' | 'mesh' | 'meshLora'
export type BatteryLevel = 'unknown' | 'charging' | 'critical' | 'low' | 'normal'
export type SoundMode = 'unknown' | 'sound' | 'vibrate' | 'silent' | 'doNotDisturb'
export type LinkKind = 'ip' | 'bluetooth' | 'lora' | 'relayed'
export type DeliveryStatus = 'pending' | 'sent' | 'delivered' | 'failed' | 'read'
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
  /** The text without its location line, and the location (split by the core). */
  body: string
  location: SharedLocation | null
}

export interface LocalIdentity {
  peerId: string
  displayName: string
  listenPort: number
}

export interface UnreadCount {
  peerId: string | null
  count: number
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
  peerId: string
  state: CallState
  mode: CallMode
}

/** The Emergency Channel's key; a peer's conversation uses the peer id. */
export const EMERGENCY = '#emergency'
