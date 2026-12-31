import { type Clip, type Note, type Pattern, STEP } from './store'

export const BAR = 3840
export const LANE = 54
export const RULER = 24

const COLORS = ['#f0c987', '#86c9a5', '#e59a7f', '#8fb8d6', '#c9a3cf', '#c3c77f', '#7fc4c2', '#dba0b0']
export const colorOf = (pattern: number) => COLORS[pattern % COLORS.length]!

/** How many clips share a pattern. */
export const uses = (clips: Clip[], pattern: number) => clips.filter((c) => c.pattern === pattern).length

export const clipAt = (clips: Clip[], tick: number, lane: number) =>
  clips.findLast((c) => c.lane === lane && tick >= c.start && tick < c.start + c.length)

export const moveClip = (c: Clip, ticks: number, lanes: number, laneCount: number): Clip => ({
  ...c, start: Math.max(0, c.start + ticks), lane: Math.max(0, Math.min(laneCount - 1, c.lane + lanes)),
})

export const resizeClip = (c: Clip, ticks: number, min: number): Clip => ({ ...c, length: Math.max(min, STEP, c.length + ticks) })

/** Every note a clip shows, in ticks from its start, with the pattern repeated to fill it. */
export function clipNotes(clip: Clip, pattern: Pattern): Note[] {
  const length = pattern.steps * STEP
  const notes = Object.values(pattern.notes).flat().filter((n) => n.start < length)
  return Array.from({ length: Math.ceil(clip.length / length) }, (_, i) => notes.map((n) => ({ ...n, start: n.start + i * length })))
    .flat().filter((n) => n.start < clip.length)
}
