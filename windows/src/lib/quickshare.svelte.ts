// Quick Share: files to and from any nearby device that has it. Separate from app.svelte.ts on
// purpose: it knows no peers, contacts or chats. A port of the Mac app's QuickShareModel.

import { attention, call, on, windowFocused } from './api'
import { app } from './app.svelte'
import { fileNames } from './format'

export type DeviceKind = 'unknown' | 'phone' | 'tablet' | 'laptop'

export interface ShareFile {
  name: string
  size: number
}

export interface PickedFile extends ShareFile {
  path: string
}

export interface ShareDevice {
  id: string
  name: string
  kind: DeviceKind
  /** It scanned our code: send to it without asking further. */
  scanned: boolean
  /** Found only by Bluetooth: large files go over a Wi-Fi network between the two devices. */
  bluetooth: boolean
}

/** connecting: looking for the way to the other device; asking: the receiving person is being asked. */
export type Step = 'connecting' | 'asking' | 'moving' | 'done' | 'failed'

export interface Transfer {
  id: number
  sending: boolean
  device: string
  /** Sending: to find it again for another try. */
  deviceId: string
  /** Sending: what was picked. */
  sources: PickedFile[]
  kind: DeviceKind
  files: ShareFile[]
  total: number
  code: string | null
  step: Step
  /** Why it failed. */
  why: string
  /** It failed, and better Wi-Fi may help. */
  network: boolean
  /** Receiving: what these files need of this PC's Wi-Fi. */
  wifi: WifiNeed
  doneBytes: number
  bytesPerSec: number
  saved: SavedFile[]
}

/** A received file and where it was saved. */
export interface SavedFile {
  name: string
  place: string
}

/** Kept apart from chats, on this PC only. */
export interface ShareRecord {
  id: string
  date: number
  sent: boolean
  device: string
  files: string[]
  bytes: number
  /** null when it went well. */
  problem: string | null
  saved: string[]
  /** Sent files, where they are on this PC. Missing in records from before 0.10. */
  sources?: string[]
}

type ShareEvent = { id: number } & (
  | { type: 'request'; device: string; kind: DeviceKind; code: string; files: ShareFile[]; total: number; wifi: WifiNeed }
  | { type: 'code'; code: string }
  | { type: 'accepted' }
  | { type: 'progress'; done: number; bytesPerSec: number }
  | { type: 'saved'; name: string; place: string }
  | { type: 'finished' }
  | { type: 'failed'; why: string; network: boolean }
)

const VISIBLE_MS = 10 * 60_000
const LONGEST_VISIBLE_MS = 60 * 60_000
/** More would make the saved list large. */
const MOST_REMEMBERED = 100
const MAX_BYTES = 4 * 1024 ** 3

/**
 * What a transfer without a shared Wi-Fi needs of this PC's Wi-Fi: nothing more, to leave the
 * network it is on, to be switched on, or this PC has none.
 */
export type WifiNeed = 'nothing' | 'leave' | 'turnOn' | 'missing'

/** On the screen where files are accepted. */
export const WIFI_NOTICE: Record<WifiNeed, string> = {
  nothing: '',
  leave: 'This PC leaves its Wi-Fi until the files are here, so its internet may stop.',
  turnOn: 'Turn on Wi-Fi on this PC before you accept. It doesn’t need to connect to a network.',
  missing: 'This PC has no Wi-Fi, which these files need when the devices share no network.',
}

/** "a file" or "3 files". */
export const fileCount = (n: number) => (n === 1 ? 'a file' : `${n} files`)

/** Rounded down: 100 only when all of it is there. */
export const percent = (t: Transfer) => Math.min(100, Math.floor((t.doneBytes / Math.max(t.total, 1)) * 100))

/** How many of the files are complete: they come one after another. */
export function filesDone(t: Transfer): number {
  if (!t.sending) return t.saved.length
  let end = 0
  return t.files.filter((f) => t.doneBytes > 0 && t.doneBytes >= (end += f.size)).length
}

/** null while the speed isn't known yet. The same words in every app. */
export function timeLeft(t: Transfer): string | null {
  if (t.bytesPerSec <= 0) return null
  const seconds = Math.floor(Math.max(0, t.total - t.doneBytes) / t.bytesPerSec)
  if (seconds < 5) return 'A few seconds left'
  if (seconds < 55) return `About ${Math.ceil(seconds / 5) * 5} seconds left`
  if (seconds < 90) return 'About a minute left'
  if (seconds < 3600) return `About ${Math.round(seconds / 60)} minutes left`
  return 'More than an hour left'
}

const isActive = (t: Transfer | null) => t?.step === 'connecting' || t?.step === 'asking' || t?.step === 'moving'

