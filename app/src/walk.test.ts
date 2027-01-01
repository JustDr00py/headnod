import { expect, test } from 'vitest'
import type { Note, Project } from './store'
import { advance, type Facts, isEmpty, STEPS } from './walk'

const names = ['Kick', 'Snare', 'Closed hat', 'Bass']
const note = (step: number, velocity = 0.8) => ({ start: step * 240, length: 240, pitch: 60, velocity }) as Note
function facts(notes: Record<string, Note[]>, more: Partial<Project> = {}, rest: Partial<Facts> = {}, saved = false): Facts {
  const project = {
    swing: 0, channels: names.map((name, id) => ({ id, name })), song: { lanes: [], clips: [] },
    patterns: [{ id: 1, name: 'A', steps: 16, notes: Object.fromEntries(Object.entries(notes).map(([n, x]) => [names.indexOf(n), x])) }], ...more,
  } as unknown as Project
  return { view: { project, pattern: 1, path: saved ? '/a' : null, dirty: !saved }, playing: false, exported: false, ...rest }
}
const at = (done: number) => STEPS[done]?.title

test('doing what each step shows is what finishes it', () => {
  const notes: Record<string, Note[]> = {}
  let done = advance(0, facts(notes))
  expect(done).toBe(0)
  while (STEPS[done]?.squares && !at(done)!.includes('softer')) {
    const { row, steps } = STEPS[done]!.squares!
    // Not before the last square, so that no outline goes away too early.
    notes[row] = steps.slice(1).map((s) => note(s))
    expect(advance(done, facts(notes))).toBe(done)
    notes[row] = steps.map((s) => note(s))
    done = advance(done, facts(notes))
    if (at(done) === 'Listen to it') done = advance(done, facts(notes, {}, { playing: true }))
  }
  expect(at(done)).toBe('Make some hits softer')
  notes['Closed hat'] = notes['Closed hat']!.map((n, i) => (i % 2 ? { ...n, velocity: 0.5 } : n))
  done = advance(done, facts(notes))
  expect(at(done)).toBe('Give it swing')
  done = advance(done, facts(notes, { swing: 0.35 }))
  expect(at(done)).toBe('Play a bassline')
  notes.Bass = [note(0), note(7), note(10)]
  done = advance(done, facts(notes))
  expect(at(done)).toBe('Turn it into a song')
  const song = { lanes: [], clips: [{ id: 1, lane: 0, start: 0, length: 4 * 3840, pattern: 1 }] }
  done = advance(done, facts(notes, { song }))
  expect(at(done)).toBe('Save it')
  done = advance(done, facts(notes, { song }, {}, true))
  expect(at(done)).toBe('Share it')
  expect(advance(done, facts(notes, { song }, { exported: true }, true))).toBe(STEPS.length)
})

test('steps stay done, and working ahead counts', () => {
  expect(advance(2, facts({}))).toBe(2)
  const ahead = { Kick: [note(0), note(7), note(10)], Snare: [note(4), note(12)] }
  expect(advance(0, facts(ahead))).toBe(2)
})

test('an empty project has no notes and no clips', () => {
  expect(isEmpty(facts({ Kick: [] }).view.project)).toBe(true)
  expect(isEmpty(facts({ Kick: [note(0)] }).view.project)).toBe(false)
})
