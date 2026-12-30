import { type Note, STEP } from './store'

export const PAD = 30
export const ROW = 42
/** Extra space after every fourth step, so beats read at a glance. */
export const GAP = 10

export const stepX = (step: number) => step * PAD + Math.floor(step / 4) * GAP

/** The step under a horizontal position, or null in a gap or past the end. */
export function stepAt(x: number, steps: number): number | null {
  const beat = PAD * 4 + GAP
  const inside = x % beat
  if (x < 0 || inside >= PAD * 4) return null
  const step = Math.floor(x / beat) * 4 + Math.floor(inside / PAD)
  return step < steps ? step : null
}

/** Every step passed when a drag goes from one step to another, not counting the first. */
export function passed(from: number, to: number): number[] {
  const way = Math.sign(to - from)
  return Array.from({ length: Math.abs(to - from) }, (_, i) => from + way * (i + 1))
}

/** Where the playhead sits for a position in ticks. */
export function playheadX(ticks: number): number {
  const step = ticks / STEP
  return stepX(Math.floor(step)) + (step % 1) * PAD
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
