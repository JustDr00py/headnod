import { invoke } from '@tauri-apps/api/core'

export interface Transport { position: number; playing: boolean; song: boolean; peaks: [number, number]; tracks: number[]; dropouts: number; input: [number, number] | null; inputFailed: boolean; delay: number | null; /** Channels played live since the last time. */ struck: number[] }

const listeners = new Set<(t: Transport) => void>()
let running = false

/** One shared poll per display frame. It bypasses React, so playback never re-renders the app. */
async function poll() {
  const t = await invoke<Transport | null>('transport').catch(() => null)
  if (t) for (const f of listeners) f(t)
  if (listeners.size) requestAnimationFrame(poll)
  else running = false
}

export function onTransport(f: (t: Transport) => void): () => void {
  listeners.add(f)
  if (!running) {
    running = true
    void poll()
  }
  return () => void listeners.delete(f)
}
