import { call } from './store'

const waves = new Map<string, number[]>()

/** The outline of a sample, or nothing until it has loaded, when `ready` runs. */
export function waveOf(hash: string, ready: () => void): number[] {
  const known = waves.get(hash)
  if (known) return known
  waves.set(hash, [])
  void call<number[]>('waveform', { hash }).then((w) => {
    if (w) waves.set(hash, w)
    else waves.delete(hash)
    ready()
  })
  return []
}
