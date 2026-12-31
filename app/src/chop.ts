/** Working out where to cut a loop. Times are in seconds. */

/** Closer cuts than this are not useful, and hard to grab. */
export const APART = 0.03
export const MOST = 32

export type Hit = [time: number, clear: number]

/** The start and the clearest hits, `count` pieces in all if there are enough. */
export function atHits(hits: Hit[], count: number, seconds: number): number[] {
  const cuts = [0]
  for (const [time] of [...hits].sort((a, b) => b[1] - a[1])) {
    if (cuts.length >= count) break
    if (time < seconds - APART && cuts.every((c) => Math.abs(c - time) >= APART)) cuts.push(time)
  }
  return cuts.sort((a, b) => a - b)
}

export const evenly = (count: number, seconds: number) => Array.from({ length: count }, (_, i) => (i * seconds) / count)

/** How many pieces suit a loop: its clear hits, up to one for each pad. */
export function usual(hits: Hit[]): number {
  const most = Math.max(0, ...hits.map((h) => h[1]))
  return Math.min(16, Math.max(2, hits.filter(([time, clear]) => time >= APART && clear > most * 0.2).length + 1))
}

/** Whether a loop lasts about 1, 2 or 4 bars at this tempo, or 0 if none fits. */
export function barsOf(seconds: number, tempo: number): number {
  const bars = (seconds * tempo) / 240
  const off = (n: number) => Math.abs(Math.log2(bars / n))
  const best = [1, 2, 4].reduce((a, b) => (off(b) < off(a) ? b : a))
  return off(best) < 0.4 ? best : 0
}

/** Moves one cut, keeping it between its neighbours. */
export function moved(cuts: number[], i: number, to: number, seconds: number): number[] {
  const low = i ? cuts[i - 1]! + APART : 0
  const high = (cuts[i + 1] ?? seconds) - APART
  return cuts.map((c, k) => (k === i ? Math.max(low, Math.min(high, to)) : c))
}

/** Adds a cut, unless one is there already. */
export function withCut(cuts: number[], at: number, seconds: number): number[] {
  const free = cuts.length < MOST && at <= seconds - APART && cuts.every((c) => Math.abs(c - at) >= APART)
  return free ? [...cuts, at].sort((a, b) => a - b) : cuts
}
