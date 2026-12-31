import type { Project, Synth, Target } from './store'
import { channelColor, INK } from './theme'

export type Setting = Exclude<keyof Synth, 'wave'>
type Control = { label: string; min: number; max: number; log?: boolean; show: (v: number) => string }

const percent = (v: number) => `${Math.round(v * 100)}%`
const seconds = (v: number) => (v < 1 ? `${Math.round(v * 1000)} ms` : `${v.toFixed(1)} s`)
export const decibels = (gain: number) => (gain < 0.001 ? '−∞ dB' : `${(20 * Math.log10(gain)).toFixed(1)} dB`)
export const panText = (v: number) => (Math.abs(v) < 0.01 ? 'Centre' : `${Math.round(Math.abs(v) * 100)}% ${v < 0 ? 'left' : 'right'}`)

/** `log` spreads the knob evenly by ratio, which suits times and frequencies. Ranges match the Rust ones. */
export const SETTINGS: { group: string; items: (Control & { key: Setting })[] }[] = [
  { group: 'Tone', items: [
    { key: 'detune', label: 'Detune', min: 0, max: 50, show: (v) => `${v.toFixed(0)} ct` },
    { key: 'sub', label: 'Sub', min: 0, max: 1, show: percent },
    { key: 'noise', label: 'Noise', min: 0, max: 1, show: percent },
  ] },
  { group: 'Filter', items: [
    { key: 'cutoff', label: 'Cutoff', min: 40, max: 18000, log: true, show: (v) => (v < 1000 ? `${Math.round(v)} Hz` : `${(v / 1000).toFixed(1)} kHz`) },
    { key: 'resonance', label: 'Reso', min: 0, max: 1, show: percent },
    { key: 'sweep', label: 'Sweep', min: 0, max: 6, show: (v) => `${v.toFixed(1)} oct` },
    { key: 'sweep_decay', label: 'Time', min: 0.005, max: 4, log: true, show: seconds },
  ] },
  { group: 'Shape', items: [
    { key: 'attack', label: 'Attack', min: 0.001, max: 4, log: true, show: seconds },
    { key: 'decay', label: 'Decay', min: 0.005, max: 4, log: true, show: seconds },
    { key: 'sustain', label: 'Sustain', min: 0, max: 1, show: percent },
    { key: 'release', label: 'Release', min: 0.005, max: 6, log: true, show: seconds },
  ] },
]
const VOLUME: Control = { label: 'volume', min: 0, max: 1.5, show: decibels }
const PAN: Control = { label: 'pan', min: -1, max: 1, show: panText }

const control = (t: Target): Control =>
  t.type === 'trackPan' ? PAN : t.type === 'synth' ? SETTINGS.flatMap((g) => g.items).find((i) => i.key === t.setting)! : VOLUME

export const sameTarget = (a: Target, b: Target) =>
  a.type === b.type && (['track', 'channel', 'setting'] as const).every((k) => (a as Record<string, unknown>)[k] === (b as Record<string, unknown>)[k])

/** What a control reads at a position from 0 to 1. */
export function targetText(t: Target, position: number): string {
  const { min, max, log, show } = control(t)
  return show(log ? min * (max / min) ** position : min + position * (max - min))
}

export function targetName(p: Project, t: Target): string {
  const owner = t.type === 'master' ? 'Master' : t.type === 'synth' ? p.channels.find((c) => c.id === t.channel)?.name : p.mixer.tracks.find((x) => x.id === t.track)?.name
  return `${owner ?? '?'} ${control(t).label.toLowerCase()}`
}

export function targetColor(p: Project, t: Target): string {
  const c = t.type === 'master' ? undefined : p.channels.find((c) => (t.type === 'synth' ? c.id === t.channel : c.track === t.track))
  return c ? channelColor(c.id) : INK.cream
}

/** Every control that a clip can move. */
export const allTargets = (p: Project): Target[] => [
  { type: 'master' },
  ...p.mixer.tracks.flatMap((t): Target[] => [{ type: 'trackGain', track: t.id }, { type: 'trackPan', track: t.id }]),
  ...p.channels.filter((c) => c.synth).flatMap((c) => SETTINGS.flatMap((g) => g.items.map((i): Target => ({ type: 'synth', channel: c.id, setting: i.key })))),
]
