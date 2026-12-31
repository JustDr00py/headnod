import { type ReactNode, useEffect, useRef } from 'react'
import { NameField } from './NameField'
import { Rack } from './Rack'
import { addShared, type Command, type Effect, edit, endGesture, type Project, setRack, useStore } from './store'
import { Automatable } from './Automatable'
import { decibels, panText } from './controls'
import { channelColor, INK } from './theme'
import { onTransport, type Transport } from './transport'
import { Icon, Knob, Menu } from './ui'

function Fader({ label, value, reset, onChange }: { label: string; value: number; reset: number; onChange: (v: number) => Command }) {
  return (
    <div className="faderBox"><input type="range" className="fader" aria-label={label} aria-valuetext={decibels(value)} title={`${label}: ${decibels(value)}. Double-click to reset.`}
      min={0} max={1.5} step={0.01} value={value} onChange={(e) => edit(onChange(Number(e.target.value)), true)}
      onPointerUp={endGesture} onKeyUp={endGesture} onDoubleClick={() => edit(onChange(reset))} /></div>
  )
}

/** Shows -48 dB to 0 dB. Updates the page directly, so playback never re-renders the mixer. */
function Meter({ read }: { read: (t: Transport) => number }) {
  const bar = useRef<HTMLDivElement>(null)
  const latest = useRef(read)
  latest.current = read
  useEffect(() => {
    let level = 0
    return onTransport((t) => {
      level = Math.max(latest.current(t), level * 0.88)
      if (!bar.current) return
      // Covering the unlit part keeps the colours fixed to their levels.
      bar.current.style.transform = `scaleY(${1 - Math.min(1, Math.max(0, 1 + (20 * Math.log10(level + 1e-6)) / 48))})`
    })
  }, [])
  return <div className="meter"><div ref={bar} /></div>
}

function Strip({ name, color, id, className = '', children }: { name: string; id?: number; color: string; className?: string; children: ReactNode }) {
  const renaming = useStore((s) => id !== undefined && s.renaming === `track${id}`)
  return (
    <div className={`strip ${className}`} data-track={id} style={{ '--tint': color }}>
      {renaming ? <NameField kind="track" id={id!} name={name} /> : id === undefined ? <strong>{name}</strong>
        : <strong title={`${name}. Double-click to rename.`} onDoubleClick={() => useStore.setState({ renaming: `track${id}` })}>{name}</strong>}
      {children}
    </div>
  )
}

export function Mixer({ project }: { project: Project }) {
  const { tracks, master_gain, effects } = project.mixer
  const specs = useStore((s) => s.effects)
  const open = useStore((s) => s.rack)
  const shown = open === 'master' || tracks.some((t) => t.id === open) ? open : null
  const strips = useRef<HTMLDivElement>(null)
  useEffect(() => {
    strips.current?.querySelector(`[data-track="${shown}"]`)?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }, [shown])
  const fx = (owner: number | 'master', name: string, chain: Effect[], sending = false) => (
    <button className={shown === owner ? 'fx on' : chain.length || sending ? 'fx used' : 'fx'} aria-expanded={shown === owner} aria-label={`${name} effects`} title={`${name} effects`}
      onClick={() => setRack(shown === owner ? null : owner)}>FX{chain.length > 0 && ` ${chain.length}`}</button>
  )
  return (
    <section className="mixer" aria-label="Mixer">
      {shown !== null && <Rack project={project} track={shown === 'master' ? null : shown} onClose={() => setRack(null)} />}
      <div className="strips" ref={strips}>
        {/* Shared effects sit next to master, after every track that feeds them. */}
        {tracks.map((t, i) => ({ t, i })).sort((a, b) => Number(a.t.shared) - Number(b.t.shared)).map(({ t, i }) => {
          const source = project.channels.find((c) => c.track === t.id)
          return (
            <Strip key={t.id} id={t.id} name={t.name} color={source ? channelColor(source.id) : t.shared ? INK.cream : INK.strong} className={t.shared ? 'shared' : ''}>
              {fx(t.id, t.name, t.effects, Object.keys(t.sends).length > 0)}
              <Automatable target={{ type: 'trackPan', track: t.id }}><Knob small label={`${t.name} pan`} value={t.pan} min={-1} max={1} reset={0} show={panText} onChange={(pan) => edit({ type: 'setTrackPan', track: t.id, pan }, true)} /></Automatable>
              <div className="level">
                <Automatable target={{ type: 'trackGain', track: t.id }}><Fader label={`${t.name} volume`} value={t.gain} reset={1} onChange={(gain) => ({ type: 'setTrackGain', track: t.id, gain })} /></Automatable>
                <Meter read={(s) => s.tracks[i] ?? 0} />
              </div>
              <output>{decibels(t.gain).replace(' dB', '')}</output>
              <div className="pair">
                <button className={t.muted ? 'mute on' : ''} aria-pressed={t.muted} aria-label={`Mute ${t.name}`} title="Mute" onClick={() => edit({ type: 'setTrackMuted', track: t.id, muted: !t.muted })}>M</button>
                <button className={t.solo ? 'solo on' : ''} aria-pressed={t.solo} aria-label={`Solo ${t.name}`} title="Solo" onClick={() => edit({ type: 'setTrackSolo', track: t.id, solo: !t.solo })}>S</button>
              </div>
            </Strip>
          )
        })}
      </div>
      <Menu label="Add a shared effect" className="addShared" up content={['reverb', 'delay'].flatMap((kind) => specs.filter((s) => s.kind === kind))
        .map((s) => ({ name: `Shared ${s.label.toLowerCase()}`, run: () => addShared(s) }))}><span><Icon name="plus" />Shared</span></Menu>
      <Strip name="Master" color={INK.cream} className="master">
        {fx('master', 'Master', effects)}
        <div className="level">
          <Automatable target={{ type: 'master' }}><Fader label="Master volume" value={master_gain} reset={0.8} onChange={(gain) => ({ type: 'setMasterGain', gain })} /></Automatable>
          <Meter read={(s) => s.peaks[0]} />
          <Meter read={(s) => s.peaks[1]} />
        </div>
        <output>{decibels(master_gain)}</output>
      </Strip>
    </section>
  )
}
