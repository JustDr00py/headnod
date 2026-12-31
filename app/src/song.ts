import { type Audio, type Clip, type Note, type Pattern, type Point, STEP } from './store'

export const BAR = 3840
export const RULER = 24
/** Height of the strip along the top of a clip that moves it. */
export const HEAD = 16

/** Lanes grow to use the space, within reason. */
export const laneHeight = (space: number, lanes: number) => Math.max(54, Math.min(96, Math.floor((space - RULER) / lanes)))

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

/** Ticks that one pass of the whole sample lasts. */
export const passLength = (a: Audio, tempo: number) => a.fit ?? (a.seconds * tempo * 960) / 60

/** Which part of the sample, from 0 to 1, is heard at a tick of the clip. Null once it has ended. */
export function partAt(a: Audio, tick: number, tempo: number): number | null {
  if (a.takes) {
    const time = a.offset + (tick * 60) / (tempo * 960)
    const take = a.takes.parts.findLast((p) => p.from <= time)?.take ?? 0
    return time < a.takes.seconds ? Math.min(1, (take * a.takes.seconds + time) / a.seconds) : null
  }
  const part = a.offset / a.seconds + tick / passLength(a, tempo)
  return a.fit ? part % 1 : part < 1 ? part : null
}

/** Which take is heard when, in ticks from the start of a clip. */
export function takeSpans(c: Clip, tempo: number): { take: number; from: number; to: number }[] {
  const { takes, offset } = c.audio!
  const tick = (time: number) => Math.max(0, Math.min(c.length, ((time - offset) * tempo * 960) / 60))
  return takes!.parts.map((p, i) => ({ take: p.take, from: tick(p.from), to: tick(takes!.parts[i + 1]?.from ?? takes!.seconds) })).filter((s) => s.to - s.from > 0.5)
}

/** The bars, or parts of bars, that a drag along the ruler covers. */
export const loopBetween = (a: number, b: number, snap: number): [number, number] => {
  const from = Math.floor(Math.min(a, b) / snap) * snap
  return [from, Math.max(from + Math.max(snap, 960), Math.ceil(Math.max(a, b) / snap) * snap)]
}

/** Changes how many ticks the sample lasts. A clip that showed exactly one pass still does. */
export function refit(c: Clip, fit: number | null, tempo: number): Clip {
  const audio = { ...c.audio!, fit }
  const pass = (a: Audio) => Math.max(STEP, Math.ceil(passLength(a, tempo) / STEP) * STEP)
  return { ...c, audio, length: c.audio!.offset === 0 && c.length === pass(c.audio!) ? pass(audio) : c.length }
}

/** How a fitted sample is changed, such as "95% speed, −0.9 st". */
export function speedText(a: Audio, tempo: number): string {
  if (!a.fit) return 'Recorded speed'
  const speed = (a.seconds * tempo * 960) / 60 / a.fit
  const semitones = 12 * Math.log2(speed)
  return `${Math.round(speed * 100)}% speed, ${semitones < -0.05 ? '−' : '+'}${Math.abs(semitones).toFixed(1)} st`
}

export function valueAt(points: Point[], tick: number): number {
  const next = points.findIndex((p) => p.tick > tick)
  if (next <= 0) return points[next === 0 ? 0 : points.length - 1]?.value ?? 0
  const [a, b] = [points[next - 1]!, points[next]!]
  return a.value + ((b.value - a.value) * (tick - a.tick)) / (b.tick - a.tick)
}

/** Puts a point in, replacing any at the same tick. */
export const withPoint = (points: Point[], p: Point) => [...points.filter((o) => o.tick !== p.tick), p].sort((a, b) => a.tick - b.tick)
