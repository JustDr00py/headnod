import { type PointerEvent, useEffect, useLayoutEffect, useReducer, useRef, useState } from 'react'
import { Dialog } from './Safety'
import { type Editing, lasts, LENGTHS, lengthFor, PLAIN, trimmed } from './sound'
import { BAR } from './song'
import { call, type Edit, update, useStore } from './store'
import { INK } from './theme'
import { Knob } from './ui'
import { waveOf } from './waves'

export const editSound = (editing: Editing) => useStore.setState({ editing })

const BARS = [0.5, 1, 2, 4, 8]
const barText = (n: number) => (n === 0.5 ? '½ bar' : n === 1 ? '1 bar' : `${n} bars`)
const time = (s: number) => (s < 1 ? `${Math.round(s * 1000)} ms` : `${s.toFixed(2)} s`)
const signed = (v: number) => `${v < 0 ? '−' : '+'}${Math.abs(v).toFixed(1)} st`
/** How near to an end the pointer has to be to grab it, in pixels. */
const NEAR = 9

/** Cuts, stretches, tunes, turns around and fades one sound. */
export function EditSound({ hash, name, place, edit: first, bars: firstBars, tempo }: Editing & { tempo: number }) {
  const [edit, setEdit] = useState<Edit>(first)
  const [bars, setBars] = useState(firstBars)
  const [whole, setWhole] = useState(0)
  const [busy, setBusy] = useState(false)
  const [, loaded] = useReducer((n: number) => n + 1, 0)
  const canvas = useRef<HTMLCanvasElement>(null)
  const held = useRef<'from' | 'to' | null>(null)
  const close = () => {
    void call('stop_hearing')
    useStore.setState({ editing: null })
  }
  useEffect(() => void call<number>('sound_seconds', { hash }).then((s) => (s ? setWhole(s) : close())), [])

  // What lasts a number of bars keeps doing so while it is trimmed.
  const fitted = bars && whole ? lengthFor(bars, edit, whole, tempo) : null
  const now: Edit = { ...edit, length: fitted ?? edit.length }
  const change = (next: Partial<Edit>) => setEdit({ ...now, ...next })
  const length = whole ? lasts(now, whole) : 0

  // Runs after every render, because the wave may just have loaded.
  useLayoutEffect(() => {
    const c = canvas.current!
    const [w, h] = [c.clientWidth, c.clientHeight]
    c.width = w * devicePixelRatio
    c.height = h * devicePixelRatio
    const levels = waveOf(hash, loaded)
    if (!levels.length || !whole) return
    const g = c.getContext('2d')!
    g.scale(devicePixelRatio, devicePixelRatio)
    const [left, right] = [(now.from / whole) * w, ((now.to ?? whole) / whole) * w]
    // Fades belong to the result, which may be longer, or play backwards.
    const share = (fade: number) => Math.min(1, fade / length) * (right - left)
    const [rise, fall] = now.reverse ? [share(now.fade_out), share(now.fade_in)] : [share(now.fade_in), share(now.fade_out)]
    for (let px = 0; px < w; px++) {
      let level = 0
      const last = Math.min(levels.length - 1, Math.floor(((px + 1) / w) * levels.length))
      for (let k = Math.floor((px / w) * levels.length); k <= last; k++) level = Math.max(level, levels[k]!)
      const kept = px >= left && px < right
      if (kept) level *= Math.min(1, rise ? (px - left) / rise : 1, fall ? (right - px) / fall : 1)
      g.globalAlpha = kept ? 1 : 0.25
      g.fillStyle = kept ? INK.mint : INK.cream
      g.fillRect(px, (h - Math.min(1, level) * (h - 16)) / 2, 1, Math.max(1, Math.min(1, level) * (h - 16)))
    }
    g.globalAlpha = 1
    g.fillStyle = INK.cream
    for (const x of [left, right]) {
      const at = Math.max(1, Math.min(w - 1, x))
      g.fillRect(at - 1, 0, 2, h)
      g.fillRect(at - 4, h / 2 - 12, 8, 24)
    }
  })

  const at = (e: PointerEvent<HTMLCanvasElement>) => {
    const box = canvas.current!.getBoundingClientRect()
    const x = e.clientX - box.left
    const off = { from: Math.abs(x - (now.from / whole) * box.width), to: Math.abs(x - ((now.to ?? whole) / whole) * box.width) }
    const end: 'from' | 'to' = off.from <= off.to ? 'from' : 'to'
    return { time: Math.max(0, Math.min(1, x / box.width)) * whole, end: off[end] <= NEAR ? end : null }
  }
  const down = (e: PointerEvent<HTMLCanvasElement>) => {
    if (e.button !== 0 || !whole) return
    e.currentTarget.setPointerCapture(e.pointerId)
    held.current = at(e).end
  }
  const move = (e: PointerEvent<HTMLCanvasElement>) => {
    const p = at(e)
    if (held.current) setEdit(trimmed(now, held.current, p.time, whole))
    else e.currentTarget.style.cursor = p.end ? 'ew-resize' : 'default'
  }
  const hear = async () => {
    setBusy(true)
    await call('hear_edit', { hash, edit: now })
    setBusy(false)
  }
  const apply = async () => {
    setBusy(true)
    const to = 'clip' in place ? { clip: { ...place.clip, fit: fitted ? bars * BAR : null } } : place
    const view = useStore.getState().view
    await update('edit_sound', { place: to, hash, name, edit: now })
    setBusy(false)
    if (useStore.getState().view !== view) close()
  }
  return (
    <Dialog title={`Edit ${name}`} className="chop edit" onClose={close}>
      <canvas ref={canvas} role="img" aria-label={`${name}, from ${time(now.from)} to ${time(now.to ?? whole)}`} onPointerDown={down} onPointerMove={move}
        onPointerUp={() => { held.current = null }} onPointerCancel={() => { held.current = null }} />
      <p className="hint">Drag the two lines to choose the part to keep. It will last {time(length)}.</p>
      <div className="settings">
        <label title="Makes it last that long at this tempo, without changing its pitch">Lasts
          <select aria-label="Lasts" value={fitted ? bars : 0} onChange={(e) => { setEdit(now); setBars(Number(e.target.value)) }}>
            <option value={0}>Its own length</option>
            {[...new Set([...BARS, ...(firstBars ? [firstBars] : [])])].sort((a, b) => a - b).map((n) => <option key={n} value={n} disabled={!lengthFor(n, edit, whole || 1, tempo)}>{barText(n)}</option>)}
          </select>
        </label>
        <Knob label="Length" value={now.length} min={LENGTHS[0]} max={LENGTHS[1]} log reset={1} show={(v) => `${Math.round(v * 100)}%`} onChange={(v) => { setBars(0); change({ length: v }) }} />
        <Knob label="Pitch" value={now.tune} min={-24} max={24} reset={0} show={signed} onChange={(tune) => change({ tune: Math.round(tune * 10) / 10 })} />
        <Knob label="Fade in" value={now.fade_in} min={0} max={Math.max(0.1, length)} reset={0} show={time} onChange={(fade_in) => change({ fade_in })} />
        <Knob label="Fade out" value={now.fade_out} min={0} max={Math.max(0.1, length)} reset={0} show={time} onChange={(fade_out) => change({ fade_out })} />
        <label><input type="checkbox" checked={now.reverse} onChange={(e) => change({ reverse: e.target.checked })} />Reverse</label>
        <label title="How it is stretched. Only matters if the length or pitch changes.">Best for
          <select aria-label="Best for" value={now.smooth ? 'smooth' : 'beats'} onChange={(e) => change({ smooth: e.target.value === 'smooth' })}>
            <option value="beats">Drums and loops</option>
            <option value="smooth">Voices and chords</option>
          </select>
        </label>
      </div>
      <p className="hint">Length {Math.round(now.length * 100)}% · Pitch {signed(now.tune)} · Fade in {time(now.fade_in)} · Fade out {time(now.fade_out)}</p>
      <footer>
        <button className="reset" title="Back to the original" onClick={() => { setBars(0); setEdit(PLAIN) }}>Undo all changes</button>
        <button disabled={busy || !whole} onClick={hear}>Hear it</button>
        <button onClick={close}>Cancel</button>
        <button className="on" disabled={busy || !whole} onClick={apply}>Apply</button>
      </footer>
    </Dialog>
  )
}
