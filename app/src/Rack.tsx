import { Automatable } from './Automatable'
import { EqButton } from './EqPanel'
import { feeds, paramText, percent } from './controls'
import { format, PluginButton } from './PluginPanel'
import { type Effect, edit, type Project, useStore } from './store'
import { Icon, Knob, Menu } from './ui'

function Unit({ project, effect, first, last, own }: { project: Project; effect: Effect; first: boolean; last: boolean; own: number | null }) {
  const spec = useStore((s) => s.effects.find((e) => e.kind === effect.kind))
  if (!spec && !effect.plugin) return null
  const { id } = effect
  const label = effect.plugin?.name ?? spec!.label
  const set = (name: string, value: number, gesture = false) => edit({ type: 'setEffect', effect: id, name, value }, gesture)
  return (
    <div className={effect.on ? 'unit' : 'unit off'} role="group" aria-label={label}>
      <header>
        <button className="lamp" aria-pressed={effect.on} aria-label={`${effect.on ? 'Bypass' : 'Turn on'} ${label}`} title={effect.on ? 'Bypass' : 'Turn on'}
          onClick={() => edit({ type: 'setEffectOn', effect: id, on: !effect.on })} />
        <strong>{label}</strong>
        <button className="quiet" disabled={first} aria-label={`Move ${label} earlier`} title="Move earlier" onClick={() => edit({ type: 'moveEffect', effect: id, later: false })}>‹</button>
        <button className="quiet" disabled={last} aria-label={`Move ${label} later`} title="Move later" onClick={() => edit({ type: 'moveEffect', effect: id, later: true })}>›</button>
        <button className="quiet" aria-label={`Remove ${label}`} title="Remove" onClick={() => edit({ type: 'removeEffect', effect: id })}>×</button>
      </header>
      {effect.plugin ? <PluginButton owner={id} plugin={effect.plugin} /> : effect.kind === 'eq' ? <EqButton effect={effect} /> : <div className="knobs">
        {spec!.params.map((p) => {
          const value = effect.values[p.name] ?? p.default
          return p.options.length ? (
            <label key={p.name}>{p.label}
              <select aria-label={`${label} ${p.label}`} value={value} onChange={(e) => set(p.name, Number(e.target.value))}>
                {p.options.map(([v, name]) => <option key={v} value={v}>{name}</option>)}
              </select>
            </label>
          ) : (
            <Automatable key={p.name} target={{ type: 'effect', effect: id, kind: effect.kind, name: p.name }}>
              <Knob label={p.label} value={value} min={p.min} max={p.max} log={p.log} reset={p.default} show={(v) => paramText(p, v)} onChange={(v) => set(p.name, v, true)} />
            </Automatable>
          )
        })}
        {effect.kind === 'compressor' && (
          <label title="Turns this track down whenever the chosen track plays">Duck from
            <select aria-label="Duck from" value={effect.key ?? ''} onChange={(e) => edit({ type: 'setEffectKey', effect: id, track: e.target.value ? Number(e.target.value) : null })}>
              <option value="">Itself</option>
              {project.mixer.tracks.filter((t) => t.id !== own && !t.shared).map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}
            </select>
          </label>
        )}
      </div>}
    </div>
  )
}

/** How much a track sends to each shared effect or, for a shared effect, how much each track sends to it. */
function Sends({ project, track, shared }: { project: Project; track: number; shared: boolean }) {
  const pairs = feeds(project).filter(([from, to]) => (shared ? to : from).id === track)
  if (!pairs.length) return null
  return (
    <div className="unit sends" role="group" aria-label={shared ? 'Fed by' : 'Send to'}>
      <header><strong>{shared ? 'Fed by' : 'Send to'}</strong></header>
      <div className="knobs">
        {pairs.map(([from, to]) => {
          const other = shared ? from : to
          return (
            <Automatable key={other.id} target={{ type: 'trackSend', track: from.id, to: to.id }}>
              <Knob label={other.name} value={from.sends[to.id] ?? 0} min={0} max={1} reset={0} show={percent}
                onChange={(amount) => edit({ type: 'setSend', track: from.id, to: to.id, amount }, true)} />
            </Automatable>
          )
        })}
      </div>
    </div>
  )
}

/** The effect chain of one track, or of master when `track` is null. */
export function Rack({ project, track, onClose }: { project: Project; track: number | null; onClose: () => void }) {
  const specs = useStore((s) => s.effects)
  const owner = project.mixer.tracks.find((t) => t.id === track)
  const plugins = useStore((s) => s.plugins).filter((p) => !p.instrument)
  const chain = owner?.effects ?? project.mixer.effects
  return (
    <section className="rack" aria-label={`${owner?.name ?? 'Master'} effects`}>
      <div className="title">
        <strong>{owner?.name ?? 'Master'}</strong>
        <Menu label="Add effect" up content={[...specs.map((s) => ({ name: s.label, run: () => edit({ type: 'addEffect', track, kind: s.kind }) })),
          ...plugins.map((p) => ({ name: `${p.name} (${format(p)})`, run: () => edit({ type: 'addPluginEffect', track, id: p.id, name: p.name }) }))]}><Icon name="plus" />Effect</Menu>
        {owner?.shared && <button className="quiet" title="Remove this shared effect" onClick={() => edit({ type: 'removeShared', track: owner.id })}>Remove</button>}
        <button className="quiet" onClick={onClose}>Close</button>
      </div>
      <div className="chain">
        {owner && <Sends project={project} track={owner.id} shared={owner.shared} />}
        {!chain.length && <p className="hint">No effects yet. Sound passes through them from left to right.</p>}
        {chain.map((e, i) => <Unit key={e.id} project={project} effect={e} first={i === 0} last={i === chain.length - 1} own={track} />)}
      </div>
    </section>
  )
}
