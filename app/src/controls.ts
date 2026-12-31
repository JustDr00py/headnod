import { type Effect, type Param, type Project, type Synth, type Target, useStore } from './store'
import { channelColor, INK } from './theme'

export type Setting = Exclude<keyof Synth, 'wave'>
type Control = { label: string; min: number; max: number; log?: boolean; show: (v: number) => string }

export const percent = (v: number) => `${Math.round(v * 100)}%`
const hertz = (v: number) => (v < 1000 ? `${Math.round(v)} Hz` : `${(v / 1000).toFixed(1)} kHz`)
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
    { key: 'cutoff', label: 'Cutoff', min: 40, max: 18000, log: true, show: hertz },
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
export function paramText(p: Param, v: number): string {
  switch (p.unit) {
    case 'percent': return percent(v)
    case 's': return seconds(v)
    case 'Hz': return hertz(v)
    case 'ratio': return `${v.toFixed(1)}:1`
    case 'Q': return `Q ${v.toFixed(2)}`
    case 'bits': return `${v.toFixed(1)} bits`
    default: return `${v.toFixed(1)} ${p.unit}`
  }
}

const VOLUME: Control = { label: 'volume', min: 0, max: 1.5, show: decibels }
const PAN: Control = { label: 'pan', min: -1, max: 1, show: panText }

const BEND: Control = { label: 'pitch bend', min: -1, max: 1, show: (v) => `${v < 0 ? '−' : ''}${Math.round(Math.abs(v) * 100)}%` }
const WHEEL: Control = { label: 'mod wheel', min: 0, max: 1, show: percent }
const SEND: Control = { label: 'send', min: 0, max: 1, show: percent }

function effectControl(kind: string, name: string): Control {
  const spec = useStore.getState().effects.find((e) => e.kind === kind)
  const p = spec?.params.find((p) => p.name === name)
  return p ? { ...p, label: `${spec!.label} ${p.label}`, show: (v) => paramText(p, v) } : { label: name, min: 0, max: 1, show: percent }
}
const chains = (p: Project): { track?: Project['mixer']['tracks'][number]; effects: Effect[] }[] =>
  [{ effects: p.mixer.effects }, ...p.mixer.tracks.map((t) => ({ track: t, effects: t.effects }))]
/** The track whose chain holds an effect, or nothing for master. */
const ownerOf = (p: Project, effect: number) => chains(p).find((c) => c.effects.some((e) => e.id === effect))?.track

const control = (t: Target): Control =>
  t.type === 'plugin' ? { label: t.name, min: t.min, max: t.max, show: (v) => v.toFixed(2) } : t.type === 'effect' ? effectControl(t.kind, t.name) : t.type === 'trackPan' ? PAN : t.type === 'bend' ? BEND : t.type === 'wheel' ? WHEEL : t.type === 'trackSend' ? SEND : t.type === 'synth' ? SETTINGS.flatMap((g) => g.items).find((i) => i.key === t.setting)! : VOLUME

export const sameTarget = (a: Target, b: Target) =>
  a.type === b.type && (['track', 'channel', 'setting', 'effect', 'owner', 'name', 'to'] as const).every((k) => (a as Record<string, unknown>)[k] === (b as Record<string, unknown>)[k])

/** What a control reads at a position from 0 to 1. */
export function targetText(t: Target, position: number): string {
  const { min, max, log, show } = control(t)
  return show(log ? min * (max / min) ** position : min + position * (max - min))
}

/** The name of the sound or track that uses a plugin. */
export const pluginOwner = (p: Project, owner: number) => p.channels.find((c) => c.id === owner)?.name ?? ownerOf(p, owner)?.name ?? 'Master'
export const pluginOf = (p: Project, owner: number) => p.channels.find((c) => c.id === owner)?.plugin ?? chains(p).flatMap((c) => c.effects).find((e) => e.id === owner)?.plugin

export function targetName(p: Project, t: Target): string {
  const owner = t.type === 'plugin' ? pluginOwner(p, t.owner) : t.type === 'master' ? 'Master' : t.type === 'effect' ? (ownerOf(p, t.effect)?.name ?? 'Master') : 'channel' in t ? p.channels.find((c) => c.id === t.channel)?.name : p.mixer.tracks.find((x) => x.id === t.track)?.name
  if (t.type === 'trackSend') return `${owner ?? '?'} to ${p.mixer.tracks.find((x) => x.id === t.to)?.name ?? '?'}`
  return `${owner ?? '?'} ${control(t).label.toLowerCase()}`
}

export function targetColor(p: Project, t: Target): string {
  const track = t.type === 'effect' ? ownerOf(p, t.effect)?.id : t.type === 'plugin' ? ownerOf(p, t.owner)?.id : 'track' in t ? t.track : undefined
  const c = p.channels.find((c) => ('channel' in t ? c.id === t.channel : t.type === 'plugin' && c.id === t.owner ? true : track !== undefined && c.track === track))
  return c ? channelColor(c.id) : INK.cream
}

/** Every pair of a track and a shared effect it can feed. */
export const feeds = (p: Project) => p.mixer.tracks.filter((t) => !t.shared).flatMap((t) => p.mixer.tracks.filter((s) => s.shared).map((to) => [t, to] as const))

/** Every control that a clip can move. */
export const allTargets = (p: Project): Target[] => [
  { type: 'master' },
  ...p.mixer.tracks.flatMap((t): Target[] => [{ type: 'trackGain', track: t.id }, { type: 'trackPan', track: t.id }]),
  ...feeds(p).map(([t, to]): Target => ({ type: 'trackSend', track: t.id, to: to.id })),
  ...p.channels.filter((c) => !c.timeline).flatMap((c): Target[] => [{ type: 'bend', channel: c.id }, { type: 'wheel', channel: c.id }]),
  ...p.channels.filter((c) => c.synth).flatMap((c) => SETTINGS.flatMap((g) => g.items.map((i): Target => ({ type: 'synth', channel: c.id, setting: i.key })))),
  ...chains(p).flatMap((c) => c.effects.flatMap((e) => (useStore.getState().effects.find((s) => s.kind === e.kind)?.params ?? [])
    .filter((x) => !x.options.length && (e.kind !== 'eq' || e.values[`on${x.name.slice(-1)}`])).map((x): Target => ({ type: 'effect', effect: e.id, kind: e.kind, name: x.name })))),
]
