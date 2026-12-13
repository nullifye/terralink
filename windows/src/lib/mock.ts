// A stand-in for the Rust shell when the UI runs in a browser: sample peers, messages and calls,
// enough to preview every screen. Not part of the Windows app's behaviour.

import type { CallMode, KnownPeer, Message, PeerInfo, PeerStatus } from './types'
import { EMERGENCY } from './types'

type Handler = (payload: any) => void
const handlers = new Map<string, Set<Handler>>()

export function listen(event: string, h: Handler) {
  if (!handlers.has(event)) handlers.set(event, new Set())
  handlers.get(event)!.add(h)
  return () => handlers.get(event)?.delete(h)
}

function emit(event: string, payload: unknown) {
  handlers.get(event)?.forEach((h) => h(payload))
}

const now = () => Math.floor(Date.now() / 1000)
const me = { peerId: 'a3f9c2e17b4d6058e1c2a9f03b7d4e61', displayName: 'Raf (Surface)', listenPort: 45001 }

function status(p: Partial<PeerStatus>): PeerStatus {
  return {
    route: 'wifi', isDirect: true, canCall: true, callHint: 'Call', subtitle: '', mapCaption: '', chatDetail: '',
    routeLabel: '', routeQuality: 'Good · Wi-Fi', distanceLabel: '~4 m', signalLabel: '-58 dBm · Good',
    deviceName: 'Unknown', batteryLabel: 'Unknown', batteryLevel: 'unknown', soundLabel: 'Ringer on',
    isQuiet: false, beaconLabel: 'Emergency · every 5 s', ...p,
  }
}

function peer(p: Partial<PeerInfo>): PeerInfo {
  return {
    peerId: '', displayName: '', ipAddress: '192.168.1.20', port: 45001, hopCount: 1, routeParent: '',
    linkKind: 'ip', slowRoute: false, lastSeenEpoch: now(), firstSeenEpoch: now() - 3600, deviceBrand: '',
    deviceModel: '', osVersion: '', appVersion: '0.5.4', rssiDbm: -58, estimatedMeters: 4, batteryPercent: 255,
    batteryCharging: false, beaconIntervalSecs: 5, networkMode: 'Local LAN', directNeighbors: 2, reachablePeers: 4,
    soundMode: 'sound', volumePercent: 70, signalBars: 3, status: status({}), ...p,
  }
}

const peers: PeerInfo[] = [
  peer({
    peerId: 'b81e4f0c9a2d47e6b1c3d5f7a9e0c2b4', displayName: 'Aina’s Pixel', ipAddress: '192.168.1.23',
    deviceBrand: 'Google', deviceModel: 'Pixel 8', osVersion: 'Android 16', batteryPercent: 62,
    status: status({
      subtitle: 'Google Pixel 8 · Android 16 · ~4 m', chatDetail: 'Pixel 8 (Android 16) · ~4 m (-58 dBm)',
      routeLabel: 'Direct P2P · 192.168.1.23:45001', deviceName: 'Google Pixel 8', batteryLabel: '62%',
      batteryLevel: 'normal',
    }),
  }),
  peer({
    peerId: 'c2d4e6f8a0b1c3d5e7f9a1b3c5d7e9f1', displayName: 'Hafiz’s MacBook', ipAddress: '192.168.1.31',
    osVersion: 'macOS 15.4', batteryPercent: 18, soundMode: 'silent', volumePercent: 0, signalBars: 2,
    status: status({
      subtitle: 'MacBook Air · macOS 15.4 · ~12 m', chatDetail: 'MacBook Air (macOS 15.4) · ~12 m',
      routeLabel: 'Direct P2P · 192.168.1.31:45001', deviceName: 'MacBook Air', batteryLabel: '18% · Low',
      batteryLevel: 'low', soundLabel: 'Silent', isQuiet: true, routeQuality: 'Fair · Wi-Fi',
    }),
  }),
  peer({
    peerId: 'd9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4', displayName: 'Siti', hopCount: 2, linkKind: 'relayed', signalBars: 2,
    status: status({
      route: 'mesh', isDirect: false, canCall: false, callHint: 'Calls need a direct link', subtitle: '2 hops via Aina’s Pixel',
      chatDetail: '2 hops away', routeLabel: '2 hops via Aina’s Pixel', routeQuality: 'Fair · 2 hops', distanceLabel: '2 hops · out of direct range',
      signalLabel: 'Relayed',
    }),
  }),
  peer({
    peerId: 'e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6', displayName: 'Base Camp', linkKind: 'lora', slowRoute: true, signalBars: 1,
    status: status({
      route: 'lora', canCall: false, callHint: 'Voice needs Wi-Fi', subtitle: 'LoRa · Meshtastic radio', chatDetail: 'LoRa radio · text only',
      routeLabel: 'LoRa radio', routeQuality: 'Weak · LoRa -112 dBm', signalLabel: '-112 dBm · Weak',
    }),
  }),
]

