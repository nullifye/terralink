// A stand-in for the Rust shell when the UI runs in a browser: sample peers, messages and calls,
// enough to preview every screen. Not part of the Windows app's behaviour.

import type { ActiveSos, AlertState, CallMode, GroupInfo, KnownPeer, LoraState, MailboxUsage, Message, PeerInfo, PeerStatus, PinnedSite, Release, ShownAlerts } from './types'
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
    soundMode: 'sound', volumePercent: 70, signalBars: 3, status: status({}), avatar: 0, ...p,
  }
}

const peers: PeerInfo[] = [
  peer({
    peerId: 'b81e4f0c9a2d47e6b1c3d5f7a9e0c2b4', displayName: 'Aina’s Pixel', ipAddress: '192.168.1.23', avatar: 1 + 4 * 16 + 2,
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
    peerId: 'd9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4', displayName: 'Siti', hopCount: 2, avatar: 1 + 12 * 16 + 5, linkKind: 'relayed', signalBars: 2,
    status: status({
      route: 'mesh', isDirect: false, canCall: true, callHint: 'Call', subtitle: '2 hops via Aina’s Pixel',
      chatDetail: '2 hops away', routeLabel: 'Via mesh · 2 hops · calls work', routeQuality: 'Fair · 2 hops', distanceLabel: '2 hops · out of direct range',
      signalLabel: 'Relayed',
    }),
  }),
  peer({
    peerId: 'e1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6', displayName: 'Base Camp', linkKind: 'lora', slowRoute: true, signalBars: 1,
    status: status({
      route: 'lora', canCall: false, callHint: 'Voice calls need Wi-Fi or Bluetooth', subtitle: 'LoRa · Meshtastic radio', chatDetail: 'LoRa radio · text only',
      routeLabel: 'LoRa radio', routeQuality: 'Weak · LoRa -112 dBm', signalLabel: '-112 dBm · Weak',
    }),
  }),
]

const known: KnownPeer[] = [
  {
    peerId: peers[0].peerId, displayName: peers[0].displayName, lastIp: '192.168.1.23', lastPort: 45001,
    firstSeenEpoch: now() - 86400 * 3, lastSeenEpoch: now(), connectionCount: 5, isTrusted: true,
    isBlocked: false, hasRequest: false, batteryPercent: 62, batteryCharging: false, soundMode: 'sound',
    volumePercent: 70, avatar: 0, lastSeenLabel: 'just now',
  },
  {
    peerId: peers[2].peerId, displayName: 'Siti', lastIp: '', lastPort: 0,
    firstSeenEpoch: now() - 86400, lastSeenEpoch: now(), connectionCount: 2, isTrusted: true,
    isBlocked: false, hasRequest: false, batteryPercent: 255, batteryCharging: false, soundMode: 'sound',
    volumePercent: 70, avatar: 0, lastSeenLabel: 'just now',
  },
  {
    peerId: 'f0e1d2c3b4a5968778695a4b3c2d1e0f', displayName: 'Zul', lastIp: '192.168.1.40', lastPort: 45001,
    firstSeenEpoch: now() - 86400 * 9, lastSeenEpoch: now() - 3 * 3600, connectionCount: 6, isTrusted: true,
    isBlocked: false, hasRequest: false, batteryPercent: 81, batteryCharging: true, soundMode: 'sound',
    volumePercent: 60, avatar: 1 + 7 * 16 + 4, lastSeenLabel: '3 h ago',
  },
  {
    peerId: '0a1b2c3d4e5f60718293a4b5c6d7e8f9', displayName: 'Unknown Phone', lastIp: '192.168.1.77', lastPort: 45001,
    firstSeenEpoch: now() - 7200, lastSeenEpoch: now() - 1800, connectionCount: 1, isTrusted: false,
    isBlocked: false, hasRequest: true, batteryPercent: 255, batteryCharging: false, soundMode: 'unknown',
    volumePercent: 255, avatar: 0, lastSeenLabel: '30 min ago',
  },
]

/** "Open at login" in the preview. */
let loginOn = false

