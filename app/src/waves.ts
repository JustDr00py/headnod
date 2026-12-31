import { call } from './store'

interface Wave { seconds: number; levels: number[] }
const waves = new Map<string, Wave>()
const EMPTY: Wave = { seconds: 0, levels: [] }

/** Seconds that the outline covers, or 0 until it has loaded. */
export const waveSeconds = (hash: string) => waves.get(hash)?.seconds ?? 0

/** The outline of a sample, or nothing until it has loaded, when `ready` runs. */
export function waveOf(hash: string, ready: () => void): number[] {
  const known = waves.get(hash)
  if (known) return known.levels
  waves.set(hash, EMPTY)
  void call<Wave>('waveform', { hash }).then((w) => {
    if (w) waves.set(hash, w)
    else waves.delete(hash)
    ready()
  })
  return EMPTY.levels
}
