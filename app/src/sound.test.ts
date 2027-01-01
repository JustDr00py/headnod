import { expect, test } from 'vitest'
import { clipEdit, lasts, layerEdit, lengthFor, PLAIN, trimmed } from './sound'
import type { Clip } from './store'

const sample = { hash: 'new', name: 'Loop', made: { from: 'old', edit: { ...PLAIN, tune: 3 } } }
const clip = (audio: object, length = 3840): Clip => ({ id: 7, lane: 0, start: 0, length, audio: { channel: 1, seconds: 4, offset: 0, fit: null, ...audio } })

test('an edited sound opens with its original and settings', () => {
  expect(layerEdit(1, 0, sample)).toMatchObject({ hash: 'old', edit: { tune: 3 }, bars: 0 })
  expect(layerEdit(1, 0, { ...sample, made: { ...sample.made, ticks: 1920 } }).bars).toBe(0.5)
  expect(layerEdit(1, 0, { hash: 'a', name: 'A' })).toMatchObject({ hash: 'a', edit: PLAIN })
})

test('a clip opens with what it plays', () => {
  // At 60 BPM a bar lasts 4 seconds.
  expect(clipEdit(clip({}), sample, 60)).toMatchObject({ hash: 'old', edit: { tune: 3 } })
  expect(clipEdit(clip({}, 1920), sample, 60)).toMatchObject({ hash: 'new', edit: { from: 0, to: 2, tune: 0 } })
  expect(clipEdit(clip({ offset: 1 }), sample, 60)).toMatchObject({ hash: 'new', edit: { from: 1, to: null } })
  expect(clipEdit(clip({ fit: 7680 }, 15360), sample, 60)).toMatchObject({ hash: 'old', bars: 2 })
})

test('a sound can be made to last some bars', () => {
  expect(lengthFor(1, { ...PLAIN, from: 1, to: 3 }, 9, 120)).toBe(1)
  expect(lengthFor(2, PLAIN, 3, 120)).toBeCloseTo(4 / 3)
  expect(lengthFor(8, PLAIN, 1, 120)).toBe(null)
})

test('the ends stay in order', () => {
  expect(trimmed({ ...PLAIN, to: 1 }, 'from', 5, 4).from).toBeCloseTo(0.99)
  expect(trimmed({ ...PLAIN, from: 1 }, 'to', 0, 4).to).toBeCloseTo(1.01)
  expect(trimmed(PLAIN, 'to', 9, 4).to).toBe(null)
  expect(lasts({ ...PLAIN, from: 1, length: 2 }, 4)).toBe(6)
})
