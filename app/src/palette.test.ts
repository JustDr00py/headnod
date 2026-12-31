import { expect, test, vi } from 'vitest'
import { type Action, numbered, search } from './palette'

const actions: Action[] = [['Play', 'Transport'], ['Duplicate Intro', 'Pattern'], ['Mute Snare in the beat', 'Sound'], ['Unmute Snare track', 'Mixer'],
  ['Mute Kick track', 'Mixer'], ['Add Reverb to Snare', 'Mixer'], ['Display notes', 'View']].map(([name, group]) => ({ name: name!, group: group!, run: () => {} }))
const names = (query: string, recent: string[] = []) => search(actions, query, recent).map((a) => a.name)

test('every word must match, in any order', () => {
  expect(names('snare reverb')).toEqual(['Add Reverb to Snare'])
  expect(names('snare trombone')).toEqual([])
})

test('the start of a name beats the start of a word, which beats the middle', () => {
  expect(names('play')).toEqual(['Play', 'Display notes'])
  expect(names('mute snare')).toEqual(['Mute Snare in the beat', 'Unmute Snare track'])
})

test('missing letters and group names still find things', () => {
  expect(names('dplct')).toEqual(['Duplicate Intro'])
  expect(names('mixer kick')).toEqual(['Mute Kick track'])
})

test('recent actions come first, but not ahead of a better match', () => {
  expect(names('', ['Display notes', 'Mute Kick track']).slice(0, 3)).toEqual(['Display notes', 'Mute Kick track', 'Play'])
  expect(names('play', ['Display notes'])[0]).toBe('Play')
})

test('numbers set the tempo, swing or bar', () => {
  const go = { tempo: vi.fn(), swing: vi.fn(), bar: vi.fn() }
  const of = (q: string) => numbered(q, go).map((a) => a.name)
  expect(of('tempo 92.5')).toEqual(['Set tempo to 92.5 BPM'])
  expect(of('92')).toEqual(['Set tempo to 92 BPM', 'Go to bar 92 of the song'])
  expect(of('55%')).toEqual(['Set swing to 55%'])
  expect(of('bar 9')).toEqual(['Go to bar 9 of the song'])
  expect([of('tempo 9000'), of('bar 0'), of('pattern 2'), of('')]).toEqual([[], [], [], []])
  numbered('bar 9', go)[0]!.run()
  expect(go.bar).toHaveBeenCalledWith(9)
})
