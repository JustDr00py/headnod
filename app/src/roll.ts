import type { Note } from './store'

export const NOTE_NAMES = ['C', 'C♯', 'D', 'D♯', 'E', 'F', 'F♯', 'G', 'G♯', 'A', 'A♯', 'B']
export const pitchName = (p: number) => `${NOTE_NAMES[p % 12]}${Math.floor(p / 12) - 1}`

export const SCALES: Record<string, number[]> = {
  Major: [0, 2, 4, 5, 7, 9, 11],
  Minor: [0, 2, 3, 5, 7, 8, 10],
  Dorian: [0, 2, 3, 5, 7, 9, 10],
  'Harmonic minor': [0, 2, 3, 5, 7, 8, 11],
  'Minor pentatonic': [0, 3, 5, 7, 10],
  Blues: [0, 3, 5, 6, 7, 10],
}

/** Semitones above the clicked note. */
export const STAMPS: Record<string, number[]> = {
  'Single note': [0],
  Major: [0, 4, 7],
  Minor: [0, 3, 7],
  'Major 7': [0, 4, 7, 11],
  'Minor 7': [0, 3, 7, 10],
  'Minor 9': [0, 3, 7, 10, 14],
  'Dominant 7': [0, 4, 7, 10],
  Suspended: [0, 5, 7],
}

/** Identifies a note. A channel never has two notes with the same start and pitch. */
export const keyOf = (n: Note) => n.start * 128 + n.pitch
export type Keys = ReadonlySet<number>
export interface Edit { notes: Note[]; keys: Keys }

/** Sorts, and where two notes share a start and pitch keeps the later one in the list. */
export function normalize(notes: Note[]): Note[] {
  return [...new Map(notes.map((n) => [keyOf(n), n])).values()].sort((a, b) => keyOf(a) - keyOf(b))
}

/** Changes the selected notes. They win over any unselected note they land on. */
function change(notes: Note[], keys: Keys, f: (n: Note) => Note): Edit {
  const moved = notes.filter((n) => keys.has(keyOf(n))).map(f)
  return { notes: normalize([...notes.filter((n) => !keys.has(keyOf(n))), ...moved]), keys: new Set(moved.map(keyOf)) }
}

/** Moves the selection as a block, stopping at the edges of the pattern and pitch range. */
export function move(notes: Note[], keys: Keys, ticks: number, semitones: number, length: number): Edit {
  const chosen = notes.filter((n) => keys.has(keyOf(n)))
  if (!chosen.length) return { notes, keys }
  const starts = chosen.map((n) => n.start)
  const pitches = chosen.map((n) => n.pitch)
  const limit = (x: number, low: number, high: number) => Math.max(low, Math.min(high, x))
  const dt = limit(ticks, -Math.min(...starts), Math.max(0, length - 1 - Math.max(...starts)))
  const dp = limit(semitones, -Math.min(...pitches), 127 - Math.max(...pitches))
  return change(notes, keys, (n) => ({ ...n, start: n.start + dt, pitch: n.pitch + dp }))
}

export const resize = (notes: Note[], keys: Keys, ticks: number, min: number): Edit =>
  change(notes, keys, (n) => ({ ...n, length: Math.max(Math.min(min, n.length), n.length + ticks) }))

export const setVelocity = (notes: Note[], keys: Keys, velocity: number): Edit =>
  change(notes, keys, (n) => ({ ...n, velocity: Math.max(0.05, Math.min(1, velocity)) }))

/** Snaps note starts to the nearest grid line inside the pattern. */
export function quantize(notes: Note[], keys: Keys, grid: number, length: number): Edit {
  const last = Math.max(0, Math.ceil(length / grid) - 1) * grid
  return change(notes, keys, (n) => ({ ...n, nudge: 0, start: Math.min(last, Math.round(n.start / grid) * grid) }))
}

export function stamp(notes: Note[], start: number, pitch: number, length: number, velocity: number, shape: number[]): Edit {
  const added = shape.map((s) => ({ start, pitch: pitch + s, length, velocity })).filter((n) => n.pitch <= 127)
  return { notes: normalize([...notes, ...added]), keys: new Set(added.map(keyOf)) }
}

export const remove = (notes: Note[], keys: Keys) => notes.filter((n) => !keys.has(keyOf(n)))

/** Repeats the selection straight after itself, on whole beats. Copies past the end are dropped. */
export function repeat(notes: Note[], keys: Keys, length: number): Edit {
  const chosen = notes.filter((n) => keys.has(keyOf(n)))
  if (!chosen.length) return { notes, keys }
  const from = Math.floor(Math.min(...chosen.map((n) => n.start)) / 960) * 960
  const span = Math.ceil((Math.max(...chosen.map((n) => n.start + n.length)) - from) / 960) * 960
  const copies = chosen.map((n) => ({ ...n, start: n.start + span })).filter((n) => n.start < length)
  return copies.length ? { notes: normalize([...notes, ...copies]), keys: new Set(copies.map(keyOf)) } : { notes, keys }
}

/** The topmost note under a point. */
export const noteAt = (notes: Note[], tick: number, pitch: number) =>
  notes.findLast((n) => n.pitch === pitch && tick >= n.start && tick < n.start + n.length)
