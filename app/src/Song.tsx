import { chop } from './Chop'
import { editSound } from './EditSound'
import { clipEdit } from './sound'
import { type KeyboardEvent, type PointerEvent, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { allTargets, targetColor, targetName, targetText } from './controls'
import { useDropZone } from './drop'
import { useActions } from './palette'
import { punchPressed, RecordBar } from './RecordBar'
import { BAR, clipAt, clipNotes, HEAD, laneHeight, loopBetween, moveClip, partAt, passLength, refit, resizeClip, RULER, speedText, takeSpans, uses, valueAt, withPoint } from './song'
import { call, type Clip, edit, type Point, type Project, STEP, update, useStore } from './store'
import { Takes } from './Takes'
import { channelColor, INK, patternColor } from './theme'
import { onTransport } from './transport'
import { Icon, Menu } from './ui'
import { waveOf } from './waves'

const GRIDS: Record<string, number> = { Bar: BAR, '1/2 bar': BAR / 2, Beat: BAR / 4, Step: STEP }
type Drag = { kind: 'move' | 'resize' | 'point'; clip: Clip; tick: number; lane: number }

export function Song({ project, pattern, bar, input, taking, punch, cycle, hear, onOpenPattern }: { onOpenPattern: (pattern: number) => void; project: Project; pattern: number; bar: () => number; input: string | null; taking: number | null; punch: [number, number] | null; cycle: [number, number] | null; hear: number | null }) {
  const { lanes, clips } = project.song
  const { tempo } = project
  const view = useRef<HTMLDivElement>(null)
  const frame = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const drag = useRef<Drag | null>(null)
  const live = useRef<Clip | null>(null)
  /** The clips under the last two clicks. */
  const pressed = useRef<(number | undefined)[]>([])
  const playhead = useRef(0)
  const [width, setWidth] = useState(0)
  const [space, setSpace] = useState(0)
  const [zoom, setZoom] = useState(0.02)
  const [grid, setGrid] = useState('Bar')
  const [chosen, setChosen] = useState<number | null>(null)
  /** A clip as it looks mid-drag, shown until the engine confirms it. */
  const [draft, setDraft] = useState<Clip | null>(null)

  const LANE = laneHeight(space, lanes.length)
  const snap = GRIDS[grid]!
  const height = RULER + lanes.length * LANE
  const shown = draft ? clips.map((c) => (c.id === draft.id ? draft : c)) : clips
  const selected = shown.find((c) => c.id === chosen)
  const end = Math.max(...shown.map((c) => c.start + c.length), 0)
  // A recording may run on well past the end.
  const extent = taking === null ? (Math.ceil(Math.max(end, cycle?.[1] ?? 0) / BAR) + 16) * BAR : 1000 * BAR
  /** Where a drag along the ruler began, and the loop it makes. */
  const ruling = useRef<number | null>(null)
  const [ruled, setRuled] = useState<[number, number] | null>(null)
  const loop = ruled ?? cycle
  /** The loop recording whose takes are listed. It is opened by hand, so selecting clips never moves the timeline. */
  const [comping, setComping] = useState<number | null>(null)
  const listed = clips.find((c) => c.id === comping && c.audio?.takes)
  const pass = useRef(1)
  const shared = selected?.pattern ? uses(clips, selected.pattern) : 0
  const named = (id?: number) => project.patterns.find((p) => p.id === id)

  /** The automation point being dragged. */
  const held = useRef<Point | null>(null)
  const valueY = (lane: number, value: number) => RULER + lane * LANE + HEAD + 8 + (1 - value) * (LANE - HEAD - 17)
  const pointAt = (c: Clip, tick: number, y: number) =>
    c.automation?.points.find((q) => Math.hypot((c.start + q.tick - tick) * zoom, valueY(c.lane, q.value) - y) < 9)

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
    if (loop) {
      const [from, to] = loop
      g.fillStyle = `${INK.mint}${ruled ? '66' : '44'}`
      g.fillRect(x(from), 0, (to - from) * zoom, RULER - 3)
      g.fillStyle = `${INK.mint}0f`
      g.fillRect(x(from), RULER, (to - from) * zoom, height)
      g.fillStyle = INK.mint
      for (const t of loop) g.fillRect(x(t) - 1, 0, 2, RULER - 3)
    }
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
      const sound = c.audio && project.channels.find((o) => o.id === c.audio!.channel)
      const left = x(c.start) + 1
      const wide = c.length * zoom - 2
      if (left > width || left + wide < 0) continue
      const top = RULER + c.lane * LANE + 2
      const color = c.automation ? targetColor(project, c.automation.target) : sound ? channelColor(sound.id) : patternColor(c.pattern ?? 0)
      let name = p?.name ?? sound?.name ?? ''
      g.save()
      g.globalAlpha = lanes[c.lane]?.muted ? 0.35 : 1
      g.beginPath()
      g.roundRect(left, top, wide, LANE - 5, 6)
      g.clip()
      g.fillStyle = INK.raised
      g.fillRect(left, top, wide, LANE)
      g.fillStyle = color
      if (!c.automation) g.fillRect(left, top, wide, HEAD)
      // Where the pattern or sample starts again.
      const again: number[] = []
      if (p) {
        const notes = clipNotes(c, p)
        const pitches = notes.map((n) => n.pitch)
        const [low, high] = [Math.min(...pitches), Math.max(...pitches)]
        for (const n of notes) {
          const y = high === low ? 0.5 : (high - n.pitch) / (high - low)
          g.fillRect(left + n.start * zoom, top + 20 + y * (LANE - 30), Math.max(1.5, n.length * zoom - 1), 2.5)
        }
        for (let t = p.steps * STEP; t < c.length; t += p.steps * STEP) again.push(t)
        if (uses(clips, p.id) > 1) name = `⧉${uses(clips, p.id)}  ${name}`
      }
      if (c.audio) {
        const wave = sound?.sample ? waveOf(sound.sample.hash, () => latest.current()) : []
        const middle = top + HEAD + (LANE - 5 - HEAD) / 2
        const pass = passLength(c.audio, tempo)
        const parts = wave.length / (pass * zoom)
        for (let px = Math.max(0, Math.floor(-left)); px < Math.min(wide, width - left); px++) {
          const part = partAt(c.audio, px / zoom, tempo)
          if (part === null) break
          let peak = 0
          for (let i = Math.floor(part * wave.length), end = i + Math.max(1, parts); i < end && i < wave.length; i++) peak = Math.max(peak, wave[i]!)
          const tall = Math.max(0.5, Math.min(1, peak) * (LANE - HEAD - 11) / 2)
          g.fillRect(left + px, middle - tall, 1, tall * 2)
        }
        const { takes } = c.audio
        if (takes && takes.count > 1) {
          for (const s of takeSpans(c, tempo)) if (s.from > 0) again.push(s.from)
          name += ` · ${takes.count} takes`
        }
        if (c.audio.fit) for (let t = pass * (1 - c.audio.offset / c.audio.seconds); t < c.length; t += pass) again.push(t)
      }
      if (c.automation) {
        const { points, target } = c.automation
        const y = (v: number) => valueY(c.lane, v)
        g.beginPath()
        g.moveTo(left, y(valueAt(points, 0)))
        for (const q of points) if (q.tick <= c.length) g.lineTo(left + q.tick * zoom, y(q.value))
        g.lineTo(left + wide, y(valueAt(points, c.length)))
        g.strokeStyle = color
        g.lineWidth = 2
        g.stroke()
        g.lineTo(left + wide, top + LANE)
        g.lineTo(left, top + LANE)
        g.save()
        g.globalAlpha *= 0.2
        g.fill()
        g.restore()
        for (const q of points) if (q.tick <= c.length) {
          g.beginPath()
          g.arc(Math.min(left + wide - 3, Math.max(left + 3, left + q.tick * zoom)), y(q.value), 3.5, 0, 7)
          g.fill()
        }
        g.fillRect(left, top, wide, HEAD)
        name = targetName(project, target)
        if (held.current && draft?.id === c.id) name += `: ${targetText(target, held.current.value)}`
      }
      g.fillStyle = '#12171b99'
      for (const t of again) g.fillRect(left + t * zoom, top, 1.5, LANE)
      g.fillStyle = INK.base
      g.fillText(name, left + 6, top + 12)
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
    if (taking !== null) {
      const [from, to] = punch ?? [taking, Infinity]
      g.globalAlpha = 0.25
      g.fillRect(x(from), 0, Math.max(0, Math.min(to, playhead.current) - from) * zoom, height)
      g.globalAlpha = 1
      if (punch) {
        g.fillRect(x(from) - 1, 0, 2, height)
        g.fillRect(x(to) - 1, 0, 2, height)
        g.fillText(playhead.current < from ? 'Get ready' : 'Recording', x(from) + 6, height - 10)
      } else if (cycle) g.fillText(`Take ${pass.current}`, x(taking) + 6, RULER + 14)
    }
    g.fillRect(x(playhead.current), 0, 2, height)
  }
  const latest = useRef(draw)
  latest.current = draw

  useLayoutEffect(() => {
    const watch = new ResizeObserver(() => {
      setWidth(view.current?.clientWidth ?? 0)
      setSpace(frame.current?.clientHeight ?? 0)
    })
    watch.observe(view.current!)
    watch.observe(frame.current!)
    return () => watch.disconnect()
  }, [])
  useLayoutEffect(() => {
    canvas.current!.width = width * devicePixelRatio
    canvas.current!.height = height * devicePixelRatio
  }, [width, height])
  useLayoutEffect(() => draw())
  const follow = useRef(() => {})
  follow.current = () => {
    const v = view.current!
    const x = playhead.current * zoom - v.scrollLeft
    if (x < 0 || x > v.clientWidth - 40) v.scrollLeft = Math.max(0, playhead.current * zoom - v.clientWidth / 8)
  }
  const recording = useRef(false)
  recording.current = taking !== null
  useEffect(() => onTransport((t) => {
    if (!t.song || t.position === playhead.current) return
    if (recording.current && t.position < playhead.current) pass.current++
    playhead.current = t.position
    // Keep a recording in sight, and show a place that was jumped to.
    if (recording.current || (!t.playing && t.position > 0)) follow.current()
    latest.current()
  }), [])

  // Selects a new recording, and lists its takes if it has several.
  const before = useRef({ taking, last: 0 })
  useEffect(() => {
    const newest = clips.reduce<Clip | undefined>((a, c) => (c.audio && c.id > (a?.id ?? before.current.last) ? c : a), undefined)
    if (before.current.taking !== null && taking === null && newest) {
      setChosen(newest.id)
      if ((newest.audio?.takes?.count ?? 1) > 1) setComping(newest.id)
    }
    if (before.current.taking === null && taking !== null) pass.current = 1
    before.current = { taking, last: taking === null ? 0 : Math.max(0, ...clips.map((c) => c.id)) }
  }, [taking, clips])

  const point = (e: { clientX: number; clientY: number }) => {
    const box = canvas.current!.getBoundingClientRect()
    const y = e.clientY - box.top
    const lane = Math.floor((y - RULER) / LANE)
    return { tick: Math.max(0, (e.clientX - box.left + view.current!.scrollLeft) / zoom), lane, y, ruler: y < RULER, head: y < RULER + lane * LANE + HEAD }
  }
  useDropZone(view, {
    over: (clientX, clientY) => {
      const p = point({ clientX, clientY })
      return lanes[p.lane] ? `Add to ${lanes[p.lane]!.name}, bar ${Math.floor(Math.floor(p.tick / snap) * snap / BAR) + 1}` : ''
    },
    leave: () => {},
    // Several files go on lanes below each other, so that they start together.
    drop: async (paths, clientX, clientY) => {
      const p = point({ clientX, clientY })
      if (!lanes[p.lane]) return
      for (const [i, path] of paths.entries()) await update('add_audio', { path, lane: p.lane + i < lanes.length ? p.lane + i : null, start: Math.floor(p.tick / snap) * snap })
    },
  })
  const atEdge = (c: Clip, tick: number) => (c.start + c.length - tick) * zoom < Math.min(8, (c.length * zoom) / 3)

  /** Puts the held point where the pointer is. */
  const place = (c: Clip, p: { tick: number; y: number }): Clip => {
    const value = Math.max(0, Math.min(1, 1 - (p.y - valueY(c.lane, 1)) / (LANE - HEAD - 17)))
    // Points stick to the clip's end, so a fade can finish exactly there.
    const tick = Math.max(0, Math.min(c.length, Math.round((p.tick - c.start) / STEP) * STEP))
    held.current = { tick, value }
    return { ...c, automation: { ...c.automation!, points: withPoint(c.automation!.points, held.current) } }
  }

  const down = async (e: PointerEvent<HTMLCanvasElement>) => {
    view.current!.focus({ preventScroll: true })
    if (drag.current || (e.button !== 0 && e.button !== 2)) return
    const p = point(e)
    if (p.ruler) {
      if (e.button !== 0) return
      e.currentTarget.setPointerCapture(e.pointerId)
      ruling.current = p.tick
      return void call('seek', { tick: Math.floor(p.tick / snap) * snap })
    }
    const hit = clipAt(shown, p.tick, p.lane)
    pressed.current = [pressed.current[1], hit?.id]
    const inside = hit?.automation && !p.head
    if (inside && e.button === 2) {
      const gone = pointAt(hit, p.tick, p.y)
      const points = hit.automation!.points.filter((q) => q !== gone)
      if (gone && points.length) void edit({ type: 'setClip', clip: { ...hit, automation: { ...hit.automation!, points } } })
      return
    }
    if (e.button === 2) return void (hit && remove(hit.id))
    if (inside) {
      e.currentTarget.setPointerCapture(e.pointerId)
      setChosen(hit.id)
      const old = pointAt(hit, p.tick, p.y)
      const rest = { ...hit, automation: { ...hit.automation!, points: hit.automation!.points.filter((q) => q !== old) } }
      drag.current = { kind: 'point', clip: rest, tick: p.tick, lane: p.lane }
      live.current = place(rest, p)
      return setDraft(live.current)
    }
    if (hit?.audio && e.ctrlKey) return void split(hit, Math.round(p.tick / snap) * snap)
    if (hit) {
      e.currentTarget.setPointerCapture(e.pointerId)
      setChosen(hit.id)
      if (hit.pattern) void update('select_pattern', { pattern: hit.pattern })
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
    if (drag.current || ruling.current !== null) return e.buttons === 0 ? up() : track(e)
    const p = point(e)
    const hit = p.ruler ? undefined : clipAt(shown, p.tick, p.lane)
    e.currentTarget.style.cursor = hit?.automation && !p.head ? 'crosshair' : hit ? (atEdge(hit, p.tick) ? 'ew-resize' : 'grab') : p.ruler ? 'pointer' : 'copy'
  }
  const track = (e: PointerEvent) => {
    if (ruling.current !== null) {
      const { tick } = point(e)
      if (ruled || Math.abs(tick - ruling.current) * zoom > 5) setRuled(loopBetween(ruling.current, tick, snap))
      return
    }
    const d = drag.current
    if (!d) return
    const p = point(e)
    if (d.kind === 'point') {
      live.current = place(d.clip, p)
      return setDraft(live.current)
    }
    const ticks = Math.round((p.tick - d.tick) / snap) * snap
    const next = d.kind === 'move' ? moveClip(d.clip, ticks, p.lane - d.lane, lanes.length) : resizeClip(d.clip, ticks, snap)
    live.current = next
    setDraft(next)
  }
  const setLoop = (range: [number, number] | null) => update('set_loop', { range })
  const up = () => {
    if (ruling.current !== null) {
      ruling.current = null
      if (ruled) void setLoop(ruled).then(() => setRuled(null))
      return
    }
    const d = drag.current
    const next = live.current
    drag.current = null
    live.current = null
    held.current = null
    if (!d || !next) return
    const changed = d.kind === 'point' || next.start !== d.clip.start || next.lane !== d.clip.lane || next.length !== d.clip.length
    const done = () => setDraft((c) => (c === next ? null : c))
    if (changed) void edit({ type: 'setClip', clip: next }).then(done)
    else done()
  }

  /** Opens the clip's pattern. The first of two clicks on an empty place adds a clip, which is not meant to open. */
  const open = () => {
    const [first, second] = pressed.current
    const hit = first === second && clips.find((c) => c.id === second)
    if (hit && hit.pattern) onOpenPattern(hit.pattern)
  }

  const remove = (clip: number) => void edit({ type: 'removeClip', clip })
  const repeat = (c: Clip) => void edit({ type: 'repeatClip', clip: c.id })
  const split = (c: Clip, at: number) => {
    if (at < c.start + STEP || at > c.start + c.length - STEP) useStore.setState({ error: 'To split a clip, click the bar numbers above it to put the playhead inside it, or Ctrl+click where you want the cut.' })
    else void edit({ type: 'splitClip', clip: c.id, at })
  }
  /** Loops the selected clip, or else four bars from the playhead. */
  const toggleLoop = () => {
    if (cycle) return void setLoop(null)
    void setLoop(selected ? loopBetween(selected.start, selected.start + selected.length, BAR) : [bar(), bar() + 4 * BAR])
  }
  const onKey = (e: KeyboardEvent) => {
    if (!selected) return
    if (e.key === 'Delete' || e.key === 'Backspace') remove(selected.id)
    else if (e.ctrlKey && e.key.toLowerCase() === 'd') repeat(selected)
    else return
    e.preventDefault()
  }

  useActions('Clip', [
    { name: cycle ? 'Turn off loop' : selected ? 'Loop the selected clip' : 'Loop four bars', run: toggleLoop },
    ...((selected?.audio?.takes?.count ?? 1) > 1 ? [{ name: 'Choose takes', run: () => setComping(selected!.id) }] : []),
    ...(selected ? [
      { name: 'Repeat clip', keys: 'Ctrl D', run: () => repeat(selected) },
      { name: 'Remove clip', keys: 'Delete', run: () => remove(selected.id) },
    ] : []),
    ...(selected?.audio ? [{ name: 'Split clip at the playhead', run: () => split(selected, Math.round(playhead.current / STEP) * STEP) }] : []),
    ...(selected?.audio && !selected.audio.fit && taking === null ? [{ name: 'Re-record the looped part of the clip', run: () => punchPressed(selected) }] : []),
    ...(selected?.pattern ? [{ name: 'Edit clip notes', run: () => void update('edit_pattern', { pattern: selected.pattern }) }] : []),
    ...(selected && shared > 1 ? [{ name: 'Make clip unique', run: () => void edit({ type: 'makeUnique', clip: selected.id }) }] : []),
    ...Object.keys(GRIDS).filter((n) => n !== grid).map((n) => ({ name: `Snap clips to: ${n}`, run: () => setGrid(n) })),
  ])

  const sound = selected?.audio && project.channels.find((c) => c.id === selected.audio!.channel)
  return (
    <section className="song" aria-label="Song">
      <div className="tools">
        <label>Snap<select value={grid} onChange={(e) => setGrid(e.target.value)}>{Object.keys(GRIDS).map((n) => <option key={n}>{n}</option>)}</select></label>
        <label>Zoom<input type="range" aria-label="Zoom" min={0.006} max={0.12} step={0.002} value={zoom} onChange={(e) => setZoom(Number(e.target.value))} /></label>
        <button onClick={() => edit({ type: 'addLane' })}>+ Lane</button>
        <Menu label="Add automation" content={allTargets(project).map((target) => ({
          name: targetName(project, target), run: () => edit({ type: 'addAutomation', target, lane: null, start: bar(), length: 4 * BAR }),
        }))}><Icon name="plus" />Automation</Menu>
        <button className={cycle ? 'loop on' : 'loop'} aria-pressed={!!cycle} disabled={taking !== null} onClick={toggleLoop}
          title="Repeats part of the song. Drag along the bar numbers to choose which. Recording over a loop keeps every pass as a take.">Loop</button>
        <RecordBar input={input} taking={taking !== null} hear={hear} tracks={project.mixer.tracks} />
      </div>
      {/* Always present, so selecting a clip cannot shift the timeline during a drag. */}
      <div className="clipTools">
        {!selected && <span className="hint">Select a clip to edit, repeat or remove it.</span>}
        {selected && <>
          {selected.pattern && <button onClick={() => update('edit_pattern', { pattern: selected.pattern })}>Edit notes</button>}
          {(selected.audio?.takes?.count ?? 1) > 1 && <button className="on" onClick={() => setComping(comping === selected.id ? null : selected.id)}>{comping === selected.id ? 'Close takes' : 'Choose takes'}</button>}
          {selected.audio && !selected.audio.takes && <select aria-label="Fit" title="Speeds the sound up or slows it down to last this long, as a sampler does" value={selected.audio.fit ?? ''}
            onChange={(e) => edit({ type: 'setClip', clip: refit(selected, e.target.value ? Number(e.target.value) : null, tempo) })}>
            <option value="">Original speed</option>
            {[...new Set([BAR / 2, BAR, 2 * BAR, 4 * BAR, 8 * BAR, 16 * BAR, ...(selected.audio.fit ? [selected.audio.fit] : [])])].sort((a, b) => a - b)
              .map((t) => <option key={t} value={t}>Fit to {t === BAR / 2 ? '½ bar' : t === BAR ? '1 bar' : `${t / BAR} bars`}</option>)}
          </select>}
          {selected.audio && <button title="Cut at the playhead (or Ctrl+click the clip)" onClick={() => split(selected, Math.round(playhead.current / STEP) * STEP)}>Split</button>}
          {sound?.sample && !selected.audio!.takes && <button title="Trim it, or change its length, pitch or direction" onClick={() => editSound(clipEdit(selected, sound.sample!, tempo))}>Edit…</button>}
          {sound?.sample && <button title="Cut it into pieces to play from the pads" onClick={() => chop({ ...sound.sample!, channel: null })}>Chop…</button>}
          {selected.audio && !selected.audio.fit && <button className="again" disabled={taking !== null} onClick={() => punchPressed(selected)}
            title="Records the looped part of this clip again. It plays from a bar before and stops by itself, and the old version is kept as a take.">Re-record part</button>}
          <button title="Repeat straight after (Ctrl+D)" onClick={() => repeat(selected)}>Repeat clip</button>
          <button onClick={() => remove(selected.id)}>Remove clip</button>
          {selected.audio && <span className="hint">{speedText(selected.audio, tempo)}</span>}
          {selected.automation && <span className="hint">Click the line to add a point, drag to shape it, right-click a point to delete it.</span>}
          {selected.pattern && (shared > 1 ? <>
            <button className="on" onClick={() => edit({ type: 'makeUnique', clip: selected.id })}>Make unique</button>
            <span className="linked">⧉ {shared} clips share these notes. Editing one changes them all.</span>
          </> : <span className="hint">Only this clip uses these notes.</span>)}
        </>}
      </div>
      <div className="arrange" ref={frame}>
        <div className="lanes" style={{ paddingTop: RULER }}>
          {lanes.map((l, i) => (
            <div key={i} className={l.muted ? 'muted' : ''} style={{ height: LANE }}>
              <button className="lamp" aria-pressed={!l.muted} aria-label={`${l.muted ? 'Unmute' : 'Mute'} ${l.name}`}
                onClick={() => edit({ type: 'setLaneMuted', lane: i, muted: !l.muted })} />
              {l.name}
            </div>
          ))}
        </div>
        <div className="timeline" ref={view} tabIndex={0} aria-label="Song timeline" data-zoom={zoom} data-lane={LANE} onScroll={draw} onKeyDown={onKey}>
          <canvas ref={canvas} style={{ width, height }} onPointerDown={down} onDoubleClick={open} onPointerMove={move} onPointerCancel={up}
            onPointerUp={(e) => { track(e); up() }} onLostPointerCapture={up} onContextMenu={(e) => e.preventDefault()} />
          <div style={{ width: extent * zoom, height: 1 }} />
        </div>
      </div>
      {listed && <Takes key={listed.id} project={project} clip={listed} onClose={() => setComping(null)} />}
      <p className="hint">Click a lane to place the chosen pattern · drag to move · drag the right edge to loop · right-click to remove · click bar numbers to jump, or drag along them to loop · Ctrl+click audio to split it</p>
    </section>
  )
}
