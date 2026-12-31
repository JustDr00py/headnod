import { expect, test } from 'vitest'
import { clipAt, clipNotes, moveClip, partAt, refit, resizeClip, speedText, uses, valueAt, withPoint } from './song'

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