function savedHistory(): ShareRecord[] {
  try {
    const list = JSON.parse(localStorage.getItem('quickShareHistory') ?? '[]')
    return Array.isArray(list) ? list : []
  } catch {
    return []
  }
}

class QuickShare {
  name = $state(localStorage.getItem('quickShareName') ?? '')
  /** When this PC stops being visible, or null while it isn't. */
  receivingUntil = $state<number | null>(null)
  now = $state(Date.now())
  picked = $state<PickedFile[]>([])
  devices = $state<ShareDevice[]>([])
  code = $state<boolean[][] | null>(null)
  transfer = $state<Transfer | null>(null)
  history = $state<ShareRecord[]>(savedHistory())
  problem = $state<string | null>(null)
  /** Asking whether this PC may leave its Wi-Fi to send to this device, or saying it needs Wi-Fi. */
  leaving = $state<ShareDevice | null>(null)
  /** What `leaving` is about. */
  wifiNeed = $state<WifiNeed>('nothing')
  /** The window to choose files is open. */
  choosing = $state(false)
  /** Files are held over the window. */
  dropping = $state(false)

  private defaultName = ''
  private clock: ReturnType<typeof setInterval> | null = null
  /** Time is up, but files are still arriving. */
  private stopAfterTransfer = false
  private awake = false
  /** A sending is being set up: its events can arrive before its id does. */
  starting = $state(false)
  /** Cancelled or declined here: nothing to tell the person who did it. */
  private endedHere = false
  private early: ShareEvent[] = []

  get open(): boolean {
    return app.view.kind === 'quickshare'
  }

  get busy(): boolean {
    return this.starting || this.leaving !== null || isActive(this.transfer)
  }

  /** Someone is waiting for Accept or Decline. */
  get request(): Transfer | null {
    const t = this.transfer
    return t && !t.sending && t.step === 'asking' ? t : null
  }

  get secondsLeft(): number {
    return this.receivingUntil === null ? 0 : Math.max(0, Math.ceil((this.receivingUntil - this.now) / 1000))
  }

  async init() {
    await on('quick-share', (e: ShareEvent) => this.handle(e))
    await on('quick-share-devices', (list: ShareDevice[]) => this.devicesChanged(list))
    await on('open-quick-share', () => this.show())
    await on('quick-share-answer', (a: { id: number; accept: boolean }) => this.answer(a.accept, a.id))
    await on('quick-share-files', () => this.takeShared())
    // Files can be dropped while this page is showing.
    await on('tauri://drag-enter', (e: { paths: string[] }) => (this.dropping = this.open && e.paths.length > 0))
    await on('tauri://drag-leave', () => (this.dropping = false))
    await on('tauri://drag-drop', (e: { paths: string[] }) => {
      this.dropping = false
      if (this.open) this.addPaths(e.paths)
    })
    this.defaultName = await call<string>('quick_share_default_name')
    this.name ||= this.defaultName
    await this.takeShared()
  }

  /** From Explorer's "Send to" menu, also when that started the app. */
  private async takeShared() {
    const paths = await call<string[]>('quick_share_shared')
    if (!paths.length) return
    this.show()
    await this.addPaths(paths, true)
  }

  show() {
    app.openQuickShare()
    call('quick_share_clear_notification')
  }

  async rename(newName: string) {
    const clean = newName.trim().slice(0, 60)
    this.name = clean || this.defaultName
    if (clean) localStorage.setItem('quickShareName', clean)
    else localStorage.removeItem('quickShareName')
    if (this.receivingUntil !== null && !this.busy) await this.startReceiving()
  }

  // ---- Receiving ----

  setReceiving(on: boolean) {
    return on ? this.startReceiving() : this.stopReceiving()
  }

  private async startReceiving() {
    // Shown at once; taken back if it fails. Under a new name, the time goes on.
    this.now = Date.now()
    this.receivingUntil ??= this.now + VISIBLE_MS
    this.stopAfterTransfer = false
    this.clock ??= setInterval(() => this.tick(), 1_000)
    try {
      await call('quick_share_receive', { name: this.name })
    } catch (e) {
      this.problem = String(e)
      this.stopClock()
    }
    this.stayAwake()
  }

  /** "Add 10 minutes", up to an hour in all. */
  addTime() {
    if (this.receivingUntil === null) return
    this.now = Date.now()
    this.receivingUntil = Math.min(this.now + LONGEST_VISIBLE_MS, this.receivingUntil + VISIBLE_MS)
  }

  private tick() {
    this.now = Date.now()
    if (this.receivingUntil === null || this.now < this.receivingUntil) return
    if (this.transfer?.sending || !isActive(this.transfer)) {
      this.stopReceiving()
      return
    }
    // Nobody new can find this PC, but the files on their way still arrive.
    this.stopClock()
    this.stopAfterTransfer = true
    call('quick_share_hide')
  }

