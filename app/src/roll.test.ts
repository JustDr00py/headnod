import { expect, test } from 'vitest'
import { keyOf, move, normalize, noteAt, pitchName, quantize, remove, repeat, resize, setVelocity, stamp } from './roll'

const note = (start: number, pitch = 60, length = 240, velocity = 0.8) => ({ start, pitch, length, velocity })
const all = (notes: ReturnType<typeof note>[]) => new Set(notes.map(keyOf))

test('a moved block keeps its shape at the edges', () => {
  const notes = [note(240, 60), note(480, 64)]
  expect(move(notes, all(notes), -9999, 999, 3840).notes).toEqual([note(0, 123), note(240, 127)])
  expect(move(notes, all(notes), 99999, 0, 3840).notes.map((n) => n.start)).toEqual([3599, 3839])
})

test('a moved note replaces the one it lands on and stays selected', () => {
  const notes = [note(0, 60, 240, 0.2), note(240, 60, 240, 0.9)]
  const r = move(notes, new Set([keyOf(notes[1]!)]), -240, 0, 3840)
  expect(r.notes).toEqual([note(0, 60, 240, 0.9)])
  expect([...r.keys]).toEqual([keyOf(note(0))])
})

test('resizing never makes a note vanish or a short note jump longer', () => {
  const notes = [note(0, 60, 480), note(0, 62, 50)]
  expect(resize(notes, all(notes), -9999, 240).notes.map((n) => n.length)).toEqual([240, 50])
})

test('quantize rounds to the grid and stays inside the pattern', () => {
  const notes = [note(110), note(130, 61), note(3830, 62)]
  expect(quantize(notes, all(notes), 240, 3840).notes.map((n) => n.start)).toEqual([0, 240, 3600])
})

test('chords are stamped, clipped at the top, and selected', () => {
  expect(stamp([], 0, 60, 240, 0.8, [0, 3, 7]).notes.map((n) => n.pitch)).toEqual([60, 63, 67])
  expect(stamp([], 0, 125, 240, 0.8, [0, 3]).keys.size).toBe(1)
})

test('repeat copies after the selection and drops what does not fit', () => {
  const notes = [note(0), note(720)]
  expect(repeat(notes, all(notes), 1700).notes.map((n) => n.start)).toEqual([0, 720, 960, 1680])
  expect(repeat(notes, all(notes), 960).notes).toBe(notes)
})

test('velocity is limited, notes are found and removed', () => {
  const notes = [note(0), note(480)]
  expect(setVelocity(notes, all(notes), 7).notes[0]!.velocity).toBe(1)
  expect(noteAt(notes, 239, 60)).toBe(notes[0])
  expect(noteAt(notes, 240, 60)).toBeUndefined()
  expect(remove(notes, new Set([keyOf(notes[0]!)]))).toEqual([notes[1]])
  expect(normalize([notes[1]!, notes[0]!])).toEqual(notes)
  expect(pitchName(60)).toBe('C4')
})
