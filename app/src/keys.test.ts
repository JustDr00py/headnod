import { expect, test } from 'vitest'
import { PAD_KEYS, pitchOf } from './keys'

test('keys follow a piano layout', () => {
  expect(['KeyZ', 'KeyS', 'KeyM', 'KeyQ', 'KeyU'].map((c) => pitchOf(c, 4))).toEqual([48, 49, 59, 60, 71])
  expect(pitchOf('KeyA', 4)).toBeNull()
  expect(pitchOf('KeyU', 8)).toBeLessThanOrEqual(127)
})

test('every pad has a key of its own', () => {
  expect(new Set(PAD_KEYS).size).toBe(16)
})