  private stopClock() {
    if (this.clock) clearInterval(this.clock)
    this.clock = null
    this.receivingUntil = null
  }

  private async stopReceiving() {
    this.stopClock()
    this.stopAfterTransfer = false
    await call('quick_share_stop')
    this.stayAwake()
  }

  /** `id` comes from a notification, which may be about an earlier request. */
  answer(accept: boolean, id?: number) {
    call('quick_share_clear_notification')
    const t = this.request
    if (!t || (id !== undefined && id !== t.id)) return
    if (!accept) this.endedHere = true
    call('quick_share_answer', { id: t.id, accept })
  }

  // ---- Sending ----

  async chooseFiles() {
    if (this.choosing) return
    this.choosing = true
    try {
      await this.add(await call<PickedFile[]>('quick_share_pick'))
    } finally {
      this.choosing = false
    }
  }

  /** Dropped, or from Explorer's "Send to" menu. */
  private async addPaths(paths: string[], replace = false) {
    const files = await call<PickedFile[]>('quick_share_describe', { paths })
    if (files.length < paths.length) this.problem = 'Only files can be sent, not folders.'
    await this.add(files, replace)
  }

  private async add(more: PickedFile[], replace = false) {
    if (this.busy) {
      this.problem = 'Another transfer is running.'
      return
    }
    if (!more.length) return
    this.transfer = null
    const files = replace ? [] : [...this.picked]
    for (const f of more) {
      if (files.some((x) => x.path === f.path)) continue
      if (f.size > MAX_BYTES) this.problem = `${f.name} is too large. Files can be up to 4 GB each.`
      else files.push(f)
    }
    await this.setPicked(files)
  }

  /** "Resend" or "Retry" in Recent: back to choosing a device, with the same files. */
  async resend(r: ShareRecord) {
    const paths = $state.snapshot(r.sources) ?? []
    const files = await call<PickedFile[]>('quick_share_describe', { paths })
    if (files.length < paths.length) {
      this.problem = paths.length === 1 ? "The file isn't there any more." : "Some of the files aren't there any more."
    }
    await this.add(files, true)
  }

  /** Back to the start, without the files. */
  clearPicked() {
    if (!this.busy) this.setPicked([])
  }

  unpick(file: PickedFile) {
    return this.setPicked(this.picked.filter((f) => f.path !== file.path))
  }

  /** With files to send, this looks for devices and shows a code; without, it does neither. */
  private async setPicked(files: PickedFile[]) {
    const looking = this.picked.length > 0
    this.picked = files
    if (!files.length) {
      this.devices = []
      this.code = null
      if (looking) await call('quick_share_look_away')
    } else if (!looking) {
      await this.renewCode()
      try {
        await call('quick_share_look')
      } catch (e) {
        this.problem = String(e)
      }
    }
  }

  private async renewCode() {
    try {
      const code = await call<boolean[][]>('quick_share_code')
      if (this.picked.length) this.code = code
    } catch (e) {
      this.problem = String(e)
    }
  }

  private devicesChanged(list: ShareDevice[]) {
    if (!this.picked.length) return
    this.devices = list
    // Scanning the code is the choice of device.
    const scanned = list.find((d) => d.scanned)
    if (scanned && !this.busy) this.send(scanned)
  }

  async send(device: ShareDevice) {
    if (!this.picked.length || this.busy) return
    this.starting = true
    const total = this.picked.reduce((n, f) => n + f.size, 0)
    const need = device.bluetooth ? await call<WifiNeed>('quick_share_wifi_need', { total }).catch(() => 'nothing' as const) : 'nothing'
    const asks = need !== 'nothing'
    if (asks) [this.leaving, this.wifiNeed] = [device, need]
    this.starting = false
    if (asks) {
      // Someone may have asked to send us something meanwhile.
      for (const e of this.early.splice(0)) this.handle(e)
      return
    }
    await this.sendNow(device)
  }

  /** The answer to whether this PC may leave its Wi-Fi. */
  leaveWifi(yes: boolean) {
    const device = this.leaving
    this.leaving = null
    if (yes && device && !this.busy && this.wifiNeed === 'leave') this.sendNow(device)
    // Or the device that scanned the code would be asked about again.
    else if (device?.scanned) this.renewCode()
  }

