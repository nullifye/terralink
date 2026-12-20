// Small display helpers. Wording about peers comes from the core (PeerInfo.status); these only
// pick colours and format times the Windows way.
import type { BatteryLevel, GroupReceipts, Message, PeerInfo, RouteKind, VoiceInfo } from './types'

const time = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' })
// DD/MM/YYYY in any language; the time stays as Windows shows it.
const date = new Intl.DateTimeFormat('en-GB', { day: '2-digit', month: '2-digit', year: 'numeric' })

const timeSeconds = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit', second: '2-digit' })

export const formatTime = (epoch: number) => time.format(new Date(epoch * 1000))
export const formatDateTime = (epoch: number) => `${date.format(new Date(epoch * 1000))}, ${formatTime(epoch)}`
/** With seconds, for Message info. */
export const formatDateTimeSeconds = (epoch: number) => `${date.format(new Date(epoch * 1000))}, ${timeSeconds.format(new Date(epoch * 1000))}`

const longDate = new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'long', year: 'numeric' })

/** The label above a day's messages: "Today", "Yesterday" or "29 December 2026", in English like the
 *  rest of the app. `now` is the time in ms. */
export function dayLabel(epoch: number, now: number): string {
  const day = new Date(epoch * 1000)
  const today = new Date(now)
  if (day.toDateString() === today.toDateString()) return 'Today'
  if (day.toDateString() === new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1).toDateString()) return 'Yesterday'
  return longDate.format(day)
}

/** `list` split where the day changes, in its own order. A message held up around midnight can
 *  bring a day back, so keys count how often a day has come. */
export function daysOf(list: Message[]): { key: string; epoch: number; messages: Message[] }[] {
  const days: { key: string; epoch: number; messages: Message[] }[] = []
  const seen = new Map<number, number>()
  let from = 0
  let to = 0
  for (const m of list) {
    if (m.timestampEpoch < from || m.timestampEpoch >= to) {
      const d = new Date(m.timestampEpoch * 1000)
      from = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime() / 1000
      to = new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1).getTime() / 1000
      const times = (seen.get(from) ?? 0) + 1
      seen.set(from, times)
      days.push({ key: `${from}-${times}`, epoch: m.timestampEpoch, messages: [] })
    }
    days[days.length - 1].messages.push(m)
  }
  return days
}

/** Who has an own group message, in words. */
export function receiptsLabel(r: GroupReceipts): string {
  if (r.read >= r.members) return 'Read by everyone'
  if (r.delivered >= r.members) return 'Delivered to everyone'
  return `${r.delivered} of ${r.members} members have it`
}

/** True when another device brought `m` so late that it belongs before `last`. */
export const isLate = (m: Message, last?: Message) => !m.isOutgoing && !!last && m.timestampEpoch + 120 < last.timestampEpoch

/** " at 14:05" for a message sent more than ten minutes ago. */
export const sentLate = (m: Message) => (Date.now() / 1000 - m.timestampEpoch > 600 ? ` at ${formatTime(m.timestampEpoch)}` : '')

/** Wi-Fi green, Bluetooth indigo, LoRa amber, mesh relay orange. */
export function routeColor(route: RouteKind): string {
  switch (route) {
    case 'wifi': return 'var(--route-wifi)'
    case 'bluetooth': return 'var(--route-bluetooth)'
    case 'lora':
    case 'meshLora': return 'var(--route-lora)'
    case 'mesh': return 'var(--route-mesh)'
  }
}

export function batteryColor(level: BatteryLevel): string {
  switch (level) {
    case 'charging': return 'var(--success)'
    case 'critical': return 'var(--critical)'
    case 'low': return 'var(--low)'
    default: return 'var(--text-2)'
  }
}

/** "End-to-end encrypted · Pixel 8 (Android 16) · ~4 m", with the detail from the core. */
export const chatSubtitle = (p: PeerInfo) => ['End-to-end encrypted', p.status.chatDetail].filter(Boolean).join(' · ')

export const coordinates = (lat: number, lon: number) => `${lat.toFixed(5)}, ${lon.toFixed(5)}`

export const pad2 = (n: number) => (n < 10 ? `0${n}` : `${n}`)
export const duration = (secs: number) =>
  secs >= 3600 ? `${Math.floor(secs / 3600)}:${pad2(Math.floor(secs / 60) % 60)}:${pad2(secs % 60)}` : `${pad2(Math.floor(secs / 60))}:${pad2(secs % 60)}`

export const chunked = (s: string, n: number) => (s.match(new RegExp(`.{1,${n}}`, 'g')) ?? []).join(' ')

/** "0:12", "1:00". */
export const minSec = (secs: number) => `${Math.floor(secs / 60)}:${pad2(Math.floor(secs) % 60)}`

/** "Voice message (0:12)", for previews and notifications. */
export const voiceLabel = (v: VoiceInfo) => `Voice message (${minSec(Math.round(v.durationMs / 1000))})`

/** "820 KB", "1.2 GB", counted as Windows Explorer does. */
export function bytes(n: number): string {
  const units = ['bytes', 'KB', 'MB', 'GB', 'TB']
  let i = 0
  while (n >= 1000 && i < units.length - 1) {
    n /= 1024
    i++
  }
  return `${n.toLocaleString(undefined, { maximumFractionDigits: i > 1 && n < 100 ? 1 : 0 })} ${units[i]}`
}

/** "a.jpg" or "a.jpg and 2 more". */
export const fileNames = (names: string[]) =>
  names.length === 0 ? 'No files' : names.length === 1 ? names[0] : `${names[0]} and ${names.length - 1} more`

/** A message's text for previews: a voice message's label, a location, or its text. */
export const previewText = (m: Message) => (m.voice ? voiceLabel(m.voice) : m.body || (m.location ? 'Shared a location' : m.text))
