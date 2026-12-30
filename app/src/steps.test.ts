import { expect, test } from 'vitest'
import { PAD, passed, playheadX, stepAt, stepX, velocities } from './steps'

test('every pad maps back to its own step', () => {
  for (let s = 0; s < 64; s++) {
    expect(stepAt(stepX(s), 64)).toBe(s)
    expect(stepAt(stepX(s) + PAD - 1, 64)).toBe(s)
  }
})

test('gaps and space past the end hit nothing', () => {
  expect(stepAt(PAD * 4 + 1, 16)).toBeNull()
  expect(stepAt(stepX(16), 16)).toBeNull()
  expect(stepAt(-1, 16)).toBeNull()
})

test('a fast drag covers every step in between', () => {
  expect(passed(4, 7)).toEqual([5, 6, 7])
  expect(passed(3, 1)).toEqual([2, 1])
  expect(passed(2, 2)).toEqual([])
})

test('the playhead lines up with pads', () => {
  expect(playheadX(240 * 5)).toBe(stepX(5))
  expect(playheadX(240 * 5.5)).toBe(stepX(5) + PAD / 2)
})

test('velocities ignore notes past the pattern end and keep the loudest', () => {
  const note = (start: number, velocity: number) => ({ start, velocity, length: 240, pitch: 60 })
  expect(velocities([note(0, 0.3), note(10, 0.9), note(480, 0.5), note(9999, 1)], 3)).toEqual([0.9, null, 0.5])
})
