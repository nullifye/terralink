// Ring and SOS on screen. The Rust shell plays the sound and answers the other side
// (src-tauri/src/alert.rs); this holds what the screens need.

import { attention, call, on, windowFocused } from './api'
import { app } from './app.svelte'
import type { ActiveSos, AlertAction, AlertState, LoudAlert, ShownAlerts } from './types'

class Alerts {
  /** From others and not yet answered here, the most urgent first. */
  list = $state<LoudAlert[]>([])
  /** The id of the one this PC sounds for now. */
  sounding = $state<number | null>(null)
  /** This PC's own SOS. */
  sos = $state<ActiveSos | null>(null)
  locating = $state<'idle' | 'searching' | 'notFound'>('idle')
  locationAllowed = $state(true)
  /** Devices this PC rang, by peer id. */
  rings = $state<Record<string, { state: AlertState; label: string }>>({})
  /** Trusted people can make this PC sound. */
  loud = $state(true)

  async init() {
    await on('alerts', (s: ShownAlerts) => this.shown(s))
    await on('sos', (s: ActiveSos | null) => (this.sos = s))
    await on('ring-state', (r: { peerId: string; state: AlertState; label: string }) => {
      this.rings[r.peerId] = { state: r.state, label: r.label }
    })
    this.shown(await call<ShownAlerts>('shown_alerts'))
  }

  /** The core runs: what it kept from last time. */
  async started() {
    this.loud = await call<boolean>('loud_alerts')
    this.sos = await call<ActiveSos | null>('active_sos')
  }

  private async shown(s: ShownAlerts) {
    const isNew = s.alerts.some((a) => !this.list.some((b) => b.id === a.id && b.peerId === a.peerId))
    this.list = s.alerts
    this.sounding = s.sounding
    if (isNew && !(await windowFocused())) attention(true)
  }

  answer(a: LoudAlert, action: AlertAction) {
    return call('answer_alert', { peerId: a.peerId, id: a.id, action })
  }

  async onMyWay(a: LoudAlert) {
    await this.answer(a, 'onMyWay')
    app.open(a.peerId)
  }

  async callThem(a: LoudAlert) {
    await this.answer(a, 'hush')
    app.open(a.peerId)
    await app.placeCall(a.peerId, 'fullDuplex')
  }

  async setLoud(enabled: boolean) {
    if (app.running) this.loud = await call<boolean>('set_loud_alerts', { enabled })
  }

  // ---- Ring someone ----

  /** null when it is on its way, else why not. */
  async ring(peerId: string): Promise<string | null> {
    try {
      await call('ring_peer', { peerId })
      return null
    } catch (e) {
      return String(e)
    }
  }

  stopRing(peerId: string) {
    return call('stop_ring', { peerId })
  }

  // ---- Our SOS ----

  async checkLocation() {
    this.locationAllowed = await call<boolean>('location_allowed')
    if (this.locationAllowed && this.sos && !this.sos.location && this.locating === 'idle') this.findLocation()
  }

  /** Goes out at once; a location that takes longer follows by itself. null, or why it failed. */
  async send(): Promise<string | null> {
    try {
      const located = await call<boolean>('send_sos')
      this.sos = await call<ActiveSos | null>('active_sos')
      if (!located) this.findLocation()
      return null
    } catch (e) {
      return `Could not send the SOS: ${e}`
    }
  }

  /** Looks for this PC's location and sends it, while an SOS is active. */
  async findLocation() {
    if (this.locating === 'searching') return
    this.locating = 'searching'
    try {
      await call('send_sos_location')
      this.locating = 'idle'
      this.sos = await call<ActiveSos | null>('active_sos')
    } catch (e) {
      this.locating = 'notFound'
      if (e === 'denied') this.locationAllowed = false
    }
  }

  async safe() {
    await call('end_sos')
    this.locating = 'idle'
    this.sos = await call<ActiveSos | null>('active_sos')
  }
}

export const alerts = new Alerts()
