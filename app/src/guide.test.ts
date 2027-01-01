import { expect, test } from 'vitest'
import { GUIDE, lookUp, pieces, plain } from './guide'

const lines = GUIDE.flatMap((c) => c.sections.flatMap((s) => s.lines))

test('names in the guide are really on the screen', () => {
  const sources = import.meta.glob<string>(['./*.tsx', './*.ts', '!./*.test.ts', '!./guide.ts', '!./walk.ts', '../../crates/model/src/effect.rs', '../../crates/dsp/src/kit.rs'], { query: '?raw', import: 'default', eager: true })
  expect(Object.keys(sources).some((f) => f.endsWith('effect.rs'))).toBe(true)
  // As shown between tags or in quotes, not as part of some other word.
  const all = Object.values(sources).join('\n')
  const names = new Set(lines.flatMap((l) => pieces(l).filter((p) => p.kind === 'name').map((p) => p.text)))
  const shown = (name: string) => [`'${name}`, `"${name}`, `\`${name}`, `>${name}`].some((s) => all.includes(s))
  expect([...names].filter((n) => !shown(n))).toEqual([])
})

test('lines are split into words, names and keys', () => {
  expect(pieces('Press [[Ctrl S]] in **Beat**.')).toEqual([
    { kind: 'text', text: 'Press ' }, { kind: 'key', text: 'Ctrl S' }, { kind: 'text', text: ' in ' }, { kind: 'name', text: 'Beat' }, { kind: 'text', text: '.' },
  ])
  expect(plain('[[[]] and [[]]]')).toBe('[ and ]')
  // Nothing is left over from the markup.
  expect(lines.filter((l) => /\*\*|\[\[|\]\]/.test(plain(l)))).toEqual([])
})

test('searching finds sections by any of their words', () => {
  expect(lookUp('layer')[0]!.section.title).toBe('Layer')
  expect(lookUp('duck kick')[0]!.section.title).toBe('Let the kick through')
  expect(lookUp('crackles')[0]!.chapter.id).toBe('help')
  expect(lookUp('  ')).toEqual([])
  expect(lookUp('zebra')).toEqual([])
})

test('chapters have their own names', () => {
  expect(new Set(GUIDE.map((c) => c.id)).size).toBe(GUIDE.length)
})