  private async sendNow(device: ShareDevice) {
    const files = this.picked.map((f) => ({ name: f.name, size: f.size }))
    this.starting = true
    try {
      const id = await call<number>('quick_share_send', { name: this.name, device: device.id, paths: this.picked.map((f) => f.path) })
      this.transfer = {
        id, sending: true, device: device.name, deviceId: device.id, sources: [...this.picked], kind: device.kind,
        files, total: files.reduce((n, f) => n + f.size, 0),
        code: null, step: 'connecting', why: '', network: false, wifi: 'nothing', doneBytes: 0, bytesPerSec: 0, saved: [],
      }
    } catch (e) {
      this.problem = String(e)
    }
    // A code is for one sending, also so that a failed one isn't tried again by itself.
    await this.renewCode()
    this.starting = false
    for (const e of this.early.splice(0)) this.handle(e)
    this.stayAwake()
  }

  cancel() {
    if (!this.transfer || !isActive(this.transfer)) return
    this.endedHere = true
    call('quick_share_cancel', { id: this.transfer.id })
  }

  /** After a failure: to the same device if it's still there, otherwise back to choosing one. */
  retry() {
    const t = this.transfer
    if (!t?.sending || this.busy) return
    this.transfer = null
    const device = this.devices.find((d) => d.id === t.deviceId)
    if (device) this.send(device)
  }

  /** After a success: the same files, for another device. */
  sendToAnother() {
    const t = this.transfer
    if (!t?.sending || this.busy) return
    this.transfer = null
    this.setPicked(t.sources)
  }

  dismissTransfer() {
    if (!this.busy) this.transfer = null
  }

  // ---- Events ----

  private handle(e: ShareEvent) {
    if (this.starting) {
      this.early.push(e)
      return
    }
    if (e.type === 'request') {
      this.leaving = null
      this.transfer = {
        id: e.id, sending: false, device: e.device, deviceId: '', sources: [], kind: e.kind, files: e.files, total: e.total,
        code: e.code, step: 'asking', why: '', network: false, wifi: e.wifi, doneBytes: 0, bytesPerSec: 0, saved: [],
      }
      this.endedHere = false
      this.notify(
        `${e.device} wants to send you ${fileCount(e.files.length)}`,
        `Code ${e.code}. Accept only if the other device shows the same code. ${WIFI_NOTICE[e.wifi]}`.trim(),
        e.id,
      )
      this.stayAwake()
      return
    }
    const t = this.transfer
    if (!t || t.id !== e.id) return
    switch (e.type) {
      case 'code':
        t.code = e.code
        t.step = 'asking'
        break
      case 'accepted':
        t.step = 'moving'
        break
      case 'progress':
        t.doneBytes = e.done
        t.bytesPerSec = e.bytesPerSec
        break
      case 'saved':
        t.saved.push({ name: e.name, place: e.place })
        break
      case 'finished':
        t.step = 'done'
        this.ended(t)
        break
      case 'failed':
        t.step = 'failed'
        t.why = e.why
        t.network = e.network
        this.ended(t)
        break
    }
  }

  private ended(t: Transfer) {
    const problem = t.step === 'failed' ? t.why : null
    const record: ShareRecord = {
      id: crypto.randomUUID(), date: Date.now(), sent: t.sending, device: t.device, files: t.files.map((f) => f.name),
      bytes: t.total, problem, saved: t.saved.map((f) => f.place),
      sources: t.sources.length > MOST_REMEMBERED ? [] : t.sources.map((f) => f.path),
    }
    this.history = [record, ...this.history].slice(0, 50)
    this.saveHistory()
    call('quick_share_clear_notification')
    if (this.endedHere && problem) this.transfer = null
    else if (problem) this.notify('Quick Share stopped', problem)
    else this.notify(t.sending ? `Sent to ${t.device}` : 'Saved to Downloads', fileNames(record.files))
    this.endedHere = false
    if (t.sending && t.step === 'done') this.setPicked([])
    if (this.stopAfterTransfer) this.stopReceiving()
    this.stayAwake()
  }

  clearHistory() {
    this.history = []
    this.saveHistory()
  }

  private saveHistory() {
    localStorage.setItem('quickShareHistory', JSON.stringify(this.history))
  }

  // ---- System ----

  /** While the app isn't in front. `request` adds Accept and Decline. */
  private async notify(title: string, body: string, request: number | null = null) {
    if (await windowFocused()) return
    // Answered, or gone, in the meantime.
    if (request !== null && this.request?.id !== request) return
    call('quick_share_notify', { title, body, request })
    if (request !== null) attention(false)
  }

  /** Keeps the PC from sleeping while it's visible or busy. */
  private stayAwake() {
    const needed = this.receivingUntil !== null || this.busy
    if (needed === this.awake) return
    this.awake = needed
    call('quick_share_awake', { on: needed })
  }

  async showFiles(places: string[]) {
    if (!(await call<boolean>('quick_share_show', { places }))) this.problem = "The files aren't in that folder any more."
  }

  async openFile(place: string) {
    if (!(await call<boolean>('quick_share_open', { place }))) await this.showFiles([place])
  }
}

export const quickShare = new QuickShare()
