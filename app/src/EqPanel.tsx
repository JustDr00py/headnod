import { type KeyboardEvent, type PointerEvent, useEffect, useMemo, useRef, useState } from 'react'
import { Automatable } from './Automatable'
import { paramText } from './controls'
import { call, type Effect, edit, endGesture, type Project, useStore } from './store'
import { INK, patternColor } from './theme'
import { Knob, Menu } from './ui'

const BANDS = [1, 2, 3, 4, 5, 6, 7, 8]
const [LOW_CUT, HIGH_CUT, NOTCH] = [3, 4, 5]
const FLAT_Q = Math.SQRT1_2
/** Gain at the top edge of the graph, a little more than a band can have. */
const EDGE = 26
/** Spectrum levels at the bottom and top edges, in dB. */
const [QUIET, LOUD] = [-84, 6]

interface Curve { total: number[]; bands: (number[] | null)[] }
interface Spectra { before: number[]; after: number[]; other: number[] }
type Values = Record<string, number>

const clamp = (v: number, min: number, max: number) => Math.min(max, Math.max(min, v))
const xOf = (hz: number) => Math.log(hz / 20) / Math.log(1000)
const hzAt = (x: number) => clamp(20 * 1000 ** x, 20, 20000)
const yOf = (db: number) => 0.5 - db / EDGE / 2
const gainAt = (y: number) => clamp((0.5 - y) * 2 * EDGE, -24, 24)
/** Cuts and notches have no gain, so their height shows how sharp they are. */
const hasGain = (type: number) => type < LOW_CUT
const qToY = (q: number) => 0.5 - Math.log(q / FLAT_Q) / Math.log(12 / FLAT_Q) / 2.4
const yToQ = (y: number) => clamp(FLAT_Q * (12 / FLAT_Q) ** ((0.5 - y) * 2.4), 0.2, 12)

/** All settings of a band that is on. */
const band = (n: number, type: number, freq: number, gain = 0, q = 0.9, slope = 1): Values =>
  ({ [`on${n}`]: 1, [`type${n}`]: type, [`freq${n}`]: freq, [`gain${n}`]: gain, [`q${n}`]: q, [`slope${n}`]: slope })
const STARTS: { name: string; values: Values }[] = [
  { name: 'Flat', values: { ...band(1, 1, 100, 0, FLAT_Q), ...band(2, 0, 800), ...band(3, 2, 7000, 0, FLAT_Q) } },
  { name: 'Clean up low end', values: { ...band(1, LOW_CUT, 35, 0, FLAT_Q, 2), ...band(2, 0, 280, -3, 1) } },
  { name: 'Heavier kick', values: { ...band(1, 0, 62, 4, 1.2), ...band(2, 0, 350, -4, 1.2), ...band(3, 0, 3500, 3, 1) } },
  { name: 'Snare crack', values: { ...band(1, LOW_CUT, 100, 0, FLAT_Q, 2), ...band(2, 0, 200, 2.5, 1.2), ...band(3, 0, 2500, 4, 1), ...band(4, 2, 8000, 2, FLAT_Q) } },
  { name: 'Dusty sample', values: { ...band(1, LOW_CUT, 120, 0, FLAT_Q), ...band(2, 0, 900, 3, 0.8), ...band(3, HIGH_CUT, 5000, 0, FLAT_Q) } },
  { name: 'Make room for vocals', values: { ...band(1, 0, 3000, -3.5, 0.7) } },
]

function useCurve(values: Values): Curve | null {
  const [curve, setCurve] = useState<Curve | null>(null)
  const key = JSON.stringify(values)
  useEffect(() => {
    let current = true
    void call<Curve>('eq_curve', { values: JSON.parse(key) }).then((c) => { if (current && c) setCurve(c) })
    return () => { current = false }
  }, [key])
  return curve
}

const line = (levels: number[]) => levels.map((db, i) => `${i ? 'L' : 'M'}${(i / (levels.length - 1) * 100).toFixed(2)} ${(clamp(yOf(db), -0.05, 1.05) * 100).toFixed(2)}`).join('')

function Curves({ curve, selected }: { curve: Curve; selected: number | null }) {
  const own = selected === null ? null : curve.bands[selected - 1]
  return (
    <svg className="curve" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden>
      {own && <path className="area" d={`${line(own)}L100 50L0 50Z`} style={{ fill: patternColor(selected!) }} />}
      <path d={line(curve.total)} />
    </svg>
  )
}

