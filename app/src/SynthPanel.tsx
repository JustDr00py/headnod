import { Automatable } from './Automatable'
import { SETTINGS } from './controls'
import { PRESETS } from './presets'
import { edit, type Synth, togglePanel, useStore, type Wave } from './store'
import { channelColor } from './theme'
import { Knob } from './ui'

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
      {SETTINGS.map(({ group, items }) => (
        <div className="group" key={group} role="group" aria-label={group}>
          <h3>{group}</h3>
          {items.map(({ key, label, min, max, log, show }) => (
            <Automatable key={key} target={{ type: 'synth', channel, setting: key }}><Knob label={label} value={synth[key]} min={min} max={max} log={log} show={show} color={channelColor(channel)}
              reset={(preset ? PRESETS[preset]! : PRESETS['Round bass']!)[key]} onChange={(v) => set({ ...synth, [key]: v }, true)} /></Automatable>
          ))}
        </div>
      ))}
    </div>
  )
}