const known: KnownPeer[] = [
  {
    peerId: 'f0e1d2c3b4a5968778695a4b3c2d1e0f', displayName: 'Zul', lastIp: '192.168.1.40', lastPort: 45001,
    firstSeenEpoch: now() - 86400 * 9, lastSeenEpoch: now() - 3 * 3600, connectionCount: 6, isTrusted: true,
    isBlocked: false, hasRequest: false, batteryPercent: 81, batteryCharging: true, soundMode: 'sound',
    volumePercent: 60, lastSeenLabel: '3 h ago',
  },
  {
    peerId: '0a1b2c3d4e5f60718293a4b5c6d7e8f9', displayName: 'Unknown Phone', lastIp: '192.168.1.77', lastPort: 45001,
    firstSeenEpoch: now() - 7200, lastSeenEpoch: now() - 1800, connectionCount: 1, isTrusted: false,
    isBlocked: false, hasRequest: true, batteryPercent: 255, batteryCharging: false, soundMode: 'unknown',
    volumePercent: 255, lastSeenLabel: '30 min ago',
  },
]

function msg(m: Partial<Message>): Message {
  return {
    messageId: crypto.randomUUID(), senderId: me.peerId, senderName: me.displayName, recipientId: null, text: '',
    timestampEpoch: now(), hops: 0, isOutgoing: true, status: 'sent', call: null, isRequest: false, body: '',
    location: null, ...m,
  }
}

const aina = peers[0]
const history: Record<string, Message[]> = {
  [EMERGENCY]: [
    msg({ senderId: peers[2].peerId, senderName: 'Siti', isOutgoing: false, hops: 2, status: 'delivered', timestampEpoch: now() - 1500,
      body: 'Water at the school hall is 30 cm and rising. Moving people upstairs.', }),
    msg({ senderId: aina.peerId, senderName: aina.displayName, isOutgoing: false, hops: 1, status: 'delivered', timestampEpoch: now() - 1260,
      body: 'Two injured at the bridge, need help', location: { latitude: 3.07381, longitude: 101.51833, accuracyM: 12 } }),
    msg({ timestampEpoch: now() - 1100, body: 'On my way with the first aid kit.', status: 'sent' }),
  ],
  [aina.peerId]: [
    msg({ senderId: aina.peerId, senderName: aina.displayName, recipientId: me.peerId, isOutgoing: false, status: 'delivered', hops: 1, timestampEpoch: now() - 5400, body: 'Are you at the community centre?' }),
    msg({ recipientId: aina.peerId, timestampEpoch: now() - 5300, body: 'Yes, near the main door. The generator is running.', status: 'read' }),
    msg({ recipientId: aina.peerId, timestampEpoch: now() - 4000, body: '', status: 'read', call: { mode: 'fullDuplex', outcome: 'completed', durationSecs: 184 } }),
    msg({ senderId: aina.peerId, senderName: aina.displayName, recipientId: me.peerId, isOutgoing: false, status: 'delivered', hops: 1, timestampEpoch: now() - 600, body: 'Bring the radio when you come. https://meshtastic.org has the channel settings.' }),
    msg({ recipientId: aina.peerId, timestampEpoch: now() - 420, body: 'Will do. Leaving in 10 minutes.', status: 'delivered' }),
    msg({ recipientId: aina.peerId, timestampEpoch: now() - 60, body: 'Is the road by the river open?', status: 'sent' }),
  ],
}
history[EMERGENCY].concat(history[aina.peerId]).forEach((m) => (m.text = m.body))