/** The EQ as it shows among the other effects. */
export function EqButton({ effect }: { effect: Effect }) {
  const curve = useCurve(effect.values)
  const open = useStore((s) => s.eq === effect.id)
  return (
    <button className="eqButton" aria-label={open ? 'Close the EQ' : 'Open the EQ'} aria-expanded={open} onClick={() => useStore.setState({ eq: open ? null : effect.id, plugin: null })}>
      {curve && <Curves curve={curve} selected={null} />}
      <span>{open ? 'Close' : 'Open'}</span>
    </button>
  )
}

/** Draws live levels, falling slowly so that they can be read. */
function draw(canvas: HTMLCanvasElement, shown: Spectra, latest: Spectra, other: boolean) {
  const scale = devicePixelRatio || 1
  const [w, h] = [Math.round(canvas.clientWidth * scale), Math.round(canvas.clientHeight * scale)]
  if (canvas.width !== w || canvas.height !== h) [canvas.width, canvas.height] = [w, h]
  const g = canvas.getContext('2d')!
  g.clearRect(0, 0, w, h)
  g.fillStyle = INK.raised
  for (const hz of [50, 100, 200, 500, 1000, 2000, 5000, 10000]) g.fillRect(Math.round(xOf(hz) * w), 0, scale, h)
  for (const db of [-24, -12, 0, 12, 24]) g.fillRect(0, Math.round(yOf(db) * h), w, scale)
  const path = (key: keyof Spectra) => {
    const levels = shown[key]
    g.beginPath()
    levels.forEach((old, i) => {
      levels[i] = Math.max(latest[key][i]!, old - 1.6)
      const at = i / (levels.length - 1)
      // Music gets quieter towards the top, so it is drawn tilted, by 3 dB per octave.
      const level = levels[i]! + 3 * Math.log2(hzAt(at) / 1000)
      g.lineTo(at * w, h * (1 - (level - QUIET) / (LOUD - QUIET)))
    })
  }
  const fill = (key: keyof Spectra, color: string, alpha: number) => {
    path(key)
    g.lineTo(w, h * 2)
    g.lineTo(0, h * 2)
    g.globalAlpha = alpha
    g.fillStyle = color
    g.fill()
    g.globalAlpha = 1
  }
  fill('before', INK.soft, 0.2)
  fill('after', INK.mint, 0.28)
  if (other) {
    path('other')
    g.strokeStyle = INK.coral
    g.lineWidth = 1.5 * scale
    g.stroke()
  }
}

const silence = (): Spectra => ({ before: Array(200).fill(-120), after: Array(200).fill(-120), other: Array(200).fill(-120) })

