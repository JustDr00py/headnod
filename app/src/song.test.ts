import { expect, test } from 'vitest'
import { clipAt, clipNotes, moveClip, resizeClip, uses } from './song'

const clip = { id: 1, lane: 0, pattern: 1, start: 0, length: 9600 }
const note = (start: number) => ({ start, length: 240, pitch: 60, velocity: 1 })

test('a long clip repeats its pattern and cuts the last repeat', () => {
  const pattern = { id: 1, name: '', steps: 16, notes: { 2: [note(0), note(1920), note(3840)] } }
  expect(clipNotes(clip, pattern).map((n) => n.start)).toEqual([0, 1920, 3840, 5760, 7680])
})

test('clips stay inside the lanes and keep a usable length', () => {
  expect(moveClip(clip, -500, 9, 6)).toMatchObject({ start: 0, lane: 5 })
  expect(resizeClip(clip, -99999, 960).length).toBe(960)
})

test('clips are found and counted', () => {
  expect(clipAt([clip], 9599, 0)).toBe(clip)
  expect(clipAt([clip], 9600, 0)).toBeUndefined()
  expect(uses([clip, { ...clip, id: 2 }], 1)).toBe(2)
})
