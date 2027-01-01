import { type PointerEvent, useEffect, useLayoutEffect, useReducer, useRef, useState } from 'react'
import { atHits, barsOf, evenly, type Hit, MOST, moved, usual, withCut } from './chop'
import { padBanks } from './PadPanel'
import { Dialog } from './Safety'
import { call, togglePanel, update, useStore, type View } from './store'
import { channelColor, INK } from './theme'
import { waveOf, waveSeconds } from './waves'

/** A sound to chop, and the row it plays on, if it is in the beat. */
export interface Chopping { hash: string; name: string; channel: number | null }
export const chop = (chopping: Chopping) => useStore.setState({ chopping })

/** How near to a cut the pointer has to be to grab it, in pixels. */
const NEAR = 6

/** Cuts a loop into pieces that each get a row and a pad. */
export function Chop({ hash, name, channel, view }: Chopping & { view: View }) {
  const pattern = view.project.patterns.find((p) => p.id === view.pattern)
  const [found, setFound] = useState<{ seconds: number; hits: Hit[] } | null>(null)
  const [even, setEven] = useState(false)
  const [count, setCount] = useState(16)
  const [cuts, setCuts] = useState<number[]>([0])
  const [bars, setBars] = useState(0)
  const [follow, setFollow] = useState(true)
  const [, loaded] = useReducer((n: number) => n + 1, 0)
  const canvas = useRef<HTMLCanvasElement>(null)
  const held = useRef<number | null>(null)
  const seconds = found?.seconds ?? 0
  const close = () => useStore.setState({ chopping: null })

  useEffect(() => {
    void call<{ seconds: number; hits: Hit[] }>('find_hits', { hash }).then((f) => {
      if (!f) return close()
      const pieces = usual(f.hits)
      setFound(f)
      setCount(pieces)
      setCuts(atHits(f.hits, pieces, f.seconds))
      setBars(barsOf(f.seconds, view.project.tempo))
    })
  }, [])
  const cut = (evenly_: boolean, pieces: number) => {
    setEven(evenly_)
    setCount(pieces)
    if (found) setCuts(evenly_ ? evenly(pieces, seconds) : atHits(found.hits, pieces, seconds))
  }

  // Runs after every render, because the wave may just have loaded.
  useLayoutEffect(() => {
    const c = canvas.current!
    const [w, h] = [c.clientWidth, c.clientHeight]
    c.width = w * devicePixelRatio
    c.height = h * devicePixelRatio
    const levels = waveOf(hash, loaded)
    if (!levels.length || !seconds) return
    const g = c.getContext('2d')!
    g.scale(devicePixelRatio, devicePixelRatio)
    const x = (time: number) => (time / seconds) * w
    const perLevel = waveSeconds(hash) / levels.length
    cuts.forEach((from, i) => {
      const [left, right] = [x(from), x(cuts[i + 1] ?? seconds)]
      g.fillStyle = channelColor(i * 2)
      g.globalAlpha = 0.1
      g.fillRect(left, 0, right - left, h)
      g.globalAlpha = 1
      for (let px = Math.floor(left); px < right; px++) {
        let level = 0
        const last = Math.min(levels.length - 1, Math.floor(((px + 1) / w) * (seconds / perLevel)))
        for (let k = Math.floor((px / w) * (seconds / perLevel)); k <= last; k++) level = Math.max(level, levels[k]!)
        g.fillRect(px, (h - level * (h - 20)) / 2 + 6, 1, Math.max(1, level * (h - 20)))
      }
      g.fillStyle = INK.cream
      if (i) g.fillRect(left - 0.5, 0, 1.5, h)
      if (right - left > 16) {
        g.font = '10px Inter, system-ui, sans-serif'
        g.fillText(String(i + 1), left + 5, 12)
      }
    })
  })

  const timeAt = (e: { clientX: number }) => {
    const box = canvas.current!.getBoundingClientRect()
    return Math.max(0, Math.min(seconds, ((e.clientX - box.left) / box.width) * seconds))
  }
  /** The cut under the pointer. The first one stays at the start. */
  const cutAt = (time: number) => {
    const near = (NEAR / canvas.current!.clientWidth) * seconds
    const i = cuts.findIndex((c, k) => k > 0 && Math.abs(c - time) <= near)
    return i < 0 ? null : i
  }
  const hear = (i: number) => void call('hear_piece', { hash, from: cuts[i], to: cuts[i + 1] ?? seconds })
  const remove = (i: number) => setCuts(cuts.filter((_, k) => k !== i))
  const down = (e: PointerEvent<HTMLCanvasElement>) => {
    const time = timeAt(e)
    const near = cutAt(time)
    if (e.button === 2 && near !== null) return remove(near)
    if (e.button !== 0) return
    e.currentTarget.setPointerCapture(e.pointerId)
    held.current = near
    if (near === null) hear(cuts.findLastIndex((c) => c <= time))
  }
  const move = (e: PointerEvent<HTMLCanvasElement>) => {
    const time = timeAt(e)
    if (held.current !== null) setCuts(moved(cuts, held.current, time, seconds))
    else e.currentTarget.style.cursor = cutAt(time) === null ? 'pointer' : 'ew-resize'
  }
  const up = () => {
    if (held.current !== null) hear(held.current)
    held.current = null
  }

  const make = async () => {
    const before = new Set(view.project.channels.map((c) => c.id))
    await update('chop', { hash, name, cuts, bars: bars || null, mute: channel, follow })
    const rows = useStore.getState().view?.project.channels.filter((c) => !c.timeline) ?? []
    const first = rows.find((c) => !before.has(c.id))
    if (!first) return
    close()
    useStore.setState({ bank: padBanks(rows).findIndex((b) => b.rows.includes(first)) })
    if (!useStore.getState().panels.pads) togglePanel('pads')
    if (view.song) await update('set_song', { song: false })
  }
  return (
    <Dialog title={`Chop ${name}`} className="chop" onClose={close}>
      <canvas ref={canvas} role="img" aria-label={`${name}, cut into ${cuts.length} pieces`} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={() => { held.current = null }}
        onDoubleClick={(e) => cutAt(timeAt(e)) === null && setCuts(withCut(cuts, timeAt(e), seconds))} onContextMenu={(e) => e.preventDefault()} />
      <p className="hint">Click a piece to hear it. Drag a line to move it, double-click to add one, and right-click one to remove it.</p>
      <div className="settings">
        <label>Cut<select value={even ? 'even' : 'hits'} onChange={(e) => cut(e.target.value === 'even', count)}>
          <option value="hits">At the hits</option>
          <option value="even">Into equal parts</option>
        </select></label>
        <label>Pieces<input type="range" aria-label="Pieces" min={2} max={MOST} value={count} onChange={(e) => cut(even, Number(e.target.value))} /><output>{cuts.length}</output></label>
        {pattern && <label title="Places the pieces so that the loop plays as before. Then move them around.">Place in {pattern.name}<select value={bars} onChange={(e) => setBars(Number(e.target.value))}>
          <option value={0}>No</option>
          {[1, 2, 4].map((n) => <option key={n} value={n}>As {n} bar{n > 1 && 's'}</option>)}
        </select></label>}
        {bars > 0 && <label title="Stretches the pieces to fit the tempo, now and whenever it changes. Without this they keep their own speed."><input type="checkbox" checked={follow} onChange={(e) => setFollow(e.target.checked)} />Follow the tempo</label>}
      </div>
      <footer>
        <button onClick={close}>Cancel</button>
        <button className="on" disabled={!found} onClick={make}>Make {cuts.length} pieces</button>
      </footer>
    </Dialog>
  )
}
