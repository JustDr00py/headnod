import { expect, test } from 'vitest'
import { clock, padFor, passed, stepAt, stepX, velocities } from './steps'

test('every pad maps back to its own step at any size', () => {
  for (const pad of [24, 31, 50]) for (let s = 0; s < 64; s++) {
    expect(stepAt(stepX(s, pad), 64, pad)).toBe(s)
    expect(stepAt(stepX(s, pad) + pad - 1, 64, pad)).toBe(s)
  }
})

test('gaps and space past the end hit nothing', () => {
  expect(stepAt(30 * 4 + 1, 16, 30)).toBeNull()
  expect(stepAt(stepX(16, 30), 16, 30)).toBeNull()
  expect(stepAt(-1, 16, 30)).toBeNull()
})

test('pads fill the space, and long patterns scroll instead of shrinking', () => {
  expect(padFor(600, 16)).toBe(35)
  expect(padFor(600, 32)).toBe(35)
  expect(padFor(1000, 32)).toBe(28)
  expect(padFor(100, 16)).toBe(24)
  expect(padFor(5000, 16)).toBe(50)
})

test('a fast drag covers every step in between', () => {
  expect(passed(4, 7)).toEqual([5, 6, 7])
  expect(passed(3, 1)).toEqual([2, 1])
  expect(passed(2, 2)).toEqual([])
})

test('the clock counts from one', () => {
  expect([clock(0), clock(240 * 5), clock(3840)]).toEqual(['1.1.1', '1.2.2', '2.1.1'])
})

test('velocities ignore notes past the pattern end and keep the loudest', () => {
  const note = (start: number, velocity: number) => ({ start, velocity, length: 240, pitch: 60 })
  expect(velocities([note(0, 0.3), note(10, 0.9), note(480, 0.5), note(9999, 1)], 3)).toEqual([0.9, null, 0.5])
})
