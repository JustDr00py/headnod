import { call, update, useStore } from './store'

/** Physical keys, so the layout works on any keyboard language. Values are semitones. */
const LAYOUT: Record<string, number> = {
  KeyZ: 0, KeyS: 1, KeyX: 2, KeyD: 3, KeyC: 4, KeyV: 5, KeyG: 6, KeyB: 7, KeyH: 8, KeyN: 9, KeyJ: 10, KeyM: 11,
  KeyQ: 12, Digit2: 13, KeyW: 14, Digit3: 15, KeyE: 16, KeyR: 17, Digit5: 18, KeyT: 19, Digit6: 20, KeyY: 21, Digit7: 22, KeyU: 23,
}

/** Keys in the shape of the pads. The first pad is at the bottom left. */
export const PAD_KEYS = ['KeyZ', 'KeyX', 'KeyC', 'KeyV', 'KeyA', 'KeyS', 'KeyD', 'KeyF', 'KeyQ', 'KeyW', 'KeyE', 'KeyR', 'Digit1', 'Digit2', 'Digit3', 'Digit4']

/** The MIDI pitch a key plays, or null. Octave 4 puts Z on C3. */
export function pitchOf(code: string, octave: number): number | null {
  const semitone = LAYOUT[code]
  return semitone === undefined ? null : octave * 12 + semitone
}

let octave = 4
/** What ends each held key's note, so changing octave mid-note cannot leave one stuck. */
const held = new Map<string, () => void>()

function releaseAll() {
  if (!held.size) return
  held.clear()
  void update('release_keys')
}

export function setTyping(typing: boolean) {
  releaseAll()
  useStore.setState({ typing })
}

/** Plays notes from the computer keyboard while that mode is on, or else the pads if they are on screen. Returns a function that stops it. */
export function computerKeys(): () => void {
  const down = (e: KeyboardEvent) => {
    const field = e.target instanceof HTMLSelectElement || (e.target instanceof HTMLInputElement && ['number', 'text', 'search'].includes(e.target.type))
    const { typing, pads } = useStore.getState()
    if ((!typing && !pads) || field || document.querySelector('dialog[open]') || e.ctrlKey || e.altKey || e.metaKey) return
    const shift = typing ? { BracketLeft: -1, BracketRight: 1 }[e.code] : undefined
    const pitch = typing ? pitchOf(e.code, octave) : null
    const pad = typing ? -1 : PAD_KEYS.indexOf(e.code)
    if (shift === undefined && pitch === null && pad < 0) return
    // These letters are also editor shortcuts, which must not fire while playing.
    e.preventDefault()
    e.stopPropagation()
    if (shift) octave = Math.max(0, Math.min(8, octave + shift))
    else if (e.repeat || held.has(e.code)) return
    else if (pitch !== null) {
      held.set(e.code, () => void call('key', { pitch, down: false }))
      void call('key', { pitch, down: true })
    } else {
      const channel = pads?.[pad]
      if (channel === undefined) return
      held.set(e.code, () => void call('pad', { channel, velocity: null }))
      void call('pad', { channel, velocity: 0.8 })
    }
  }
  const up = (e: KeyboardEvent) => {
    held.get(e.code)?.()
    held.delete(e.code)
  }
  // Capture runs before the editors' own handlers.
  addEventListener('keydown', down, true)
  addEventListener('keyup', up, true)
  addEventListener('blur', releaseAll)
  return () => {
    removeEventListener('keydown', down, true)
    removeEventListener('keyup', up, true)
    removeEventListener('blur', releaseAll)
  }
}
