// Calls into the Rust shell (Tauri commands) and its events. Outside Tauri (`npm run dev` in a
// browser) a mock backend answers instead, so the screens can be previewed and checked.

import type { Fix } from './types'

type Handler = (payload: any) => void

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

let mock: typeof import('./mock') | null = null
async function mockBackend() {
  mock ??= await import('./mock')
  return mock
}

export async function call<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (inTauri) {
    const { invoke } = await import('@tauri-apps/api/core')
    return invoke<T>(cmd, args)
  }
  return (await mockBackend()).invoke(cmd, args) as T
}

export async function on(event: string, handler: Handler): Promise<() => void> {
  if (inTauri) {
    const { listen } = await import('@tauri-apps/api/event')
    return listen(event, (e) => handler(e.payload))
  }
  return (await mockBackend()).listen(event, handler)
}

/** Brings the window up (a call is ringing, or a notification was clicked). */
export async function attention(critical: boolean) {
  if (!inTauri) return
  const { getCurrentWindow, UserAttentionType } = await import('@tauri-apps/api/window')
  const w = getCurrentWindow()
  await w.requestUserAttention(critical ? UserAttentionType.Critical : UserAttentionType.Informational)
}

export async function windowFocused(): Promise<boolean> {
  if (!inTauri) return document.hasFocus()
  const { getCurrentWindow } = await import('@tauri-apps/api/window')
  const w = getCurrentWindow()
  return (await w.isVisible()) && !(await w.isMinimized()) && (await w.isFocused())
}

export type { Fix }
