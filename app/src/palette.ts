import { useEffect, useRef } from 'react'

export interface Action { name: string; group: string; keys?: string; run: () => void }

/** How well one typed word fits a name: 0 is best, and null means not at all. */
function fit(word: string, name: string): number | null {
  const at = name.indexOf(word)
  if (at === 0) return 0
  if (at > 0 && /[^\p{L}\p{N}]/u.test(name[at - 1]!)) return 1
  if (at > 0) return 3
  // Letters in order, so "dplct" still finds "duplicate". They must start a word, or almost anything would match.
  if (word.length < 3) return null
  const loose = name.split(/[^\p{L}\p{N}]+/u).some((part) => {
    if (part[0] !== word[0]) return false
    let i = 0
    for (const letter of part) if (letter === word[i]) i++
    return i === word.length
  })
  return loose ? 6 : null
}

/** Actions that match every typed word, best first. Without a query, recent ones lead. */
export function search(actions: Action[], query: string, recent: string[]): Action[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean)
  const found: { action: Action; score: number }[] = []
  for (const action of actions) {
    const name = action.name.toLowerCase()
    let score = 0
    for (const word of words) {
      // The group helps to narrow a search down, but a name is a better match.
      const best = fit(word, name) ?? (action.group.toLowerCase().startsWith(word) ? 4 : null)
      if (best === null) { score = Infinity; break }
      score += best
    }
    if (score === Infinity) continue
    const used = recent.indexOf(action.name)
    // Recent use only decides between equally good matches.
    found.push({ action, score: score + (used < 0 ? 0.9 : used / 100) })
  }
  return found.sort((a, b) => a.score - b.score).map((f) => f.action)
}

/** Actions with a number in them, such as "tempo 92" or just "92". */
export function numbered(query: string, go: { tempo: (bpm: number) => void; swing: (percent: number) => void; bar: (bar: number) => void }): Action[] {
  const m = /^\s*(tempo|bpm|swing|bar)?\s*(\d+(?:\.\d+)?)\s*(bpm|%)?\s*$/i.exec(query)
  if (!m) return []
  const n = Number(m[2])
  const unit = m[3]?.toLowerCase()
  const what = m[1]?.toLowerCase() ?? (unit === '%' ? 'swing' : unit)
  const found: Action[] = []
  if ((!what || what === 'tempo' || what === 'bpm') && n >= 20 && n <= 400) found.push({ name: `Set tempo to ${n} BPM`, group: 'Transport', run: () => go.tempo(n) })
  if (what === 'swing' && n <= 100) found.push({ name: `Set swing to ${n}%`, group: 'Transport', run: () => go.swing(n) })
  if ((!what || what === 'bar') && Number.isInteger(n) && n >= 1 && n <= 999) found.push({ name: `Go to bar ${n} of the song`, group: 'Song', run: () => go.bar(n) })
  return found
}

/** What the open editor offers, read when the palette opens. */
const local = new Map<string, () => Action[]>()
export const localActions = () => [...local.values()].flatMap((read) => read())

/** Adds an editor's own actions to the palette while it is on screen. */
export function useActions(group: string, actions: Omit<Action, 'group'>[]) {
  const latest = useRef(actions)
  latest.current = actions
  useEffect(() => {
    local.set(group, () => latest.current.map((a) => ({ ...a, group })))
    return () => void local.delete(group)
  }, [group])
}
