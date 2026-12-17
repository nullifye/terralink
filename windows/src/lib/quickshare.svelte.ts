// Quick Share: files to and from any nearby device that has it. Separate from app.svelte.ts on
// purpose: it knows no peers, contacts or chats. A port of the Mac app's QuickShareModel.

import { attention, call, on, windowFocused } from './api'
import { app } from './app.svelte'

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
}

/** connecting: looking for the way to the other device; asking: the receiving person is being asked. */
export type Step = 'connecting' | 'asking' | 'moving' | 'done' | 'failed'

export interface Transfer {
  id: number
  sending: boolean
  device: string
  kind: DeviceKind
  files: ShareFile[]
  total: number
  code: string | null
  step: Step
  /** Why it failed. */
  why: string
  doneBytes: number
  bytesPerSec: number
  /** Received files, where they were saved. */
  saved: string[]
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
}

type ShareEvent = { id: number } & (
  | { type: 'request'; device: string; kind: DeviceKind; code: string; files: ShareFile[]; total: number }
  | { type: 'code'; code: string }
  | { type: 'accepted' }
  | { type: 'progress'; done: number; bytesPerSec: number }
  | { type: 'saved'; place: string }
  | { type: 'finished' }
  | { type: 'failed'; why: string }
)

const VISIBLE_MS = 10 * 60_000
const MAX_BYTES = 4 * 1024 ** 3

/** "a file" or "3 files". */
export const fileCount = (n: number) => (n === 1 ? 'a file' : `${n} files`)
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
  /** The window to choose files is open. */
  choosing = $state(false)

  private defaultName = ''
  private clock: ReturnType<typeof setInterval> | null = null
  /** Time is up, but files are still arriving. */
  private stopAfterTransfer = false
  private awake = false
  /** A sending is being set up: its events can arrive before its id does. */
  private starting = $state(false)
  private early: ShareEvent[] = []

  get open(): boolean {
    return app.view.kind === 'quickshare'
  }

  get busy(): boolean {
    return this.starting || isActive(this.transfer)
  }

  /** Someone is waiting for Accept or Decline. */
  get request(): Transfer | null {
    const t = this.transfer
    return t && !t.sending && t.step === 'asking' ? t : null
  }

  get minutesLeft(): number {
    return this.receivingUntil === null ? 0 : Math.max(1, Math.ceil((this.receivingUntil - this.now) / 60_000))
  }

  async init() {
    await on('quick-share', (e: ShareEvent) => this.handle(e))
    await on('quick-share-devices', (list: ShareDevice[]) => this.devicesChanged(list))
    await on('open-quick-share', () => this.show())
    this.defaultName = await call<string>('quick_share_default_name')
    this.name ||= this.defaultName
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
    // Shown at once; taken back if it fails.
    this.now = Date.now()
    this.receivingUntil = this.now + VISIBLE_MS
    this.stopAfterTransfer = false
    this.clock ??= setInterval(() => this.tick(), 5_000)
    try {
      await call('quick_share_receive', { name: this.name })
    } catch (e) {
      this.problem = String(e)
      this.stopClock()
    }
    this.stayAwake()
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

  answer(accept: boolean) {
    const t = this.request
    if (!t) return
    call('quick_share_answer', { id: t.id, accept })
    call('quick_share_clear_notification')
  }

  // ---- Sending ----

  async chooseFiles() {
    if (this.choosing) return
    this.choosing = true
    try {
      const files = [...this.picked]
      for (const f of await call<PickedFile[]>('quick_share_pick')) {
        if (files.some((x) => x.path === f.path)) continue
        if (f.size > MAX_BYTES) this.problem = `${f.name} is too large. Files can be up to 4 GB each.`
        else files.push(f)
      }
      await this.setPicked(files)
    } finally {
      this.choosing = false
    }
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
    const files = this.picked.map((f) => ({ name: f.name, size: f.size }))
    this.starting = true
    try {
      const id = await call<number>('quick_share_send', { name: this.name, device: device.id, paths: this.picked.map((f) => f.path) })
      this.transfer = {
        id, sending: true, device: device.name, kind: device.kind, files, total: files.reduce((n, f) => n + f.size, 0),
        code: null, step: 'connecting', why: '', doneBytes: 0, bytesPerSec: 0, saved: [],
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
    if (this.transfer && isActive(this.transfer)) call('quick_share_cancel', { id: this.transfer.id })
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
      this.transfer = {
        id: e.id, sending: false, device: e.device, kind: e.kind, files: e.files, total: e.total,
        code: e.code, step: 'asking', why: '', doneBytes: 0, bytesPerSec: 0, saved: [],
      }
      this.notify(`${e.device} wants to send you ${fileCount(e.files.length)}.`)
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
        t.saved.push(e.place)
        break
      case 'finished':
        t.step = 'done'
        this.ended(t)
        break
      case 'failed':
        t.step = 'failed'
        t.why = e.why
        this.ended(t)
        break
    }
  }

  private ended(t: Transfer) {
    const record: ShareRecord = {
      id: crypto.randomUUID(), date: Date.now(), sent: t.sending, device: t.device, files: t.files.map((f) => f.name),
      bytes: t.total, problem: t.step === 'failed' ? t.why : null, saved: [...t.saved],
    }
    this.history = [record, ...this.history].slice(0, 50)
    this.saveHistory()
    call('quick_share_clear_notification')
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

  private async notify(body: string) {
    if (await windowFocused()) return
    // Answered, or gone, in the meantime.
    if (!this.request) return
    call('quick_share_notify', { body })
    attention(false)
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