function msg(m: Partial<Message>): Message {
  return {
    messageId: crypto.randomUUID(), senderId: me.peerId, senderName: me.displayName, recipientId: null, text: '',
    timestampEpoch: now(), hops: 0, isOutgoing: true, status: 'sent', call: null, isRequest: false, groupId: null,
    body: '', location: null, voice: null, receipts: null, ...m,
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
    msg({ recipientId: aina.peerId, timestampEpoch: now() - 60, body: 'Is the road by the river open?', status: 'held' }),
    msg({ senderId: aina.peerId, senderName: aina.displayName, recipientId: me.peerId, isOutgoing: false, status: 'delivered', hops: 1, timestampEpoch: now() - 30,
      voice: { durationMs: 12_400, waveform: Array.from({ length: 40 }, (_, i) => Math.round(128 + 110 * Math.sin(i / 2.3) * Math.cos(i / 7))) } }),
  ],
}

// Two groups: one this PC made (admin), one Aina made.
const member = (p: { peerId: string; displayName: string }, reachable = true) =>
  ({ peerId: p.peerId, displayName: p.displayName, isMe: p.peerId === me.peerId, isReachable: reachable, canCall: reachable })
const groups: GroupInfo[] = [
  {
    groupId: '7c1e5a90d2b84f63a0e9c4d71b2f8e05', name: 'Relief team', adminId: me.peerId, isAdmin: true,
    members: [member(me), member(aina), member(peers[2]), member(known[2], false)], left: false, canCall: true,
  },
  {
    groupId: '2b9d0e7f4a6c41d8b3e5f1a2c9d07e46', name: 'Kampung watch', adminId: aina.peerId, isAdmin: false,
    members: [member(aina), member(me), member(peers[2])], left: false, canCall: true,
  },
]
const relief = groups[0].groupId
const watch = groups[1].groupId
history[relief] = [
  msg({ groupId: relief, senderId: aina.peerId, senderName: aina.displayName, isOutgoing: false, hops: 1, timestampEpoch: now() - 4 * 86400, body: 'Group for the flood relief team. Keep it short, please.' }),
  msg({ groupId: relief, timestampEpoch: now() - 4 * 86400 + 90, body: 'Understood.', receipts: { members: 3, delivered: 3, read: 3 } }),
  msg({ groupId: relief, senderId: peers[2].peerId, senderName: 'Siti', isOutgoing: false, hops: 2, timestampEpoch: now() - 86400, body: 'The school hall is open. Keys are with the caretaker.' }),
  msg({ groupId: relief, timestampEpoch: now() - 86400 + 60, body: 'Good, we will meet there tomorrow.', receipts: { members: 3, delivered: 3, read: 3 } }),
  msg({ groupId: relief, timestampEpoch: now() - 3000, body: 'Team: meet at the school hall at 5.', receipts: { members: 3, delivered: 3, read: 3 } }),
  msg({ groupId: relief, timestampEpoch: now() - 2900, body: 'Bring torches.', receipts: { members: 3, delivered: 3, read: 1 } }),
  msg({ groupId: relief, senderId: aina.peerId, senderName: aina.displayName, isOutgoing: false, hops: 1, timestampEpoch: now() - 2700, body: 'Bringing the generator fuel.' }),
  msg({ groupId: relief, timestampEpoch: now() - 2400, call: { mode: 'pushToTalk', outcome: 'completed', durationSecs: 96 } }),
  msg({ groupId: relief, senderId: peers[2].peerId, senderName: 'Siti', isOutgoing: false, hops: 2, timestampEpoch: now() - 300, body: 'Road by the river is closed, take the hill road.' }),
  msg({ groupId: relief, timestampEpoch: now() - 200, body: 'Thanks, taking the hill road.', receipts: { members: 3, delivered: 1, read: 1 } }),
]
history[watch] = [
  msg({ groupId: watch, senderId: aina.peerId, senderName: aina.displayName, isOutgoing: false, hops: 1, timestampEpoch: now() - 7200, body: 'Night patrol starts at 10.' }),
]
Object.values(history).flat().forEach((m) => (m.text = m.body))
const group = (id: string) => groups.find((g) => g.groupId === id)
const updated = (g: GroupInfo) => {
  setTimeout(() => emit('group', g), 20)
  return g
}

