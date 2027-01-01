import type { Editing } from './sound'
import { invoke } from '@tauri-apps/api/core'
import { create } from 'zustand'

export const STEP = 240
export const ROOT_PITCH = 60

export interface Note { start: number; length: number; pitch: number; velocity: number; /** Ticks that it plays late, or early if negative. */ nudge?: number; /** How many hits its length is divided into. */ roll?: number }
/** What dragging on a step in Beat changes. */
export type Tool = 'steps' | 'volume' | 'timing' | 'rolls'
export type Wave = 'sine' | 'triangle' | 'saw' | 'square'
export interface Synth {
  wave: Wave; detune: number; sub: number; noise: number; cutoff: number; resonance: number
  sweep: number; sweep_decay: number; attack: number; decay: number; sustain: number; release: number
}
/** `key` is the one that steps play. */
export interface Instrument { path: string; name: string; key: number }
/** A CLAP or VST3 plugin, with the settings that were changed after what it saved itself. */
export interface Plugin { id: string; name: string; values: Record<string, number>; state?: string }
/** A synthesizer connected by MIDI. Channels and presets count from 0. */
export interface External { port: string; channel: number; preset: number | null }
export interface PluginSetting { id: number; name: string; group: string; min: number; max: number; default: number; /** What it is unless changed. */ value: number; stepped: boolean; automatable: boolean }
export interface PluginKind { id: string; name: string; vendor: string; version: string; instrument: boolean }
/** Why a plugin is not playing. */
export type Trouble = { state: 'opening' | 'missing' } | { state: 'failed'; why: string }
/** How a sound was changed. Times are seconds of the original, except fades. */
export interface Edit { from: number; /** Null for its end. */ to: number | null; reverse: boolean; length: number; tune: number; smooth: boolean; fade_in: number; fade_out: number }
export interface SampleRef { hash: string; name: string; /** What it was made from. */ made?: { from: string; edit: Edit; /** What it lasts at any tempo. */ ticks?: number } }
/** How one sample of a channel plays. Tuning is in semitones, delay in seconds. */
export interface Shape { gain: number; tune: number; delay: number; muted: boolean }
/** `sample` played by `shape`, and `layers` along with it. */
export interface Channel { plugin?: Plugin; external?: External; instrument: Instrument | null; synth: Synth | null; id: number; name: string; sample: SampleRef | null; shape: Shape; layers: { sample: SampleRef; shape: Shape }[]; gain: number; pan: number; muted: boolean; /** In place of the project's. */ swing?: number; timeline: boolean; /** Channels of one group stop each other, as pieces of a loop do. */ group?: number; track: number | null }
export interface Pattern { id: number; name: string; steps: number; notes: Record<string, Note[]> }
export interface Audio { channel: number; seconds: number; offset: number; fit: number | null; takes?: TakeList }
/** Takes of one loop, one after another in the sample. Each part lasts until the next. Times are seconds within a take. */
export interface TakeList { seconds: number; count: number; parts: { from: number; take: number }[] }
export interface Point { tick: number; value: number }
export type Target =
  | { type: 'master' }
  | { type: 'trackGain' | 'trackPan'; track: number }
  | { type: 'effect'; effect: number; kind: string; name: string }
  | { type: 'trackSend'; track: number; to: number }
  | { /** The pitch and mod wheels of a sound. */ type: 'bend' | 'wheel'; channel: number }
  | { type: 'plugin'; owner: number; setting: number; name: string; min: number; max: number; default: number }
  | { type: 'synth'; channel: number; setting: Exclude<keyof Synth, 'wave'> }
/** Holds exactly one of a pattern, audio or automation. */
export interface Clip { id: number; lane: number; start: number; length: number; pattern?: number; audio?: Audio; automation?: { target: Target; points: Point[] } }
export interface Effect { id: number; kind: string; on: boolean; values: Record<string, number>; key: number | null; plugin?: Plugin }
export interface Param { name: string; label: string; min: number; max: number; log: boolean; default: number; unit: string; options: [number, string][] }
export interface EffectSpec { kind: string; label: string; params: Param[] }
/** A shared track holds effects that other tracks feed through their `sends`, by its id. */
export interface Track { shared: boolean; sends: Record<string, number>; effects: Effect[]; id: number; name: string; gain: number; pan: number; muted: boolean; solo: boolean }
/** A knob of a MIDI controller that moves a control. */
export interface Link { knob: { channel: number; number: number }; target: Target }
export interface Project { /** Missing if there are none. */ knobs?: Link[]; name: string; tempo: number; swing: number; channels: Channel[]; patterns: Pattern[]; song: { lanes: { name: string; muted: boolean }[]; clips: Clip[] }; mixer: { effects: Effect[]; master_gain: number; tracks: Track[] } }
export interface View {
  project: Project; pattern: number; song: boolean; focus: number | null; recording: boolean; /** Where the audio being recorded starts. */ taking: number | null; /** The part of a clip being recorded again. */ punch: [number, number] | null; /** The part of the song that repeats, in ticks. */ cycle: [number, number] | null; /** The open audio input; empty for the default one. */ input: string | null; /** The track the input is heard through, 0 for none, null if not heard. */ hear: number | null; metronome: boolean; tidy: boolean; /** MIDI outputs that are connected. */ synths: string[]; /** The control that the next knob is linked to. */ linking: Target | null; keyboards: string[]; /** How many pads a controller was set up for, and how many were hit so far while that happens. */ pads: { known: number; learning: number | null }; canUndo: boolean; canRedo: boolean; dirty: boolean
  /** A missing output is the system's default one. */ sound: { output: string | null; buffer: number }; path: string | null; missing: string[]; /** Those that have a window of their own. */ windows: number[]; /** Those that are not playing, by the channel or effect that uses them. */ plugins: Record<string, Trouble>; audioError: string | null; warning: string | null; unsaved: number; revision: number
}
export interface DeviceInfo { id: string; name: string }
/** Work left by a crash. */
export interface Unsaved { id: number; time: number; path: string | null; project: Project; /** Seconds of a recording that was in progress. */ recording: number | null }
export interface Version { id: string; time: number; name: string | null; project: Project }
export interface Listing { path: string; parent: string | null; folders: string[]; files: string[]; /** Better names for some of them. */ labels: Record<string, string> }

