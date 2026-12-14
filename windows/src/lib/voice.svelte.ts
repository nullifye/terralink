// Voice messages: the recorder behind the composer's mic button (the Rust shell records and
// sends) and the player behind each voice bubble (one clip at a time, as a WAV in an <audio>).

import { call, on } from './api'
import { app } from './app.svelte'
import { groupIdOf } from './types'

/** Shorter clips are dropped (the core takes 0.5–60 s). */
const MIN_MS = 500
const HINT_MS = 2500

class Recorder {
  /** The conversation being recorded for, and when the microphone opened. */
  active = $state<{ key: string; since: number } | null>(null)
  starting = $state(false)
  sending = $state(false)
  /** A short note under the composer ("Too short to send"). */
  hint = $state<{ key: string; text: string } | null>(null)
  private hintTimer: ReturnType<typeof setTimeout> | null = null

  constructor() {
    // At 60 s the shell stops the microphone: send what was recorded.
    on('voice-limit', () => this.send())
    // A call connected and took the microphone.
    on('voice-cancelled', () => {
      const key = this.active?.key
      this.active = null
      if (key) this.note(key, 'Recording stopped for the call')
    })
  }

  private note(key: string, text: string) {
    this.hint = { key, text }
    if (this.hintTimer) clearTimeout(this.hintTimer)
    this.hintTimer = setTimeout(() => (this.hint = null), HINT_MS)
  }

  async start(key: string) {
    if (this.active || this.starting) return
    if (app.call) {
      app.lastError = "You can't record a voice message during a call"
      return
    }
    player.stop()
    this.starting = true
    try {
      await call('voice_start')
      this.active = { key, since: Date.now() }
      this.hint = null
    } catch (e) {
      app.lastError = String(e)
    } finally {
      this.starting = false
    }
  }

  cancel() {
    if (!this.active) return
    this.active = null
    call('voice_cancel')
  }

  async send() {
    const rec = this.active
    if (!rec || this.sending) return
    this.active = null
    if (Date.now() - rec.since < MIN_MS) {
      call('voice_cancel')
      this.note(rec.key, 'Too short to send: record at least half a second')
      return
    }
    const groupId = groupIdOf(rec.key)
    this.sending = true
    try {
      const id = await call<string | null>('voice_send', { peerId: groupId ? null : rec.key, groupId })
      if (!id) this.note(rec.key, 'Too short to send: record at least half a second')
    } catch (e) {
      app.lastError = String(e)
    } finally {
      this.sending = false
    }
  }
}

class Player {
  /** The clip playing or paused, and how far in (ms). */
  current = $state<{ id: string; positionMs: number; playing: boolean } | null>(null)
  loading = $state<string | null>(null)
  private audio: HTMLAudioElement | null = null
  private frame = 0
  /** Blob URLs of recently played clips (newest last). */
  private urls = new Map<string, string>()

  private async url(id: string): Promise<string> {
    const cached = this.urls.get(id)
    if (cached) return cached
    const wav = await call<ArrayBuffer>('voice_clip', { messageId: id })
    const url = URL.createObjectURL(new Blob([wav], { type: 'audio/wav' }))
    this.urls.set(id, url)
    if (this.urls.size > 12) {
      const [oldest, old] = this.urls.entries().next().value!
      URL.revokeObjectURL(old)
      this.urls.delete(oldest)
    }
    return url
  }

  private tick = () => {
    if (this.audio && this.current) this.current.positionMs = this.audio.currentTime * 1000
    this.frame = requestAnimationFrame(this.tick)
  }

  async toggle(id: string) {
    if (this.current?.id === id && this.audio) {
      if (this.audio.paused) await this.audio.play()
      else this.audio.pause()
      return
    }
    this.stop()
    this.loading = id
    try {
      const audio = new Audio(await this.url(id))
      if (this.loading !== id) return
      audio.onplay = () => {
        if (this.current?.id === id) this.current.playing = true
        cancelAnimationFrame(this.frame)
        this.frame = requestAnimationFrame(this.tick)
      }
      audio.onpause = () => {
        if (this.current?.id === id) this.current.playing = false
        cancelAnimationFrame(this.frame)
      }
      audio.onended = () => this.audio === audio && this.stop()
      this.audio = audio
      this.current = { id, positionMs: 0, playing: false }
      await audio.play()
    } catch (e) {
      this.stop()
      app.lastError = `Couldn't play the voice message: ${e}`
    } finally {
      if (this.loading === id) this.loading = null
    }
  }

  stop() {
    cancelAnimationFrame(this.frame)
    if (this.audio) {
      this.audio.onpause = null
      this.audio.pause()
      this.audio = null
    }
    this.current = null
    this.loading = null
  }

  /** A deleted message: stop it and drop its audio. */
  forget(id: string) {
    if (this.current?.id === id || this.loading === id) this.stop()
    const url = this.urls.get(id)
    if (url) URL.revokeObjectURL(url)
    this.urls.delete(id)
  }
}

export const recorder = new Recorder()
export const player = new Player()