// Phase 2 sample state: one pinned site, a LoRa radio to find, and a newer release.
const pinned: PinnedSite[] = [
  { address: '10.20.0.5', port: 45001, label: 'Relief HQ', peerId: '', peerName: '', connected: false },
]
let lora: LoraState = { phase: 'none', name: '', detail: '', scanning: false, found: [], pinNeeded: false }
const setLora = (p: Partial<LoraState>) => { lora = { ...lora, ...p }; emit('lora', lora) }
const release: Release = {
  version: '0.5.5', notes: '- Mesh map on Windows\n- LoRa radios over Bluetooth\n- In-app updates',
  pageUrl: 'https://github.com/nullifye/terralink/releases/tag/v0.5.5',
  url: 'https://github.com/nullifye/terralink/releases/download/v0.5.5/TerraLink-0.5.5-windows-x64.exe',
  name: 'TerraLink-0.5.5-windows-x64.exe', size: 11_534_336, newer: true,
}
let cancelled = false

function diagnostics() {
  const rows = peers.map((p, i) => ({
    peerId: p.peerId, displayName: p.displayName, present: true,
    route: p.status.route === 'lora' ? 'LoRa radio 1, node !9e1c2a40' : p.hopCount > 1 ? `via ${peers[0].displayName} (${p.hopCount} hops)` : `Wi-Fi 192.168.1.${20 + i}:45001`,
    heardSecsAgo: 2 + i * 3, ipHeardSecsAgo: p.status.route === 'lora' ? null : 2 + i * 3,
    loraHeardSecsAgo: p.status.route === 'lora' ? 40 : null, signalBars: p.signalBars,
    rttMs: p.status.route === 'lora' ? null : 12 + i * 9, rssiDbm: p.rssiDbm, queuedMessages: i === 2 ? 1 : 0,
    linkRestarts: 0, connectFailures: i, refused: 0, bluetoothDrops: 0, note: '',
  }))
  const report = ['TerraLink 0.5.4 (Windows)', 'Network: Wi-Fi 192.168.1.14', 'Beacon: every 5 s', '']
    .concat(rows.map((r) => `${r.displayName.padEnd(16)} ${r.route.padEnd(9)} heard ${r.heardSecsAgo}s ago  rtt ${r.rttMs ?? '-'} ms`))
    .join('\n')
  return { networkMode: 'Wi-Fi', beaconIntervalSecs: 5, fastBeacons: false, bluetoothLinks: 0, peers: rows, report }
}

const key = (id: string | null) => id ?? EMERGENCY
let avatar = 0
let mailbox: MailboxUsage = { enabled: true, messages: 3, recipients: 2, bytes: 14_336 }
let recordingSince = 0
const voiceDurations = new Map<string, number>()

/** A 16 kHz mono WAV: a soft tone that wavers, as long as the clip. */
function wav(ms: number): ArrayBuffer {
  const n = Math.round((ms / 1000) * 16000)
  const buf = new ArrayBuffer(44 + n * 2)
  const v = new DataView(buf)
  const text = (o: number, t: string) => [...t].forEach((c, i) => v.setUint8(o + i, c.charCodeAt(0)))
  text(0, 'RIFF'); v.setUint32(4, 36 + n * 2, true); text(8, 'WAVEfmt ')
  v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true)
  v.setUint32(24, 16000, true); v.setUint32(28, 32000, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true)
  text(36, 'data'); v.setUint32(40, n * 2, true)
  for (let i = 0; i < n; i++) v.setInt16(44 + i * 2, Math.round(4000 * Math.sin(i / 16) * Math.abs(Math.sin(i / 4000))), true)
  return buf
}

function removeMessage(id: string) {
  for (const list of Object.values(history)) {
    const i = list.findIndex((m) => m.messageId === id)
    if (i >= 0) list.splice(i, 1)
  }
}
let call: { peerId: string; mode: CallMode; since: number; groupId: string | null } | null = null
let participants: string[] = []

