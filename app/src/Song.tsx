import { type KeyboardEvent, type PointerEvent, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { BAR, clipAt, clipNotes, LANE, moveClip, resizeClip, RULER, uses } from './song'
import { call, type Clip, edit, type Project, STEP, update } from './store'
import { INK, patternColor } from './theme'
import { onTransport } from './transport'

const GRIDS: Record<string, number> = { Bar: BAR, '1/2 bar': BAR / 2, Beat: BAR / 4, Step: STEP }
type Drag = { kind: 'move' | 'resize'; clip: Clip; tick: number; lane: number }

export function Song({ project, pattern }: { project: Project; pattern: number }) {
  const { lanes, clips } = project.song
  const view = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const drag = useRef<Drag | null>(null)
  const live = useRef<Clip | null>(null)
  const playhead = useRef(0)
  const [width, setWidth] = useState(0)
  const [zoom, setZoom] = useState(0.02)
  const [grid, setGrid] = useState('Bar')
  const [chosen, setChosen] = useState<number | null>(null)
  /** A clip as it looks mid-drag, shown until the engine confirms it. */
  const [draft, setDraft] = useState<Clip | null>(null)

  const snap = GRIDS[grid]!
  const height = RULER + lanes.length * LANE
  const shown = draft ? clips.map((c) => (c.id === draft.id ? draft : c)) : clips
  const selected = shown.find((c) => c.id === chosen)
  const end = Math.max(...shown.map((c) => c.start + c.length), 0)
  const extent = (Math.ceil(end / BAR) + 16) * BAR
  const shared = selected ? uses(clips, selected.pattern) : 0
  const named = (id: number) => project.patterns.find((p) => p.id === id)

  const draw = () => {
    const g = canvas.current?.getContext('2d')
    const v = view.current
    if (!g || !v) return
    const x = (tick: number) => tick * zoom - v.scrollLeft
    g.setTransform(devicePixelRatio, 0, 0, devicePixelRatio, 0, 0)
    g.fillStyle = INK.base
    g.fillRect(0, 0, width, height)
    lanes.forEach((_, i) => {
      g.fillStyle = i % 2 ? INK.well : '#1b2228'
      g.fillRect(0, RULER + i * LANE, width, LANE - 1)
    })
    g.font = '11px system-ui'
    // Label every bar, or every fourth when they are narrow.
    const every = BAR * zoom < 34 ? 4 : 1
    for (let bar = Math.floor(v.scrollLeft / zoom / BAR); x(bar * BAR) < width; bar++) {
      g.fillStyle = bar % 4 ? '#28333b' : '#3a4954'
      g.fillRect(x(bar * BAR), 0, 1, height)
      if (bar % every) continue
      g.fillStyle = INK.soft
      g.fillText(String(bar + 1), x(bar * BAR) + 5, 16)
    }
    for (const c of shown) {
      const p = named(c.pattern)
      const left = x(c.start) + 1
      const wide = c.length * zoom - 2
      if (!p || left > width || left + wide < 0) continue
      const top = RULER + c.lane * LANE + 2
      g.save()
      g.globalAlpha = lanes[c.lane]?.muted ? 0.35 : 1
      g.beginPath()
      g.roundRect(left, top, wide, LANE - 5, 6)
      g.clip()
      g.fillStyle = INK.raised
      g.fillRect(left, top, wide, LANE)
      g.fillStyle = patternColor(c.pattern)
      g.fillRect(left, top, wide, 16)
      const notes = clipNotes(c, p)
      const pitches = notes.map((n) => n.pitch)
      const [low, high] = [Math.min(...pitches), Math.max(...pitches)]
      for (const n of notes) {
        const y = high === low ? 0.5 : (high - n.pitch) / (high - low)
        g.fillRect(left + n.start * zoom, top + 20 + y * (LANE - 30), Math.max(1.5, n.length * zoom - 1), 2.5)
      }
      // Show where the pattern starts again.
      g.fillStyle = '#12171b99'
      for (let t = p.steps * STEP; t < c.length; t += p.steps * STEP) g.fillRect(left + t * zoom, top, 1.5, LANE)
      g.fillStyle = INK.base
      const count = uses(clips, c.pattern)
      g.fillText(count > 1 ? `⧉${count}  ${p.name}` : p.name, left + 6, top + 12)
      g.restore()
      if (c.id === chosen) {
        g.strokeStyle = INK.cream
        g.lineWidth = 2
        g.beginPath()
        g.roundRect(left, top, wide, LANE - 5, 6)
        g.stroke()
      }
    }
    g.fillStyle = INK.coral
    g.fillRect(x(playhead.current), 0, 2, height)
  }
  const latest = useRef(draw)
  latest.current = draw

  useLayoutEffect(() => {
    const watch = new ResizeObserver(() => setWidth(view.current?.clientWidth ?? 0))
    watch.observe(view.current!)
    return () => watch.disconnect()
  }, [])
  useLayoutEffect(() => {
    canvas.current!.width = width * devicePixelRatio
    canvas.current!.height = height * devicePixelRatio
  }, [width, height])
  useLayoutEffect(() => draw())
  useEffect(() => onTransport((t) => {
    if (!t.song || t.position === playhead.current) return
    playhead.current = t.position
    latest.current()
  }), [])

  const point = (e: PointerEvent) => {
    const box = canvas.current!.getBoundingClientRect()
    const y = e.clientY - box.top - RULER
    return { tick: Math.max(0, (e.clientX - box.left + view.current!.scrollLeft) / zoom), lane: Math.floor(y / LANE), ruler: y < 0 }
  }
  const atEdge = (c: Clip, tick: number) => (c.start + c.length - tick) * zoom < Math.min(8, (c.length * zoom) / 3)

  const down = async (e: PointerEvent<HTMLCanvasElement>) => {
    view.current!.focus({ preventScroll: true })
    if (drag.current || (e.button !== 0 && e.button !== 2)) return
    const p = point(e)
    if (p.ruler) return void call('seek', { tick: Math.floor(p.tick / snap) * snap })
    const hit = clipAt(shown, p.tick, p.lane)
    if (e.button === 2) return void (hit && remove(hit.id))
    if (hit) {
      e.currentTarget.setPointerCapture(e.pointerId)
      setChosen(hit.id)
      void update('select_pattern', { pattern: hit.pattern })
      drag.current = { kind: atEdge(hit, p.tick) ? 'resize' : 'move', clip: hit, tick: p.tick, lane: p.lane }
      return
    }
    const source = named(pattern)
    if (!source || p.lane >= lanes.length) return
    setChosen(null)
    const start = Math.floor(p.tick / snap) * snap
    void edit({ type: 'addClip', lane: p.lane, pattern, start, length: source.steps * STEP })
  }
  const move = (e: PointerEvent<HTMLCanvasElement>) => {
    if (drag.current) return e.buttons === 0 ? up() : track(e)
    const p = point(e)
    const hit = p.ruler ? undefined : clipAt(shown, p.tick, p.lane)
    e.currentTarget.style.cursor = hit ? (atEdge(hit, p.tick) ? 'ew-resize' : 'grab') : p.ruler ? 'pointer' : 'copy'
  }
  const track = (e: PointerEvent) => {
    const d = drag.current
    if (!d) return
    const p = point(e)
    const ticks = Math.round((p.tick - d.tick) / snap) * snap
    const next = d.kind === 'move' ? moveClip(d.clip, ticks, p.lane - d.lane, lanes.length) : resizeClip(d.clip, ticks, snap)
    live.current = next
    setDraft(next)
  }
  const up = () => {
    const d = drag.current
    const next = live.current
    drag.current = null
    live.current = null
    if (!d || !next) return
    const changed = next.start !== d.clip.start || next.lane !== d.clip.lane || next.length !== d.clip.length
    const done = () => setDraft((c) => (c === next ? null : c))
    if (changed) void edit({ type: 'setClip', clip: next }).then(done)
    else done()
  }

  const remove = (clip: number) => void edit({ type: 'removeClip', clip })
  const repeat = (c: Clip) => void edit({ type: 'addClip', lane: c.lane, pattern: c.pattern, start: c.start + c.length, length: c.length })
  const onKey = (e: KeyboardEvent) => {
    if (!selected) return
    if (e.key === 'Delete' || e.key === 'Backspace') remove(selected.id)
    else if (e.ctrlKey && e.key.toLowerCase() === 'd') repeat(selected)
    else return
    e.preventDefault()
  }

  return (
    <section className="song" aria-label="Song">
      <div className="tools">
        <label>Snap<select value={grid} onChange={(e) => setGrid(e.target.value)}>{Object.keys(GRIDS).map((n) => <option key={n}>{n}</option>)}</select></label>
        <label>Zoom<input type="range" aria-label="Zoom" min={0.006} max={0.12} step={0.002} value={zoom} onChange={(e) => setZoom(Number(e.target.value))} /></label>
        <button onClick={() => edit({ type: 'addLane' })}>+ Lane</button>
      </div>
      {/* Always present, so selecting a clip cannot shift the timeline during a drag. */}
      <div className="clipTools">
        {!selected && <span className="hint">Select a clip to edit, repeat or remove it.</span>}
        {selected && <>
          <button onClick={() => update('edit_pattern', { pattern: selected.pattern })}>Edit notes</button>
          <button title="Repeat straight after (Ctrl+D)" onClick={() => repeat(selected)}>Repeat clip</button>
          <button onClick={() => remove(selected.id)}>Remove clip</button>
          {shared > 1 ? <>
            <button className="on" onClick={() => edit({ type: 'makeUnique', clip: selected.id })}>Make unique</button>
            <span className="linked">⧉ {shared} clips share these notes. Editing one changes them all.</span>
          </> : <span className="hint">Only this clip uses these notes.</span>}
        </>}
      </div>
      <div className="arrange">
        <div className="lanes" style={{ paddingTop: RULER }}>
          {lanes.map((l, i) => (
            <div key={i} className={l.muted ? 'muted' : ''} style={{ height: LANE }}>
              <button className="lamp" aria-pressed={!l.muted} aria-label={`${l.muted ? 'Unmute' : 'Mute'} ${l.name}`}
                onClick={() => edit({ type: 'setLaneMuted', lane: i, muted: !l.muted })} />
              {l.name}
            </div>
          ))}
        </div>
        <div className="timeline" ref={view} tabIndex={0} aria-label="Song timeline" data-zoom={zoom} onScroll={draw} onKeyDown={onKey}>
          <canvas ref={canvas} style={{ width, height }} onPointerDown={down} onPointerMove={move} onPointerCancel={up}
            onPointerUp={(e) => { track(e); up() }} onLostPointerCapture={up} onContextMenu={(e) => e.preventDefault()} />
          <div style={{ width: extent * zoom, height: 1 }} />
        </div>
      </div>
      <p className="hint">Click a lane to place the chosen pattern · drag to move · drag the right edge to loop · right-click to remove · click bar numbers to jump</p>
    </section>
  )
}
