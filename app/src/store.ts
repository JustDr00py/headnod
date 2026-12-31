import { invoke } from '@tauri-apps/api/core'
import { create } from 'zustand'

export const STEP = 240
export const ROOT_PITCH = 60

export interface Note { start: number; length: number; pitch: number; velocity: number }
export type Wave = 'sine' | 'triangle' | 'saw' | 'square'
export interface Synth {
  wave: Wave; detune: number; sub: number; noise: number; cutoff: number; resonance: number
  sweep: number; sweep_decay: number; attack: number; decay: number; sustain: number; release: number
}
export interface Channel { synth: Synth | null; id: number; name: string; sample: { hash: string; name: string } | null; gain: number; pan: number; muted: boolean; timeline: boolean; track: number | null }
export interface Pattern { id: number; name: string; steps: number; notes: Record<string, Note[]> }
export interface Audio { channel: number; seconds: number; offset: number; fit: number | null }
export interface Point { tick: number; value: number }
export type Target =
  | { type: 'master' }
  | { type: 'trackGain' | 'trackPan'; track: number }
  | { type: 'effect'; effect: number; kind: string; name: string }
  | { type: 'synth'; channel: number; setting: Exclude<keyof Synth, 'wave'> }
/** Holds exactly one of a pattern, audio or automation. */
export interface Clip { id: number; lane: number; start: number; length: number; pattern?: number; audio?: Audio; automation?: { target: Target; points: Point[] } }
export interface Effect { id: number; kind: string; on: boolean; values: Record<string, number>; key: number | null }
export interface Param { name: string; label: string; min: number; max: number; log: boolean; default: number; unit: string; options: [number, string][] }
export interface EffectSpec { kind: string; label: string; params: Param[] }
export interface Track { effects: Effect[]; id: number; name: string; gain: number; pan: number; muted: boolean; solo: boolean }
export interface Project { name: string; tempo: number; swing: number; channels: Channel[]; patterns: Pattern[]; song: { lanes: { name: string; muted: boolean }[]; clips: Clip[] }; mixer: { effects: Effect[]; master_gain: number; tracks: Track[] } }
export interface View {
  project: Project; pattern: number; song: boolean; focus: number | null; recording: boolean; tidy: boolean; keyboards: string[]; canUndo: boolean; canRedo: boolean; dirty: boolean
  path: string | null; missing: string[]; audioError: string | null; warning: string | null; unsaved: number; revision: number
}
/** Work left by a crash. */
export interface Unsaved { id: number; time: number; path: string | null; project: Project }
export interface Version { id: string; time: number; name: string | null; project: Project }
export interface Listing { path: string; parent: string | null; folders: string[]; files: string[] }

/** Mirrors the Rust `Command` type. */
export type Command =
  | { type: 'setTempo'; bpm: number }
  | { type: 'setSwing'; amount: number }
  | { type: 'setMasterGain'; gain: number }
  | { type: 'addSynth'; name: string; synth: Synth }
  | { type: 'setSynth'; channel: number; synth: Synth }
  | { type: 'removeChannel'; channel: number }
  | { type: 'setChannelGain'; channel: number; gain: number }
  | { type: 'setChannelMuted'; channel: number; muted: boolean }
  | { type: 'setTrackGain'; track: number; gain: number }
  | { type: 'setTrackPan'; track: number; pan: number }
  | { type: 'setTrackMuted'; track: number; muted: boolean }
  | { type: 'setTrackSolo'; track: number; solo: boolean }
  | { type: 'addEffect'; track: number | null; kind: string }
  | { type: 'removeEffect'; effect: number }
  | { type: 'setEffect'; effect: number; name: string; value: number }
  | { type: 'setEffectOn'; effect: number; on: boolean }
  | { type: 'setEffectKey'; effect: number; track: number | null }
  | { type: 'moveEffect'; effect: number; later: boolean }
  | { type: 'addPattern'; name: string }
  | { type: 'duplicatePattern'; pattern: number }
  | { type: 'removePattern'; pattern: number }
  | { type: 'setPatternSteps'; pattern: number; steps: number }
  | { type: 'addClip'; lane: number; pattern: number; start: number; length: number }
  | { type: 'addAutomation'; target: Target; lane: number | null; start: number; length: number }
  | { type: 'setClip'; clip: Clip }
  | { type: 'repeatClip'; clip: number }
  | { type: 'splitClip'; clip: number; at: number }
  | { type: 'removeClip'; clip: number }
  | { type: 'makeUnique'; clip: number }
  | { type: 'addLane' }
  | { type: 'setLaneMuted'; lane: number; muted: boolean }
  | { type: 'setStep'; pattern: number; channel: number; step: number; velocity: number | null }
  | { type: 'setNotes'; pattern: number; channel: number; notes: Note[] }

export interface Panels { browser: boolean; mixer: boolean; synth: boolean }

/** The panel layout from last time. */
function saved(): Partial<Panels> {
  try {
    return JSON.parse(localStorage.getItem('panels') ?? '{}')
  } catch {
    return {}
  }
}

export function togglePanel(name: keyof Panels) {
  const panels = { ...useStore.getState().panels }
  panels[name] = !panels[name]
  localStorage.setItem('panels', JSON.stringify(panels))
  useStore.setState({ panels })
}

export const useStore = create<{ view: View | null; error: string | null; typing: boolean; effects: EffectSpec[]; info: string | null; panels: Panels; /** Whose effects are showing. */ rack: number | 'master' | null; automate: { target: Target; x: number; y: number } | null }>(() => ({
  view: null, error: null, typing: false, effects: [], info: null, rack: null, automate: null, panels: { browser: (globalThis.innerWidth ?? 0) >= 1200, mixer: true, synth: true, ...saved() },
}))

/** Shows one track's effects, opening the mixer if it is hidden. */
export function setRack(rack: number | 'master' | null) {
  if (rack !== null && !useStore.getState().panels.mixer) togglePanel('mixer')
  useStore.setState({ rack })
}

/** Calls the backend, showing any failure to the user. */
export async function call<T>(name: string, args?: Record<string, unknown>): Promise<T | undefined> {
  try {
    return await invoke<T>(name, args)
  } catch (e) {
    useStore.setState({ error: String(e) })
    return undefined
  }
}

/** Calls a backend command that returns the updated project. */
export async function update(name: string, args?: Record<string, unknown>) {
  // A failed command may still have changed something, such as saving without keeping a version.
  const view = (await call<View>(name, args)) ?? (name === 'view' ? undefined : await call<View>('view'))
  if (view && view.revision > (useStore.getState().view?.revision ?? 0)) useStore.setState({ view })
}

export const edit = (command: Command, gesture = false) => update('edit', { command, gesture })
export const endGesture = () => call('end_gesture')