export function invoke(cmd: string, a: any): unknown {
  if (cmd.startsWith('quick_share_')) return quickShare(cmd, a)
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
      return [
        { peerId: null, count: 2, groupId: null }, { peerId: peers[1].peerId, count: 3, groupId: null },
        { peerId: known[3].peerId, count: 1, groupId: null }, { peerId: null, count: 1, groupId: relief },
      ]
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
    case 'voice_start':
      recordingSince = Date.now()
      setTimeout(() => recordingSince && Date.now() - recordingSince >= 60_000 && emit('voice-limit', null), 60_000)
      return null
    case 'voice_cancel':
      recordingSince = 0
      return null
    case 'voice_send': {
      const ms = Math.min(60_000, Date.now() - recordingSince)
      recordingSince = 0
      if (ms < 500) return null
      const waveform = Array.from({ length: 40 }, () => Math.round(40 + Math.random() * 215))
      const m = msg({ recipientId: a.groupId ? null : a.peerId, groupId: a.groupId, voice: { durationMs: ms, waveform }, status: a.groupId ? 'sent' : 'pending' })
      voiceDurations.set(m.messageId, ms)
      ;(history[a.groupId ?? key(a.peerId)] ??= []).push(m)
      setTimeout(() => emit('message', m), 50)
      if (!a.groupId) setTimeout(() => emit('status', { messageId: m.messageId, status: 'delivered' }), 1200)
      return m.messageId
    }
    case 'voice_clip': {
      const m = Object.values(history).flat().find((x) => x.messageId === a.messageId)
      return wav(m?.voice?.durationMs ?? voiceDurations.get(a.messageId) ?? 3000)
    }
    case 'delete_message':
      removeMessage(a.messageId)
      return true
    case 'delete_conversation':
    case 'delete_emergency_history':
      history[key(a?.peerId ?? null)] = []
      return null
    case 'delete_group_history':
      history[a.groupId] = []
      return null
    case 'message_info': {
      const m = Object.values(history).flat().find((x) => x.messageId === a.messageId)
      if (!m) return null
      return {
        messageId: m.messageId, isOutgoing: m.isOutgoing, sentAt: m.timestampEpoch, receivedAt: m.isOutgoing ? null : m.timestampEpoch + 2,
        deliveredAt: m.isOutgoing && (m.status === 'delivered' || m.status === 'read') ? m.timestampEpoch + 3 : null,
        readAt: m.status === 'read' ? m.timestampEpoch + 40 : null, hops: m.hops, arrival: m.isOutgoing ? null : 'Wi-Fi, direct',
        signal: null, attempts: m.isOutgoing ? 1 : 0, fromMailbox: false, mailboxHolders: m.status === 'held' ? 1 : 0,
        members: !m.receipts ? [] : (group(m.groupId!)?.members ?? []).filter((x) => !x.isMe).map((x, i) => ({
          peerId: x.peerId, displayName: x.displayName,
          deliveredAt: i < m.receipts!.delivered ? m.timestampEpoch + 4 + i : null,
          readAt: i < m.receipts!.read ? m.timestampEpoch + 60 + i : null,
          needsUpdate: i === 2 && i >= m.receipts!.delivered,
        })),
      }
    }
    case 'ping_peer': {
      const p = peers.find((x) => x.peerId === a.peerId)
      return new Promise((resolve, reject) => setTimeout(() => {
        if (!p) reject('Not reachable')
        else if (p.slowRoute) resolve({ rttMs: null, hopsThere: 0, hopsBack: 0, route: '', signal: null })
        else resolve({ rttMs: 18.4 + p.hopCount * 21, hopsThere: p.hopCount, hopsBack: p.hopCount,
          route: p.hopCount > 1 ? `Wi-Fi via ${peers[0].displayName}` : 'Wi-Fi, direct', signal: p.hopCount > 1 ? null : '−58 dBm' })
      }, 900))
    }
    case 'mailbox_usage':
      return mailbox
    case 'set_mailbox_enabled':
      mailbox = a.enabled ? { ...mailbox, enabled: true } : { enabled: false, messages: 0, recipients: 0, bytes: 0 }
      return mailbox
    case 'avatar':
      return avatar
    case 'set_avatar':
      avatar = a.avatar
      return avatar
    case 'list_groups':
      return groups
    case 'get_group':
      return group(a.groupId) ?? null
    case 'create_group': {
      const g: GroupInfo = {
        groupId: crypto.randomUUID().replaceAll('-', ''), name: a.name, adminId: me.peerId, isAdmin: true,
        members: [member(me), ...a.memberIds.map((id: string) => member({ peerId: id, displayName: known.find((k) => k.peerId === id)?.displayName ?? id }))],
        left: false, canCall: true,
      }
      groups.unshift(g)
      return updated(g)
    }
    case 'add_group_members': {
      const g = group(a.groupId)!
      for (const id of a.memberIds) g.members.push(member({ peerId: id, displayName: known.find((k) => k.peerId === id)?.displayName ?? id }))
      return updated(g)
    }
    case 'remove_group_member': {
      const g = group(a.groupId)!
      g.members = g.members.filter((m) => m.peerId !== a.peerId)
      return updated(g)
    }
    case 'rename_group': {
      const g = group(a.groupId)!
      g.name = a.name
      return updated(g)
    }
    case 'leave_group': {
      const g = group(a.groupId)!
      if (!g.isAdmin) g.members = g.members.filter((m) => !m.isMe)
      g.left = true
      g.canCall = false
      setTimeout(() => emit('group-removed', g.groupId), 20)
      return null
    }
    case 'delete_group': {
      const i = groups.findIndex((g) => g.groupId === a.groupId)
      if (i >= 0) groups.splice(i, 1)
      delete history[a.groupId]
      setTimeout(() => emit('group-removed', a.groupId), 20)
      return null
    }
    case 'send_group_message': {
      const members = (group(a.groupId)?.members.length ?? 1) - 1
      const m = msg({ groupId: a.groupId, body: a.text.trim(), text: a.text.trim(), receipts: { members, delivered: 0, read: 0 } })
      ;(history[a.groupId] ??= []).push(m)
      setTimeout(() => emit('message', m), 50)
      for (let n = 1; n <= members; n++) {
        setTimeout(() => emit('group-receipts', { messageId: m.messageId, receipts: { members, delivered: n, read: 0 } }), 1500 * n)
      }
      return m.messageId
    }
    case 'group_history':
      return (history[a.groupId] ?? []).slice(-a.limit)
    case 'group_history_before':
      return []
    case 'mark_group_read':
      return null
    case 'start_group_call': {
      const g = group(a.groupId)!
      call = { peerId: me.peerId, mode: a.mode, since: now(), groupId: g.groupId }
      const ev = (state: string) => emit('call', { peerId: me.peerId, state, mode: a.mode, groupId: g.groupId })
      ev('ringingOutgoing')
      setTimeout(() => ev('ringingRemote'), 600)
      setTimeout(() => {
        participants = [me.peerId, aina.peerId]
        emit('call-participants', participants)
        ev('connected')
      }, 2000)
      setTimeout(() => {
        participants = [me.peerId, aina.peerId, peers[2].peerId]
        emit('call-participants', participants)
      }, 3500)
      if (a.mode === 'pushToTalk') {
        setTimeout(() => emit('ptt', { peerId: aina.peerId, talking: true }), 5000)
        setTimeout(() => emit('ptt', { peerId: aina.peerId, talking: false }), 8000)
      }
      return null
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
      call = { peerId: a.peerId, mode: a.mode, since: now(), groupId: null }
      emit('call', { peerId: a.peerId, state: 'ringingOutgoing', mode: a.mode, groupId: null })
      setTimeout(() => emit('call', { peerId: a.peerId, state: 'ringingRemote', mode: a.mode, groupId: null }), 600)
      setTimeout(() => emit('call', { peerId: a.peerId, state: 'connected', mode: a.mode, groupId: null }), 2500)
      return null
    case 'accept_call':
      if (call) {
        if (call.groupId) {
          participants = [call.peerId, me.peerId, peers[2].peerId]
          emit('call-participants', participants)
        }
        emit('call', { peerId: call.peerId, state: 'connected', mode: call.mode, groupId: call.groupId })
      }
      return null
    case 'end_call':
    case 'reject_call':
      if (call) emit('call', { peerId: call.peerId, state: 'ended', mode: call.mode, groupId: call.groupId })
      call = null
      participants = []
      return null
    case 'call_stats':
      return call && {
        peerId: call.peerId, mode: call.mode, durationSecs: now() - call.since, packetLossPct: 0.4, bitrateKbps: 18.6,
        bufferMs: 60, packetsSent: 900, packetsReceived: 897, transmitting: false, muted: false,
        transport: call.peerId === peers[2].peerId ? 'Wi-Fi · 2 hops' : 'Wi-Fi', groupId: call.groupId, participants,
      }
    case 'diagnostics':
      return diagnostics()
    case 'radio_status':
      return lora.phase === 'connected' ? [{ radioId: 1, name: lora.name, nodeNum: 0x9e1c2a40, ready: true, loraPeers: 1, queued: 0 }] : []
    case 'pinned_sites':
      return pinned
    case 'pin_site':
      pinned.push({ address: a.ip, port: a.port, label: a.label ?? '', peerId: '', peerName: '', connected: false })
      return null
    case 'unpin_site': {
      const i = pinned.findIndex((p) => p.address === a.ip && p.port === a.port)
      if (i >= 0) pinned.splice(i, 1)
      return null
    }
    case 'lora_state':
      return lora
    case 'lora_scan':
      setLora({ scanning: true, found: [] })
      setTimeout(() => setLora({ found: [{ address: 'e4b06a1c2f30', name: 'Meshtastic_2f30', rssi: -64 }] }), 1200)
      setTimeout(() => setLora({ scanning: false }), 4000)
      return null
    case 'lora_connect':
      setLora({ phase: 'connecting', name: a.name, detail: 'Connecting…', scanning: false })
      setTimeout(() => setLora({ pinNeeded: true, detail: 'Pairing…' }), 900)
      return null
    case 'lora_pin':
      if (a.pin) setTimeout(() => setLora({ phase: 'connected', detail: 'Ready', pinNeeded: false }), 700)
      else setLora({ phase: 'waiting', detail: 'Pairing cancelled', pinNeeded: false })
      return null
    case 'lora_forget':
      setLora({ phase: 'none', name: '', detail: '', pinNeeded: false })
      return null
    case 'loud_alerts':
      return true
    case 'set_loud_alerts':
      return a.enabled
    case 'shown_alerts':
      return shown
    case 'answer_alert':
      shown = a.action === 'hush' ? { ...shown, sounding: null } : { alerts: shown.alerts.slice(1), sounding: null }
      emit('alerts', shown)
      return null
    case 'location_allowed':
      return !new URLSearchParams(location.search).has('nolocation')
    case 'active_sos':
      return sos
    case 'send_sos':
      sos = { startedEpoch: now(), location: null, people: peers.slice(0, 3).map((p, i) => ({ peerId: p.peerId, name: p.displayName, ...SOS_STATES[i] })) }
      setTimeout(() => {
        if (sos) emit('sos', (sos = { ...sos, people: sos.people.map((p, i) => (i === 0 ? { ...p, state: 'OnMyWay', label: 'On my way' } : p)) }))
      }, 2500)
      return false
    case 'send_sos_location':
      return new Promise((r) => setTimeout(() => {
        if (sos) sos = { ...sos, location: { latitude: 3.06912, longitude: 101.52214, accuracyM: 18 } }
        r(null)
      }, 1200))
    case 'end_sos':
      sos = null
      return null
    case 'ring_peer':
      emit('ring-state', { peerId: a.peerId, state: 'Waiting', label: 'Reaching their device…' })
      setTimeout(() => emit('ring-state', { peerId: a.peerId, state: 'Sounding', label: 'Ringing' }), 800)
      return null
    case 'stop_ring':
      emit('ring-state', { peerId: a.peerId, state: 'Stopped', label: 'Stopped' })
      return null
    case 'bluetooth_state':
      return { available: true, on: true, scanning: true, advertising: true, listenOnly: false, links: true }
    case 'setup_status':
      return {
        network: { mode: 'Wi-Fi', address: '192.168.1.14' },
        bluetooth: { available: true, on: true, scanning: true, advertising: true, listenOnly: false, links: true },
        firewall: 'missing', microphone: true, location: false, notifications: true,
      }
    case 'update_check':
      return new Promise((r) => setTimeout(() => r(release), 600))
    case 'update_is_newer':
      return release.newer
    case 'login_get':
      return loginOn
    case 'login_set':
      loginOn = a.on
      return loginOn
    case 'update_downloaded':
      return null
    case 'update_download':
      cancelled = false
      return new Promise((resolve, reject) => {
        let got = 0
        const tick = () => {
          if (cancelled) return reject('Download cancelled')
          got = Math.min(release.size, got + release.size / 12)
          emit('update-progress', got / release.size)
          if (got >= release.size) resolve({ path: 'C:\\Tools\\TerraLink\\' + release.name, installable: true })
          else setTimeout(tick, 150)
        }
        tick()
      })
    case 'update_cancel':
      cancelled = true
      return null
    case 'update_install':
      return null
    default:
      return null
  }
}