/** Something in the Sound Library. */
export interface Pack {
  id: string; title: string; about: string; group: string; download: number; size: number; licence: string; credit: string
  installed: boolean; /** Bytes so far, while downloading. */ received: number | null; error: string | null; /** Whether this project plays it. */ used: boolean
}
/** Something the user added to the library. */
export interface Own { name: string; size: number; instruments: number; sounds: number; used: boolean }
/** How the backend names the Sound Library when browsing. */
export const LIBRARY = 'library:'

/** Mirrors the Rust `Command` type. */
export type Command =
  | { type: 'setTempo'; bpm: number }
  | { type: 'setSwing'; amount: number }
  | { type: 'setMasterGain'; gain: number }
  | { type: 'addSynth'; name: string; synth: Synth }
  | { type: 'setSynth'; channel: number; synth: Synth }
  | { type: 'setInstrument'; channel: number; instrument: Instrument }
  | { type: 'addPluginChannel'; id: string; name: string }
  | { type: 'setPluginChannel'; channel: number; id: string; name: string }
  | { type: 'addPluginEffect'; track: number | null; id: string; name: string }
  | { type: 'setPluginValue'; owner: number; setting: number; value: number }
  | { type: 'unlinkKnob'; target: Target }
  | { type: 'addExternal'; name: string; external: External }
  | { type: 'setExternal'; channel: number; external: External }
  | { type: 'removeChannel'; channel: number }
  /** Layer 0 is the channel's own sample. */
  | { type: 'setLayer'; channel: number; layer: number; shape: Shape }
  | { type: 'removeLayer'; channel: number; layer: number }
  | { type: 'setChannelGain'; channel: number; gain: number }
  | { type: 'setChannelMuted'; channel: number; muted: boolean }
  | { type: 'setTrackGain'; track: number; gain: number }
  | { type: 'renameChannel'; channel: number; name: string }
  | { type: 'renameTrack'; track: number; name: string }
  | { type: 'setTrackPan'; track: number; pan: number }
  | { type: 'setTrackMuted'; track: number; muted: boolean }
  | { type: 'setTrackSolo'; track: number; solo: boolean }
  | { type: 'addShared'; name: string; kind: string }
  | { type: 'removeShared'; track: number }
  | { type: 'setSend'; track: number; to: number; amount: number }
  | { type: 'addEffect'; track: number | null; kind: string }
  | { type: 'removeEffect'; effect: number }
  | { type: 'setEffect'; effect: number; name: string; value: number }
  | { type: 'setEffectValues'; effect: number; values: Record<string, number> }
  | { type: 'setEffectOn'; effect: number; on: boolean }
  | { type: 'setEffectKey'; effect: number; track: number | null }
  | { type: 'moveEffect'; effect: number; later: boolean }
  | { type: 'addPattern'; name: string }
  | { type: 'duplicatePattern'; pattern: number }
  | { type: 'removePieces'; group: number }
  | { type: 'renamePattern'; pattern: number; name: string }
  | { type: 'removePattern'; pattern: number }
  | { type: 'setPatternSteps'; pattern: number; steps: number }
  | { type: 'addClip'; lane: number; pattern: number; start: number; length: number }
  | { type: 'addAutomation'; target: Target; lane: number | null; start: number; length: number }
  | { type: 'setClip'; clip: Clip }
  | { type: 'repeatClip'; clip: number }
  | { type: 'splitClip'; clip: number; at: number }
  | { type: 'removeClip'; clip: number }
  | { type: 'useTake'; clip: number; take: number; from: number; to: number }
  | { type: 'makeUnique'; clip: number }
  | { type: 'addLane' }
  | { type: 'setLaneMuted'; lane: number; muted: boolean }
  | { type: 'setStep'; pattern: number; channel: number; step: number; velocity: number | null }
  | { type: 'setHit'; pattern: number; channel: number; step: number; nudge: number; roll: number }
  | { type: 'setChannelSwing'; channel: number; swing: number | null }
  | { type: 'setNotes'; pattern: number; channel: number; notes: Note[] }

