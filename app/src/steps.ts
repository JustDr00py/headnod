import { type Note, STEP } from './store'

export const ROW = 42
/** Extra space after every fourth step, so beats read at a glance. */
export const GAP = 10

/** Pad width that fits the pattern in the space, or 16 steps of it when the rest must scroll. */
export function padFor(width: number, steps: number): number {
  const fit = (n: number) => Math.floor((width - Math.ceil(n / 4) * GAP) / n)
  return Math.max(24, Math.min(50, fit(steps) >= 24 ? fit(steps) : fit(Math.min(16, steps))))
}

export const stepX = (step: number, pad: number) => step * pad + Math.floor(step / 4) * GAP

/** The step under a horizontal position, or null in a gap or past the end. */
export function stepAt(x: number, steps: number, pad: number): number | null {
  const beat = pad * 4 + GAP
  const inside = x % beat
  if (x < 0 || inside >= pad * 4) return null
  const step = Math.floor(x / beat) * 4 + Math.floor(inside / pad)
  return step < steps ? step : null
}

/** Every step passed when a drag goes from one step to another, not counting the first. */
export function passed(from: number, to: number): number[] {
  const way = Math.sign(to - from)
  return Array.from({ length: Math.abs(to - from) }, (_, i) => from + way * (i + 1))
}

/** The loudest velocity on each step. */
export function velocities(notes: Note[] | undefined, steps: number): (number | null)[] {
  const out = Array<number | null>(steps).fill(null)
  for (const n of notes ?? []) {
    const step = Math.floor(n.start / STEP)
    if (step < steps) out[step] = Math.max(out[step] ?? 0, n.velocity)
  }
  return out
}

/** Most ticks that a hit is moved by, as in Rust. */
export const MAX_NUDGE = STEP / 2
const ROLLS = [1, 2, 3, 4, 6, 8]

/** How the hits of a step are played. */
export function feel(notes: Note[] | undefined, step: number): { nudge: number; roll: number } {
  const n = notes?.find((n) => Math.floor(n.start / STEP) === step)
  return { nudge: n?.nudge ?? 0, roll: n?.roll ?? 1 }
}

/** The next number of hits for a step, or the one before. Starts over at the ends. */
export function nextRoll(roll: number, way: 1 | -1): number {
  const at = ROLLS.findIndex((r) => r >= roll)
  return ROLLS[(at + way + ROLLS.length) % ROLLS.length]!
}

export const nudgeText = (ticks: number, tempo: number) => `${ticks < 0 ? '−' : '+'}${Math.round((Math.abs(ticks) * 60000) / tempo / 960)}`

/** Bars, beats and steps, counted from one the way musicians do. */
export function clock(ticks: number): string {
  const step = Math.floor(ticks / STEP)
  return `${Math.floor(step / 16) + 1}.${(Math.floor(step / 4) % 4) + 1}.${(step % 4) + 1}`
}