/** A large EQ: bands are dragged on a graph, over the sound that goes through it. */
export function EqPanel({ project, id }: { project: Project; id: number }) {
  const owner = project.mixer.tracks.find((t) => t.effects.some((e) => e.id === id))
  const effect = (owner?.effects ?? project.mixer.effects).find((e) => e.id === id)
  const spec = useStore((s) => s.effects.find((e) => e.kind === 'eq'))
  const [selected, setSelected] = useState<number | null>(null)
  const [listening, setListening] = useState(false)
  const [other, setOther] = useState<number | null>(null)
  const graph = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const drag = useRef<{ band: number; dx: number; dy: number } | null>(null)
  const values = useMemo<Values>(() => ({ ...Object.fromEntries(spec?.params.map((p) => [p.name, p.default]) ?? []), ...effect?.values }), [spec, effect?.values])
  const curve = useCurve(values)
  const close = () => useStore.setState({ eq: null })
  const compared = project.mixer.tracks.some((t) => t.id === other) ? other : null

  // What the picture loop asks for. It runs on its own, so that playback never redraws the app.
  const wanted = useRef({ band: null as number | null, other: null as number | null })
  wanted.current = { band: listening && selected !== null ? selected - 1 : null, other: compared }
  useEffect(() => {
    let running = true
    const shown = silence()
    const next = async () => {
      if (!running) return
      const started = performance.now()
      const latest = await call<Spectra | null>('spectrum', { effect: id, ...wanted.current })
      if (!running) return
      if (canvas.current) draw(canvas.current, shown, latest ?? silence(), wanted.current.other !== null)
      // About 30 pictures a second.
      setTimeout(() => requestAnimationFrame(next), Math.max(0, 25 - (performance.now() - started)))
    }
    void next()
    return () => {
      running = false
      void call('spectrum', { effect: null, band: null, other: null })
    }
  }, [id])
  useEffect(() => {
    if (!effect) close()
  }, [effect])
  useEffect(() => {
    const key = (e: globalThis.KeyboardEvent) => { if (e.key === 'Escape' && !document.querySelector('dialog[open], [role=menu]')) close() }
    addEventListener('keydown', key, true)
    return () => removeEventListener('keydown', key, true)
  }, [])
  if (!effect || !spec) return null

  const get = (name: string, n: number) => values[`${name}${n}`]!
  const set = (changes: Values, gesture = true) => void edit({ type: 'setEffectValues', effect: id, values: changes }, gesture)
  const typeName = (n: number) => spec.params[1]!.options.find(([v]) => v === get('type', n))?.[1]
  const heightOf = (n: number) => (hasGain(get('type', n)) ? yOf(get('gain', n)) : qToY(get('q', n)))
  /** Where the pointer is on the graph, from 0 to 1. */
  const spot = (e: { clientX: number; clientY: number }) => {
    const r = graph.current!.getBoundingClientRect()
    return { x: (e.clientX - r.x) / r.width, y: (e.clientY - r.y) / r.height }
  }
  const place = (n: number, x: number, y: number): Values =>
    ({ [`freq${n}`]: hzAt(x), ...(hasGain(get('type', n)) ? { [`gain${n}`]: gainAt(y) } : { [`q${n}`]: yToQ(y) }) })
  const add = (x: number, y: number) => {
    const free = BANDS.find((n) => !get('on', n))
    if (!free) return
    set(band(free, 0, hzAt(x), gainAt(y)), false)
    setSelected(free)
  }
  const remove = (n: number) => {
    set({ [`on${n}`]: 0 }, false)
    setSelected(null)
    setListening(false)
  }
  const sharpen = (n: number, amount: number) => set({ [`q${n}`]: clamp(get('q', n) * 2 ** amount, 0.2, 12) })
  const down = (n: number, e: PointerEvent) => {
    if (e.button !== 0) return
    e.currentTarget.setPointerCapture(e.pointerId)
    // Scrolling has no end of its own, so a drag after it starts a new undo step here.
    void endGesture()
    const { x, y } = spot(e)
    drag.current = { band: n, dx: xOf(get('freq', n)) - x, dy: heightOf(n) - y }
    setSelected(n)
  }
  const move = (e: PointerEvent) => {
    const d = drag.current
    if (!d) return
    const { x, y } = spot(e)
    set(place(d.band, x + d.dx, y + d.dy))
  }
  const up = () => {
    if (drag.current) void endGesture()
    drag.current = null
  }
  const nudge = (n: number, e: KeyboardEvent) => {
    const step = e.shiftKey ? 0.002 : 0.01
    const by = ({ ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] } as Record<string, [number, number]>)[e.key]
    if (e.key === 'Delete' || e.key === 'Backspace') remove(n)
    else if (by) set(place(n, xOf(get('freq', n)) + by[0], heightOf(n) + by[1]))
    else return
    e.preventDefault()
    e.stopPropagation()
  }
  // Shelves and cuts are smoothest at the flat Q, and a notch should be narrow.
  const setType = (n: number, type: number) => set({ [`type${n}`]: type, [`q${n}`]: type === NOTCH ? 4 : type === 0 ? 0.9 : FLAT_Q }, false)
  const start = (chosen: Values) => {
    set({ ...Object.fromEntries(BANDS.map((n) => [`on${n}`, 0])), ...chosen }, false)
    setSelected(null)
  }
  const quiet = () => setListening(false)
  const active = selected !== null && get('on', selected) ? selected : null

  return (
    <section className="eq" aria-label={`${owner?.name ?? 'Master'} EQ`}>
      <header>
        <strong>{owner?.name ?? 'Master'} EQ</strong>
        <label title="Draws another track's sound over this one, to find where they get in each other's way">Compare with
          <select aria-label="Compare with" value={compared ?? ''} onChange={(e) => setOther(e.target.value ? Number(e.target.value) : null)}>
            <option value="">Nothing</option>
            {project.mixer.tracks.filter((t) => t.id !== owner?.id).map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}
          </select>
        </label>
        <Menu label="Starting points" content={STARTS.map((s) => ({ name: s.name, run: () => start(s.values) }))}>Start from…</Menu>
        <button aria-pressed={!effect.on} title="Turn the EQ off to hear the difference" onClick={() => edit({ type: 'setEffectOn', effect: id, on: !effect.on })}>{effect.on ? 'Bypass' : 'Bypassed'}</button>
        <button className="quiet" onClick={close}>Close</button>
      </header>
      <div className="graph" ref={graph} onDoubleClick={(e) => {
        const { x, y } = spot(e)
        if (!(e.target as Element).closest('.handle')) add(x, y)
      }}>
        <canvas ref={canvas} aria-hidden />
        {curve && <Curves curve={curve} selected={active} />}
        {[50, 100, 200, 500, 1000, 2000, 5000, 10000].map((hz) => <span key={hz} className="scale" style={{ left: `calc(${xOf(hz) * 100}% + 4px)`, bottom: 3 }}>{hz < 1000 ? hz : `${hz / 1000}k`}</span>)}
        {[-24, -12, 12, 24].map((db) => <span key={db} className="scale" style={{ left: 4, top: `calc(${yOf(db) * 100}% + 1px)` }}>{db > 0 ? `+${db}` : db}</span>)}
        {BANDS.filter((n) => get('on', n)).map((n) => (
          <button key={n} className="handle" aria-pressed={active === n} style={{ '--band': patternColor(n), left: `${xOf(get('freq', n)) * 100}%`, top: `${clamp(heightOf(n), 0.03, 0.97) * 100}%` } as React.CSSProperties}
            aria-label={`Band ${n}, ${typeName(n)}, ${paramText(spec.params[2]!, get('freq', n))}, ${hasGain(get('type', n)) ? paramText(spec.params[3]!, get('gain', n)) : paramText(spec.params[4]!, get('q', n))}`}
            title="Drag to move. Scroll to make it wider or narrower. Double-click to remove."
            onPointerDown={(e) => down(n, e)} onPointerMove={move} onPointerUp={up} onLostPointerCapture={up} onFocus={() => setSelected(n)}
            onKeyDown={(e) => nudge(n, e)} onKeyUp={() => void endGesture()} onDoubleClick={() => remove(n)} onWheel={(e) => sharpen(n, e.deltaY < 0 ? 0.15 : -0.15)}>{n}</button>
        ))}
        {!BANDS.some((n) => get('on', n)) && <p className="hint">Double-click to add a band.</p>}
      </div>
      <footer>
        <div className="bands" role="group" aria-label="Bands">
          {BANDS.map((n) => (
            <button key={n} className={get('on', n) ? 'used' : ''} style={{ '--band': patternColor(n) } as React.CSSProperties} aria-pressed={active === n} aria-label={get('on', n) ? `Band ${n}` : `Add band ${n}`} title={get('on', n) ? `Band ${n}` : 'Add this band'}
              onClick={() => {
                if (!get('on', n)) set({ [`on${n}`]: 1 }, false)
                setSelected(n)
              }}>{n}</button>
          ))}
        </div>
        {active === null ? <p className="hint">Drag a band. Double-click the graph to add one, or a band to remove it.</p> : <>
          <select aria-label="Band type" value={get('type', active)} onChange={(e) => setType(active, Number(e.target.value))}>
            {spec.params[1]!.options.map(([v, name]) => <option key={v} value={v}>{name}</option>)}
          </select>
          {[LOW_CUT, HIGH_CUT].includes(get('type', active)) && <select aria-label="Slope" title="How steep the cut is, per octave" value={get('slope', active)} onChange={(e) => set({ [`slope${active}`]: Number(e.target.value) }, false)}>
            {spec.params[5]!.options.map(([v, name]) => <option key={v} value={v}>{name}</option>)}
          </select>}
          {([['freq', 'Frequency'], ['gain', 'Gain'], ['q', 'Q']] as const).filter(([name]) => name !== 'gain' || hasGain(get('type', active))).map(([name, label]) => {
            const p = spec.params.find((p) => p.name === `${name}${active}`)!
            return (
              <Automatable key={p.name} target={{ type: 'effect', effect: id, kind: 'eq', name: p.name }}>
                <Knob label={label} text={paramText(p, get(name, active))} value={get(name, active)} min={p.min} max={p.max} log={p.log} reset={p.default} show={(v) => paramText(p, v)} onChange={(v) => set({ [p.name]: v })} />
              </Automatable>
            )
          })}
          <button className={listening ? 'listen on' : 'listen'} aria-pressed={listening} title="Hold to hear only the part of the sound that this band works on"
            onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); setListening(true) }} onPointerUp={quiet} onLostPointerCapture={quiet} onBlur={quiet}
            onKeyDown={(e) => { if (e.key === 'Enter') setListening(true) }} onKeyUp={quiet}>Hold to hear</button>
          <button className="quiet" aria-label="Remove band" title="Remove this band" onClick={() => remove(active)}>×</button>
        </>}
      </footer>
    </section>
  )
}