const key = (id: string | null) => id ?? EMERGENCY
let call: { peerId: string; mode: CallMode; since: number } | null = null

export function invoke(cmd: string, a: any): unknown {
  switch (cmd) {
    case 'start':
    case 'identity':
      return { ...me, displayName: a?.name ?? me.displayName }
    case 'app_version':
      return '0.5.4'
    case 'set_display_name':
      me.displayName = a.name
      return me
    case 'list_peers':
      return peers
    case 'known_peers':
      return known
    case 'connectivity':
      return { mode: 'Wi-Fi', address: '192.168.1.14' }
    case 'accent_color':
      return null
    case 'unread_counts':
      return [{ peerId: null, count: 2 }, { peerId: peers[1].peerId, count: 3 }, { peerId: known[1].peerId, count: 1 }]
    case 'history':
      return history[key(a.peerId)] ?? []
    case 'history_before':
    case 'history_from':
      return history[key(a.peerId)] ?? []
    case 'search':
      return (history[key(a.peerId)] ?? []).filter((m) => m.body.toLowerCase().includes(String(a.query).toLowerCase())).reverse()
    case 'send': {
      const location = a.location ? { latitude: a.location.latitude, longitude: a.location.longitude, accuracyM: a.location.accuracy ? Math.round(a.location.accuracy) : null } : null
      const m = msg({ recipientId: a.peerId, body: a.text.trim() || (location ? 'Sharing my location' : ''), location, status: a.peerId ? 'pending' : 'sent' })
      ;(history[key(a.peerId)] ??= []).push(m)
      setTimeout(() => emit('message', m), 50)
      if (a.peerId) {
        setTimeout(() => emit('status', { messageId: m.messageId, status: 'sent' }), 500)
        setTimeout(() => emit('status', { messageId: m.messageId, status: 'delivered' }), 1500)
      }
      return m.messageId
    }
    case 'peer_details':
      return {
        peerId: a.peerId, safetyNumber: '37281 90412 55830 21947 68305 11492 83716 40258 97163 52804 61937 28450', verified: false,
        rttMs: 14.2, firstContactEpoch: now() - 86400 * 3, messagesSent: 24, messagesReceived: 31, calls: 2, trusted: false,
        blocked: false, connectionCount: 5, knownSinceEpoch: now() - 86400 * 3,
      }
    case 'relative_time':
      return '5 min ago'
    case 'location_from_you':
      return '470 m SE of you'
    case 'current_location':
      return new Promise((r) => setTimeout(() => r({ latitude: 3.06912, longitude: 101.52214, accuracy: 18 }), 900))
    case 'trusted_only':
    case 'set_trusted_only':
      return !!a?.enabled
    case 'read_receipts':
      return true
    case 'set_read_receipts':
      return a.enabled
    case 'start_call':
      call = { peerId: a.peerId, mode: a.mode, since: now() }
      emit('call', { peerId: a.peerId, state: 'ringingOutgoing', mode: a.mode })
      setTimeout(() => emit('call', { peerId: a.peerId, state: 'ringingRemote', mode: a.mode }), 600)
      setTimeout(() => emit('call', { peerId: a.peerId, state: 'connected', mode: a.mode }), 2500)
      return null
    case 'end_call':
    case 'reject_call':
      if (call) emit('call', { peerId: call.peerId, state: 'ended', mode: call.mode })
      call = null
      return null
    case 'call_stats':
      return call && { peerId: call.peerId, mode: call.mode, durationSecs: now() - call.since, packetLossPct: 0.4, bitrateKbps: 18.6, bufferMs: 60, packetsSent: 900, packetsReceived: 897, transmitting: false, muted: false }
    default:
      return null
  }
}

/** For previews: `?incoming` rings a call from Aina. */
if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('incoming')) {
  setTimeout(() => {
    call = { peerId: aina.peerId, mode: 'fullDuplex', since: now() }
    emit('call', { peerId: aina.peerId, state: 'ringingIncoming', mode: 'fullDuplex' })
  }, 300)
}