// ---- Quick Share: one device to send to, and one that asks 2 s after Receive is switched on ----

let shareId = 0
let shareTimer: ReturnType<typeof setInterval> | undefined
const share = (id: number, type: string, more = {}) => emit('quick-share', { id, type, ...more })

const mockText = 'Meeting point: community hall, Jalan Sungai 3.\nBring water and the small radio.\nMap: https://www.openstreetmap.org/#map=17/3.06870/101.49720'
let textOffer: string | null = null

/** As in quickshare/src/text.rs. */
function aboutText(text: string) {
  const site = /^https?:\/\/([^/\s]+)\S*$/i.exec(text.trim())
  return { link: !!site, title: site ? site[1].toLowerCase() : `${[...text].length} characters`, size: new TextEncoder().encode(text).length }
}

/** Not a real code: the right size and corners, the rest at random. */
function fakeCode(): boolean[][] {
  const n = 33
  return Array.from({ length: n }, (_, y) => Array.from({ length: n }, (_, x) => {
    for (const [cx, cy] of [[3, 3], [n - 4, 3], [3, n - 4]]) {
      const d = Math.max(Math.abs(x - cx), Math.abs(y - cy))
      if (d <= 4) return d !== 4 && d !== 2
    }
    return Math.random() < 0.5
  }))
}