export interface Panels { browser: boolean; mixer: boolean; synth: boolean; layers: boolean; guide: boolean; pads: boolean }

/** The panel layout from last time. */
function saved(): Partial<Panels> {
  try {
    return JSON.parse(localStorage.getItem('panels') ?? '{}')
  } catch {
    return {}
  }
}

/** Whether the guide took the place of the sound browser, which then comes back. */
let swapped = false

export function togglePanel(name: keyof Panels) {
  const panels = { ...useStore.getState().panels }
  panels[name] = !panels[name]
  // Narrow windows have room for one of them beside the editors.
  if (innerWidth <= 1050 && name === 'guide') {
    if (panels.guide) [swapped, panels.browser] = [panels.browser, false]
    else if (swapped) panels.browser = true
  }
  if (innerWidth <= 1050 && name === 'browser' && panels.browser) panels.guide = false
  if (!panels.guide) swapped = false
  localStorage.setItem('panels', JSON.stringify(panels))
  useStore.setState({ panels })
}

/** What can be renamed where it is shown. */
export type Named = 'pattern' | 'channel' | 'track'

export const useStore = create<{ /** The EQ whose graph is open. */ eq: number | null; /** The loop being chopped. */ chopping: { hash: string; name: string; channel: number | null } | null; /** The sound being edited. */ editing: Editing | null; /** What dragging on a step changes. */ tool: Tool; /** Which rows the pads show. */ bank: number; /** The channels that the pads on screen play, while they are there. */ pads: number[] | null; /** What has its name typed right now, such as pattern1. */ renaming: `${Named}${number}` | null; /** The channel or effect whose plugin settings are open. */ plugin: number | null; /** What is on this computer. */ plugins: PluginKind[]; /** Whether the Sound Library is open. */ library: boolean; /** A place that the sound browser should go to. */ goTo: string | null; view: View | null; error: string | null; typing: boolean; effects: EffectSpec[]; info: string | null; panels: Panels; /** Whose effects are showing. */ rack: number | 'master' | null; automate: { target: Target; x: number; y: number } | null }>(() => ({
  eq: null, chopping: null, editing: null, tool: 'steps', bank: 0, pads: null, renaming: null, plugin: null, plugins: [], library: false, goTo: null, view: null, error: null, typing: false, effects: [], info: null, rack: null, automate: null, panels: { browser: (globalThis.innerWidth ?? 0) >= 1200, mixer: true, synth: true, layers: false, guide: false, pads: false, ...saved() },
}))

/** Shows a place in the sound browser, opening it if it is hidden. */
export function browseTo(place: string) {
  if (!useStore.getState().panels.browser) togglePanel('browser')
  useStore.setState({ library: false, goTo: place })
}

/** Shows one track's effects, opening the mixer if it is hidden. */
export function setRack(rack: number | 'master' | null) {
  if (rack !== null && !useStore.getState().panels.mixer) togglePanel('mixer')
  useStore.setState({ rack })
}

/** The pitch that a channel's steps play. */
export const stepPitch = (c: Channel) => c.instrument?.key ?? ROOT_PITCH

/** Whether a path is a SoundFont, which holds many instruments. */
export const isSoundFont = (path: string) => /\.sf[23]$/i.test(path)
export const isInstrument = (path: string) => /\.sfz$/i.test(path) || isSoundFont(path) || isSoundFont(path.slice(0, path.lastIndexOf('/')))

/** Hears, adds or replaces a sound from a file, saying so while a big instrument loads. */
export async function withFile(path: string, run: () => Promise<unknown>, name = path.split('/').pop()) {
  const loading = `Loading ${name}…`
  if (isInstrument(path)) useStore.setState({ info: loading })
  await run()
  if (useStore.getState().info === loading) useStore.setState({ info: null })
}

/** Calls the backend, showing any failure to the user. */
export async function call<T>(name: string, args?: Record<string, unknown>, failed = (error: string) => useStore.setState({ error })): Promise<T | undefined> {
  try {
    return await invoke<T>(name, args)
  } catch (e) {
    failed(String(e))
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
/** Adds an effect that tracks can share, and shows which tracks feed it. */
export async function addShared({ kind, label }: EffectSpec) {
  const names = useStore.getState().view?.project.mixer.tracks.map((t) => t.name) ?? []
  let name = label
  for (let i = 2; names.includes(name); i++) name = `${label} ${i}`
  await edit({ type: 'addShared', name, kind })
  const added = useStore.getState().view?.project.mixer.tracks.at(-1)
  if (added?.name === name) setRack(added.id)
}
export const endGesture = () => call('end_gesture')
