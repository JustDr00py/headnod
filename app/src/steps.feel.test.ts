import { expect, test } from 'vitest'
import { feel, nextRoll, nudgeText } from './steps'

test('a step tells how it is played', () => {
  const notes = [{ start: 250, length: 240, pitch: 60, velocity: 1, nudge: -12, roll: 3 }, { start: 480, length: 240, pitch: 60, velocity: 1 }]
  expect([0, 1, 2].map((s) => feel(notes, s))).toEqual([{ nudge: 0, roll: 1 }, { nudge: -12, roll: 3 }, { nudge: 0, roll: 1 }])
})

test('rolls go round', () => {
  expect([1, 2, 3, 4, 6, 8].map((r) => nextRoll(r, 1))).toEqual([2, 3, 4, 6, 8, 1])
  expect([nextRoll(1, -1), nextRoll(3, -1), nextRoll(5, 1)]).toEqual([8, 2, 8])
})

test('nudges are shown in milliseconds', () => {
  expect([nudgeText(96, 60), nudgeText(-96, 120)]).toEqual(['+100', '−50'])
})