function moveFiles(id: number, total: number, end: () => void) {
  const speed = 24_000_000
  let done = 0
  share(id, 'accepted')
  clearInterval(shareTimer)
  shareTimer = setInterval(() => {
    done = Math.min(total, done + speed / 4)
    share(id, 'progress', { done, total, bytesPerSec: speed })
    if (done < total) return
    clearInterval(shareTimer)
    end()
    share(id, 'finished')
  }, 250)
}

function quickShare(cmd: string, a: any): unknown {
  switch (cmd) {
    case 'quick_share_default_name':
      return 'Raf-Surface'
    case 'quick_share_receive': {
      const id = ++shareId
      // `?gettext` or `?getlink`: a text comes instead of files.
      const q = new URLSearchParams(location.search)
      textOffer = q.has('getlink') ? 'https://github.com/nullifye/terralink' : q.has('gettext') ? mockText : null
      if (textOffer !== null) {
        const about = aboutText(textOffer)
        setTimeout(() => share(id, 'request', { device: 'Aina’s Pixel', kind: 'phone', code: '4821', files: [], text: about, total: about.size, wifi: 'nothing' }), 2000)
        return null
      }
      setTimeout(() => share(id, 'request', {
        text: null,
        device: 'Aina’s Pixel', kind: 'phone', code: '4821', files: [{ name: 'Flooded road.mp4', size: 182_000_000 }, { name: 'Map.pdf', size: 2_400_000 }], total: 184_400_000, wifi: new URLSearchParams(location.search).has('wifioff') ? 'turnOn' : 'leave',
      }), 2000)
      return null
    }
    case 'quick_share_clipboard': {
      // `?link`, `?picture`, `?files`, `?folder` or `?empty`: what was copied, instead of text.
      const q = new URLSearchParams(location.search)
      const file = (name: string, size: number) => ({ path: `C:\\Users\\Raf\\Documents\\${name}`, name, size })
      if (q.has('picture')) return { files: [file(a.picture, 812_000)], text: '', leftOut: 0 }
      if (q.has('files')) return { files: [file('Report.docx', 48_200), file('Map.pdf', 2_400_000)], text: '', leftOut: 0 }
      if (q.has('folder')) return { files: [], text: '', leftOut: 1 }
      return { files: [], text: q.has('empty') ? '' : q.has('link') ? 'https://github.com/nullifye/terralink' : mockText, leftOut: 0 }
    }
    case 'quick_share_about':
      if (a.text.length > 100 * 1024) throw 'The text is too long. Send it as a file instead.'
      return aboutText(a.text)
    case 'quick_share_answer':
      if (!a.accept) share(a.id, 'failed', { why: 'You declined.', network: false })
      else if (textOffer !== null) {
        const text = textOffer
        share(a.id, 'accepted')
        setTimeout(() => { share(a.id, 'text', { text, about: aboutText(text) }); share(a.id, 'finished') }, 400)
      }
      else moveFiles(a.id, 184_400_000, () => {
        for (const f of ['Flooded road.mp4', 'Map.pdf']) share(a.id, 'saved', { name: f, place: `C:\\Users\\Raf\\Downloads\\${f}` })
      })
      return null
    case 'quick_share_cancel':
      clearInterval(shareTimer)
      share(a.id, 'failed', { why: 'Cancelled.', network: false })
      return null
    case 'quick_share_pick':
      return [
        { path: 'C:\\Users\\Raf\\Videos\\Rescue drill at the community hall, full recording.mp4', name: 'Rescue drill at the community hall, full recording.mp4', size: 1_310_000_000 },
        { path: 'C:\\Users\\Raf\\Documents\\Contacts.xlsx', name: 'Contacts.xlsx', size: 48_200 },
      ]
    case 'quick_share_describe':
      return a.paths.map((path: string) => ({ path, name: path.split('\\').pop(), size: 2_400_000 }))
    case 'quick_share_shared':
      return []
    case 'quick_share_code':
      return fakeCode()
    case 'quick_share_look':
      setTimeout(() => emit('quick-share-devices', [
        { id: 'Zx1Q', name: 'Hafiz’s MacBook', kind: 'laptop', scanned: false, bluetooth: false }, { id: 'p9aB', name: 'Galaxy Tab', kind: 'tablet', scanned: false, bluetooth: false },
        { id: 'bluetooth-1', name: 'Android phone', kind: 'phone', scanned: false, bluetooth: true },
      ]), 1500)
      return null
    case 'quick_share_wifi_need':
      // `?wifioff`: as if this PC's Wi-Fi were switched off.
      return new URLSearchParams(location.search).has('wifioff') ? 'turnOn' : 'leave'
    case 'quick_share_send': {
      const id = ++shareId
      setTimeout(() => share(id, 'code', { code: '0917' }), 800)
      setTimeout(() => moveFiles(id, a.text === null ? 1_310_048_200 : a.text.length, () => {}), 3500)
      // `?lost`: the connection breaks on the way.
      if (new URLSearchParams(location.search).has('lost')) {
        setTimeout(() => {
          clearInterval(shareTimer)
          share(id, 'failed', { why: 'The connection was lost. Send the files again.', network: true })
        }, 6000)
      }
      return id
    }
    case 'quick_share_open':
    case 'quick_share_show':
      return false
    default:
      return null
  }
}

