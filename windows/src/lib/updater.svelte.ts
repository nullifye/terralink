// Software updates from GitHub Releases (as the Mac's Updater): a quiet check at most every 24 h
// when TerraLink opens, or by hand from Settings. The download lands next to the exe, and
// "Restart to update" swaps it in. Off-grid the check fails silently; messaging never needs it.

import { call, on } from './api'
import type { Downloaded, Release } from './types'

export type UpdateState =
  | { kind: 'idle' }
  | { kind: 'checking' }
  | { kind: 'upToDate'; latest: string }
  | { kind: 'available'; release: Release }
  | { kind: 'downloading'; release: Release; progress: number }
  | { kind: 'downloaded'; release: Release; file: Downloaded }
  | { kind: 'failed'; message: string; release: Release | null }

const CHECK_INTERVAL = 24 * 60 * 60 * 1000

export function releaseOf(s: UpdateState): Release | null {
  return 'release' in s ? s.release : null
}

export function statusText(s: UpdateState): string {
  switch (s.kind) {
    case 'idle': return 'Not checked yet'
    case 'checking': return 'Checking…'
    case 'upToDate': return "You're up to date"
    case 'available': return `Version ${s.release.version} is available`
    case 'downloading': return `Downloading ${s.release.version}… ${Math.round(s.progress * 100)}%`
    case 'downloaded': return `Version ${s.release.version} is downloaded`
    case 'failed': return s.message
  }
}

class Updater {
  state = $state<UpdateState>({ kind: 'idle' })
  autoCheck = $state(localStorage.getItem('updates.auto') !== 'false')
  /** Version whose sidebar button the user dismissed (Settings still offers it). */
  dismissed = $state(localStorage.getItem('updates.dismissed') ?? '')
  showDialog = $state(false)
  private busy = false

  async init() {
    await on('update-progress', (p: number) => {
      if (this.state.kind === 'downloading' && (p - this.state.progress >= 0.01 || p >= 1)) {
        this.state = { ...this.state, progress: p }
      }
    })
    this.checkIfDue()
  }

  /** The sidebar shows an Update button while there is something to act on. */
  get visible(): boolean {
    const r = releaseOf(this.state)
    if (!r) return false
    return !(this.state.kind === 'available' && this.dismissed === r.version)
  }

  setAutoCheck(on: boolean) {
    this.autoCheck = on
    localStorage.setItem('updates.auto', String(on))
    if (on) this.checkIfDue()
  }

  dismiss(version: string) {
    this.dismissed = version
    localStorage.setItem('updates.dismissed', version)
  }

  checkIfDue() {
    if (!this.autoCheck || this.busy) return
    if (!['idle', 'upToDate', 'failed'].includes(this.state.kind)) return
    const last = Number(localStorage.getItem('updates.lastCheck') ?? 0)
    if (Date.now() - last < CHECK_INTERVAL) {
      const cached = localStorage.getItem('updates.latest')
      if (cached && this.state.kind === 'idle') this.settle(JSON.parse(cached) as Release)
      return
    }
    this.check(false)
  }

  async check(manual = true) {
    if (this.busy) return
    this.busy = true
    if (manual) this.state = { kind: 'checking' }
    try {
      const release = await call<Release | null>('update_check')
      localStorage.setItem('updates.lastCheck', String(Date.now()))
      if (release) localStorage.setItem('updates.latest', JSON.stringify(release))
      else localStorage.removeItem('updates.latest')
      await this.settle(release)
    } catch (e) {
      this.state = manual ? { kind: 'failed', message: String(e), release: null } : { kind: 'idle' }
    } finally {
      this.busy = false
    }
  }

  private async settle(release: Release | null) {
    // The cached release says whether it was newer than the exe that checked, which an update
    // since then may have replaced: ask this exe.
    if (release) release = { ...release, newer: await call<boolean>('update_is_newer', { version: release.version }) }
    if (!release || !release.newer) {
      this.state = { kind: 'upToDate', latest: release?.version ?? '' }
      return
    }
    const file = await call<Downloaded | null>('update_downloaded', { release })
    this.state = file ? { kind: 'downloaded', release, file } : { kind: 'available', release }
  }

  async download() {
    const release = releaseOf(this.state)
    if (!release || this.busy) return
    this.busy = true
    this.state = { kind: 'downloading', release, progress: 0 }
    try {
      const file = await call<Downloaded>('update_download', { release })
      this.state = { kind: 'downloaded', release, file }
    } catch (e) {
      this.state = { kind: 'failed', message: String(e), release }
    } finally {
      this.busy = false
    }
  }

  cancel() {
    call('update_cancel')
  }

  async install() {
    if (this.state.kind !== 'downloaded') return
    const { release, file } = this.state
    try {
      await call('update_install', { path: file.path })
    } catch (e) {
      this.state = { kind: 'failed', message: String(e), release }
    }
  }
}

export const updater = new Updater()
