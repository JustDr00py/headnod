import { expect, test } from 'vitest'
import { atHits, barsOf, evenly, type Hit, moved, usual, withCut } from './chop'

const hits: Hit[] = [[0.001, 1], [0.5, 0.9], [0.52, 0.8], [1, 0.1], [1.5, 0.5], [1.99, 0.7]]

test('the clearest hits are cut first', () => {
  expect(atHits(hits, 3, 2)).toEqual([0, 0.5, 1.5])
  expect(atHits(hits, 32, 2)).toEqual([0, 0.5, 1, 1.5])
  expect(atHits([], 8, 2)).toEqual([0])
  expect(usual(hits)).toBe(5)
  expect(usual([])).toBe(2)
})

test('even cuts share the loop', () => expect(evenly(4, 2)).toEqual([0, 0.5, 1, 1.5]))

test('the length in bars is guessed from the tempo', () => {
  expect([2.667, 5.3, 10.9, 0.5, 60].map((s) => barsOf(s, 90))).toEqual([1, 2, 4, 0, 0])
})

test('cuts stay in order and apart', () => {
  expect(moved([0, 1, 1.5], 1, 9, 2)).toEqual([0, 1.47, 1.5])
  expect(moved([0, 1, 1.5], 1, -9, 2)).toEqual([0, 0.03, 1.5])
  expect(withCut([0, 1], 0.4, 2)).toEqual([0, 0.4, 1])
  expect(withCut([0, 1], 1.01, 2)).toEqual([0, 1])
})
