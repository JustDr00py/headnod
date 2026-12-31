import { expect, test } from 'vitest'
import { clipAt, clipNotes, loopBetween, moveClip, partAt, refit, resizeClip, speedText, takeSpans, uses, valueAt, withPoint } from './song'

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

// Four seconds is one and a half bars at 90 BPM.
const audio = { channel: 2, seconds: 4, offset: 0, fit: null }

test('audio plays once at recorded speed, and repeats when fitted', () => {
  expect(partAt(audio, 2880, 90)).toBeCloseTo(0.5)
  expect(partAt(audio, 5760, 90)).toBeNull()
  expect(partAt({ ...audio, fit: 3840, offset: 2 }, 2880, 90)).toBeCloseTo(0.25)
})

test('fitting audio reports the change and keeps a whole pass showing', () => {
  const whole = { id: 1, lane: 0, start: 0, length: 5760, audio }
  expect(refit(whole, 7680, 90)).toMatchObject({ length: 7680, audio: { fit: 7680 } })
  expect(refit({ ...whole, length: 1920 }, 7680, 90).length).toBe(1920)
  expect(speedText({ ...audio, fit: 7680 }, 90)).toBe('75% speed, −5.0 st')
})

test('automation follows its points', () => {
  const points = withPoint(withPoint([{ tick: 100, value: 1 }], { tick: 0, value: 0 }), { tick: 100, value: 0.5 })
  expect(points).toEqual([{ tick: 0, value: 0 }, { tick: 100, value: 0.5 }])
  expect([-5, 50, 100, 900].map((t) => valueAt(points, t))).toEqual([0, 0.25, 0.5, 0.5])
})

test('a loop recording shows the takes its parts come from', () => {
  // Three takes of one bar at 120 BPM, the last cut short.
  const takes = { seconds: 2, count: 3, parts: [{ from: 0, take: 1 }, { from: 1, take: 2 }] }
  const audio = { channel: 2, seconds: 5, offset: 0, fit: null, takes }
  expect(partAt(audio, 960, 120)).toBeCloseTo(2.5 / 5)
  expect(partAt(audio, 1920, 120)).toBeCloseTo(5 / 5)
  expect(partAt(audio, 3840, 120)).toBeNull()
  const clip = { id: 1, lane: 0, start: 0, length: 3840, audio }
  expect(takeSpans(clip, 120)).toEqual([{ take: 1, from: 0, to: 1920 }, { take: 2, from: 1920, to: 3840 }])
  // The second half of a split clip.
  expect(takeSpans({ ...clip, length: 960, audio: { ...audio, offset: 1.5 } }, 120)).toEqual([{ take: 2, from: 0, to: 960 }])
})

test('dragging along the ruler loops whole bars', () => {
  expect(loopBetween(4000, 9000, 3840)).toEqual([3840, 11520])
  expect(loopBetween(9000, 4000, 3840)).toEqual([3840, 11520])
  expect(loopBetween(250, 260, 240)).toEqual([240, 1200])
})