let sos: ActiveSos | null = null
const SOS_STATES: { state: AlertState; label: string }[] = [
  { state: 'Sounding', label: 'Sounding' },
  { state: 'TotalSilence', label: "Can't sound: Total silence is on" },
  { state: 'Waiting', label: 'Waiting' },
]
let shown: ShownAlerts = { alerts: [], sounding: null }
/** For previews: `?alert=ring` or `?alert=sos` from Aina. */
{
  const kind = typeof location !== 'undefined' ? new URLSearchParams(location.search).get('alert') : null
  if (kind) {
    shown = {
      alerts: [{
        id: 7, peerId: aina.peerId, name: aina.displayName, kind: kind === 'sos' ? 'Sos' : 'Ring', loud: true, soundSecs: 60,
        startedEpoch: now(), location: kind === 'sos' ? { latitude: 3.07381, longitude: 101.51833, accuracyM: 12 } : null, active: true,
      }],
      sounding: 7,
    }
  }
}

/** For previews: `?incoming` rings a call from Aina; `?incoming=group` a group call she hosts. */
if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('incoming')) {
  const groupId = new URLSearchParams(location.search).get('incoming') === 'group' ? watch : null
  setTimeout(() => {
    call = { peerId: aina.peerId, mode: 'fullDuplex', since: now(), groupId }
    emit('call', { peerId: aina.peerId, state: 'ringingIncoming', mode: 'fullDuplex', groupId })
  }, 300)
}
