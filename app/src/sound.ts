/** Working out how a sound is edited. Times are in seconds of the original. */
import { BAR } from './song'
import type { Clip, Edit, SampleRef } from './store'

export const PLAIN: Edit = { from: 0, to: null, reverse: false, length: 1, tune: 0, smooth: false, fade_in: 0, fade_out: 0 }
/** Matches the Rust limits. */
export const LENGTHS = [0.25, 4] as const
/** The least that may be left. */
export const LEAST = 0.01

/** Where an edited sound goes back to. Bars make a clip follow the song. */
export type Place = { layer: { channel: number; layer: number } } | { clip: { clip: number; fit: number | null } }
/** An original, and how it is to be changed. */
export interface Editing { hash: string; name: string; place: Place; edit: Edit; bars: number }

/** Opens a sound as it was edited last. */
const again = (s: SampleRef) => (s.made ? { hash: s.made.from, edit: s.made.edit } : { hash: s.hash, edit: PLAIN })

export const layerEdit = (channel: number, layer: number, sample: SampleRef): Editing =>
  ({ ...again(sample), name: sample.name, place: { layer: { channel, layer } }, bars: 0 })

/** Starts with what the clip plays. */
export function clipEdit(clip: Clip, sample: SampleRef, tempo: number): Editing {
  const { fit, offset, seconds } = clip.audio!
  const to = offset + (clip.length * 60) / (tempo * 960)
  const whole = offset < 0.001 && (fit !== null || to > seconds - 0.001)
  const part = { ...PLAIN, from: offset, to: fit !== null || to > seconds - 0.001 ? null : to }
  // A piece that was split off later is not what was edited then.
  const start = whole ? again(sample) : { hash: sample.hash, edit: fit !== null ? PLAIN : part }
  return { ...start, name: sample.name, place: { clip: { clip: clip.id, fit: null } }, bars: fit === null ? 0 : fit / BAR }
}

/** How much longer a part has to get to last some bars, or null if that is too much or too little. */
export function lengthFor(bars: number, edit: Edit, whole: number, tempo: number): number | null {
  const length = (bars * 240) / tempo / ((edit.to ?? whole) - edit.from)
  return length >= LENGTHS[0] && length <= LENGTHS[1] ? length : null
}

/** Moves an end of the part that is kept. */
export function trimmed(edit: Edit, end: 'from' | 'to', time: number, whole: number): Edit {
  if (end === 'from') return { ...edit, from: Math.max(0, Math.min((edit.to ?? whole) - LEAST, time)) }
  const to = Math.min(whole, Math.max(edit.from + LEAST, time))
  return { ...edit, to: to >= whole ? null : to }
}

/** Seconds that the result lasts. */
export const lasts = (edit: Edit, whole: number) => ((edit.to ?? whole) - edit.from) * edit.length
