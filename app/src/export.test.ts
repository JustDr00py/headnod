import { beforeEach, expect, test, vi } from 'vitest'
import { type Choice, loudnessText, remember, remembered, type Report, reportText } from './export'

const report: Report = { path: '/a.wav', outside: [], files: 1, seconds: 83, peak: 0.5, loudness: -17.24, matched: null }
const choice: Choice = { format: 'wav', loudness: null, soften: true, title: '', artist: '' }

test('a report says how loud the song is', () => {
  expect(reportText(report, false, choice)).toBe('Exported 1:23 to /a.wav. Loudness −17.2 LUFS. Peak −6.0 dB.')
  expect(reportText({ ...report, files: 4, loudness: null }, true, choice)).toBe('Exported 4 tracks to /a.wav. Peak −6.0 dB.')
  expect(reportText({ ...report, peak: 1.5 }, false, choice)).toContain('cut off')
})

test('and what was done to match it', () => {
  const matched = { ...report, loudness: -14, peak: 0.891, matched: [-17.24, 2.5] as [number, number] }
  expect(reportText(matched, false, { ...choice, loudness: -14 })).toBe('Exported 1:23 to /a.wav. Loudness −14 LUFS, was −17.2 LUFS. Peak −1.0 dB. The highest peaks were softened by 2.5 dB.')
  expect(reportText({ ...matched, loudness: -15.2, matched: [-17.24, 0] }, false, { ...choice, loudness: -14 })).toContain('no room')
  expect(loudnessText(-9)).toBe('−9 LUFS')
})

const kept = new Map<string, string>()
beforeEach(() => {
  kept.clear()
  vi.stubGlobal('localStorage', { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => kept.set(k, v) })
})

test('a song is called like its project until it gets a title, and the artist stays', () => {
  expect(remembered(false, 'Night Bus')).toEqual({ ...choice, title: 'Night Bus' })
  remember(false, 'Night Bus', { ...choice, format: 'mp3', title: 'Last Bus', artist: 'DJ A' })
  expect(remembered(false, 'Night Bus')).toEqual({ ...choice, format: 'mp3', title: 'Last Bus', artist: 'DJ A' })
  expect(remembered(false, 'Rain')).toMatchObject({ title: 'Rain', artist: 'DJ A' })
  // Projects without a name have nothing to do with each other.
  remember(false, 'Untitled', { ...choice, title: 'First', artist: 'DJ A' })
  expect(remembered(false, 'Untitled')).toMatchObject({ title: '', artist: 'DJ A' })
})
