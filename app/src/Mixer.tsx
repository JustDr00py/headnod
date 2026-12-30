import { useEffect, useRef } from 'react'
import { type Command, edit, endGesture, type Project } from './store'
import { onTransport } from './transport'

const db = (gain: number) => (gain === 0 ? '−∞' : (20 * Math.log10(gain)).toFixed(1))

export function Slider({ label, value, min, max, reset, onChange, className }: {
  label: string; value: number; min: number; max: number; reset: number; className?: string; onChange: (v: number) => Command
}) {
  return (
    <input type="range" className={className} aria-label={label} title={`${label} (double-click to reset)`}
      min={min} max={max} step={0.01} value={value}
      onChange={(e) => edit(onChange(Number(e.target.value)), true)}
      onPointerUp={endGesture} onKeyUp={endGesture} onDoubleClick={() => edit(onChange(reset))} />
  )
}

function Meter() {
  const bars = [useRef<HTMLDivElement>(null), useRef<HTMLDivElement>(null)]
  useEffect(() => {
    const level = [0, 0]
    return onTransport((t) => bars.forEach((bar, s) => {
      level[s] = Math.max(t.peaks[s]!, level[s]! * 0.9)
      // Shows -48 dB to 0 dB.
      const height = Math.min(1, Math.max(0, 1 + (20 * Math.log10(level[s]! + 1e-6)) / 48))
      if (!bar.current) return
      bar.current.style.transform = `scaleY(${height})`
      bar.current.classList.toggle('hot', level[s]! >= 1)
    }))
  }, [])
  return <div className="meter">{bars.map((r, i) => <div key={i}><div ref={r} /></div>)}</div>
}

export function Mixer({ project }: { project: Project }) {
  const { tracks, master_gain } = project.mixer
  return (
    <section className="mixer" aria-label="Mixer">
      {tracks.map((t) => (
        <div className="strip" key={t.id}>
          <strong title={t.name}>{t.name}</strong>
          <Slider label={`${t.name} pan`} className="pan" value={t.pan} min={-1} max={1} reset={0} onChange={(pan) => ({ type: 'setTrackPan', track: t.id, pan })} />
          <Slider label={`${t.name} volume`} className="fader" value={t.gain} min={0} max={1.5} reset={1} onChange={(gain) => ({ type: 'setTrackGain', track: t.id, gain })} />
          <output>{db(t.gain)}</output>
          <div className="pair">
            <button className={t.muted ? 'on mute' : ''} aria-pressed={t.muted} title="Mute" onClick={() => edit({ type: 'setTrackMuted', track: t.id, muted: !t.muted })}>M</button>
            <button className={t.solo ? 'on' : ''} aria-pressed={t.solo} title="Solo" onClick={() => edit({ type: 'setTrackSolo', track: t.id, solo: !t.solo })}>S</button>
          </div>
        </div>
      ))}
      <div className="strip master">
        <strong>Master</strong>
        <div className="masterRow">
          <Slider label="Master volume" className="fader" value={master_gain} min={0} max={1.5} reset={0.8} onChange={(gain) => ({ type: 'setMasterGain', gain })} />
          <Meter />
        </div>
        <output>{db(master_gain)}</output>
      </div>
    </section>
  )
}
