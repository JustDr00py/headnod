import { PRESETS } from './presets'
import { edit, type Synth, togglePanel, useStore, type Wave } from './store'
import { channelColor } from './theme'
import { Knob } from './ui'

type Setting = Exclude<keyof Synth, 'wave'>
const percent = (v: number) => `${Math.round(v * 100)}%`
const seconds = (v: number) => (v < 1 ? `${Math.round(v * 1000)} ms` : `${v.toFixed(1)} s`)

/** `log` spreads the knob evenly by ratio, which suits times and frequencies. */
const CONTROLS: { group: string; items: { key: Setting; label: string; min: number; max: number; log?: boolean; show: (v: number) => string }[] }[] = [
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

export function SynthPanel({ channel, synth }: { channel: number; synth: Synth }) {
  const open = useStore((s) => s.panels.synth)
  const set = (next: Synth, gesture = false) => edit({ type: 'setSynth', channel, synth: next }, gesture)
  const preset = Object.keys(PRESETS).find((name) => (Object.keys(synth) as (keyof Synth)[])
    // The engine stores 32-bit numbers, so compare loosely.
    .every((k) => (k === 'wave' ? synth.wave === PRESETS[name]!.wave : Math.abs(synth[k] - PRESETS[name]![k]) < 1e-3)))
  const toggle = (
    <button className="fold" aria-expanded={open} onClick={() => togglePanel('synth')}>
      {open ? '▾' : '▸'} Synth{!open && ` · ${preset ?? 'Custom'}`}
    </button>
  )
  if (!open) return <div className="synth">{toggle}</div>
  return (
    <div className="synth" aria-label="Synth settings">
      {toggle}
      <div className="group">
        <label>Preset
          <select value={preset ?? ''} onChange={(e) => set(PRESETS[e.target.value]!)}>
            {!preset && <option value="" disabled>Custom</option>}
            {Object.keys(PRESETS).map((p) => <option key={p}>{p}</option>)}
          </select>
        </label>
        <label>Wave
          <select value={synth.wave} onChange={(e) => set({ ...synth, wave: e.target.value as Wave })}>
            {['sine', 'triangle', 'saw', 'square'].map((w) => <option key={w} value={w}>{w[0]!.toUpperCase() + w.slice(1)}</option>)}
          </select>
        </label>
      </div>
      {CONTROLS.map(({ group, items }) => (
        <div className="group" key={group} role="group" aria-label={group}>
          <h3>{group}</h3>
          {items.map(({ key, label, min, max, log, show }) => (
            <Knob key={key} label={label} value={synth[key]} min={min} max={max} log={log} show={show} color={channelColor(channel)}
              reset={(preset ? PRESETS[preset]! : PRESETS['Round bass']!)[key]} onChange={(v) => set({ ...synth, [key]: v }, true)} />
          ))}
        </div>
      ))}
    </div>
  )
}
