import { ExternalPanel } from './ExternalPanel'
import { type KeyboardEvent, type PointerEvent, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { useActions } from './palette'
import { type Edit, type Keys, keyOf, move, NOTE_NAMES, noteAt, pitchName, quantize, remove, repeat, resize, SCALES, setVelocity, STAMPS, stamp } from './roll'
import { call, type Channel, edit, type Note, type Pattern, STEP } from './store'
import { InstrumentPanel } from './InstrumentPanel'
import { PluginStrip } from './PluginPanel'
import { SynthPanel } from './SynthPanel'
import { channelColor, INK } from './theme'
import { onTransport } from './transport'

const KEYS = 58
const ROW = 16
const LANE = 76
const EDGE = 7
const GRIDS: Record<string, number> = { '1 beat': 960, '1/2 beat': 480, Step: 240, '1/2 step': 120, Triplet: 320, 'Small triplet': 160, Off: 1 }

type Drag =
  | { kind: 'move' | 'resize'; notes: Note[]; keys: Keys; tick: number; pitch: number; heard: number }
  | { kind: 'box'; keys: Keys; tick: number; pitch: number; toTick: number; toPitch: number }
  | { kind: 'velocity'; notes: Note[]; keys: Keys }
  | { kind: 'keys'; pitch: number }

export function Roll({ channels, channel, pattern, onChannel, onClose }: {
  channels: Channel[]; channel: Channel; pattern: Pattern; onChannel: (id: number) => void; onClose: () => void
}) {
  const view = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const drag = useRef<Drag | null>(null)
  /** The result of the drag so far. React state may lag behind the pointer. */
  const live = useRef<Edit | null>(null)
  const playhead = useRef<number | null>(null)
  const [size, setSize] = useState({ width: 0, height: 0 })
  const [zoom, setZoom] = useState(0.14)
  const [grid, setGrid] = useState('Step')
  const [root, setRoot] = useState(0)
  const [scale, setScale] = useState('Minor')
  const [shape, setShape] = useState('Single note')
  const [ghosts, setGhosts] = useState(true)
  const [keys, setKeys] = useState<Keys>(new Set())
  /** What an edit in progress looks like, shown until the engine confirms it. */
  const [draft, setDraft] = useState<Note[] | null>(null)
  const [last, setLast] = useState({ length: STEP, velocity: 0.8 })

  const length = pattern.steps * STEP
  const notes = draft ?? pattern.notes[channel.id] ?? []
  const snap = GRIDS[grid]!
  const hear = (pitch: number) => void call('preview_channel', { channel: channel.id, pitch })

  const commit = async (next: Edit) => {
    setKeys(next.keys)
    setDraft(next.notes)
    await edit({ type: 'setNotes', pattern: pattern.id, channel: channel.id, notes: next.notes })
    setDraft((d) => (d === next.notes ? null : d))
  }

  const show = (next: Edit) => {
    live.current = next
    setDraft(next.notes)
    setKeys(next.keys)
  }

  const draw = () => {
    const c = canvas.current
    const v = view.current
    const g = c?.getContext('2d')
    if (!c || !v || !g) return
    const { width: w, height: h } = size
    const bottom = h - LANE
    const x = (tick: number) => KEYS + tick * zoom - v.scrollLeft
    const y = (pitch: number) => (127 - pitch) * ROW - v.scrollTop
    const inScale = (p: number) => SCALES[scale]!.includes((p - root + 12) % 12)
    g.setTransform(devicePixelRatio, 0, 0, devicePixelRatio, 0, 0)
    g.fillStyle = INK.base
    g.fillRect(0, 0, w, h)

    const top = 127 - Math.floor(v.scrollTop / ROW)
    const low = Math.max(0, top - Math.ceil(bottom / ROW))
    for (let p = low; p <= top; p++) {
      g.fillStyle = (p - root + 12) % 12 === 0 ? '#263a3a' : inScale(p) ? '#1f282e' : '#171d22'
      g.fillRect(KEYS, y(p), w, ROW - 1)
    }
    // Grid lines closer than 6 pixels would only add noise.
    const line = Math.max(snap, STEP / 2) * zoom >= 6 ? Math.max(snap, STEP / 2) : 960
    for (let t = Math.floor(v.scrollLeft / zoom / line) * line; t <= length && x(t) < w; t += line) {
      g.fillStyle = t % 3840 === 0 ? '#566873' : t % 960 === 0 ? '#3a4954' : '#28333b'
      g.fillRect(x(t), 0, 1, h)
    }

    const bar = (n: Note) => g.roundRect(x(n.start + (n.nudge ?? 0)) + 0.5, y(n.pitch) + 0.5, Math.max(3, n.length * zoom - 1.5), ROW - 2, 3)
    if (ghosts) {
      for (const c of channels) {
        if (c.id === channel.id) continue
        g.fillStyle = `${channelColor(c.id)}38`
        g.beginPath()
        for (const n of pattern.notes[c.id] ?? []) bar(n)
        g.fill()
      }
    }
    for (const n of notes) {
      const chosen = keys.has(keyOf(n))
      g.globalAlpha = 0.45 + 0.55 * n.velocity
      g.fillStyle = chosen ? INK.cream : channelColor(channel.id)
      g.beginPath()
      bar(n)
      g.fill()
      g.globalAlpha = 1
      g.fillStyle = INK.base
      for (let hit = 1; hit < (n.roll ?? 1); hit++) g.fillRect(x(n.start + (n.nudge ?? 0) + (n.length * hit) / n.roll!), y(n.pitch), 1.5, ROW - 1)
      if (n.length * zoom > 26) {
        g.fillStyle = INK.base
        g.font = '10px system-ui'
        g.fillText(pitchName(n.pitch), x(n.start) + 5, y(n.pitch) + 11.5)
      }
    }
    // Anything past the end of the pattern does not play.
    g.fillStyle = '#0d1114cc'
    g.fillRect(x(length), 0, w, h)

    const d = drag.current
    if (d?.kind === 'box') {
      g.fillStyle = '#7fd1a830'
      g.strokeStyle = INK.mint
      const [a, b] = [Math.max(d.pitch, d.toPitch), Math.min(d.pitch, d.toPitch)]
      const box = [x(Math.min(d.tick, d.toTick)), y(a), Math.abs(d.toTick - d.tick) * zoom, (a - b + 1) * ROW] as const
      g.fillRect(...box)
      g.strokeRect(...box)
    }

    g.fillStyle = INK.panel
    g.fillRect(0, bottom, w, LANE)
    g.fillStyle = INK.line
    g.fillRect(0, bottom, w, 1)
    for (const n of notes) {
      g.fillStyle = keys.has(keyOf(n)) ? INK.cream : channelColor(channel.id)
      const tall = n.velocity * (LANE - 10)
      g.fillRect(x(n.start) + 1, h - tall, 5, tall)
    }
    if (playhead.current !== null) {
      g.fillStyle = INK.coral
      g.fillRect(x(playhead.current), 0, 2, h)
    }

    for (let p = low; p <= top; p++) {
      g.fillStyle = NOTE_NAMES[p % 12]!.includes('♯') ? '#2a343c' : '#cfc6b2'
      g.fillRect(0, y(p), KEYS - 3, ROW - 1)
      if (p % 12 === 0 || p % 12 === root) {
        g.fillStyle = NOTE_NAMES[p % 12]!.includes('♯') ? INK.cream : INK.base
        g.font = '10px system-ui'
        g.fillText(pitchName(p), 6, y(p) + 11.5)
      }
    }
    g.fillStyle = INK.panel
    g.fillRect(0, bottom + 1, KEYS - 3, LANE)
    g.fillStyle = INK.soft
    g.font = '11px system-ui'
    g.fillText('Velocity', 6, bottom + 18)
  }
  const latest = useRef(draw)
  latest.current = draw

  useLayoutEffect(() => {
    const v = view.current!
    const measure = () => setSize({ width: v.clientWidth, height: v.clientHeight })
    const watch = new ResizeObserver(measure)
    watch.observe(v)
    measure()
    // Start with the channel's notes, or middle C, in the centre.
    const pitches = (pattern.notes[channel.id] ?? []).map((n) => n.pitch)
    const middle = pitches.length ? (Math.min(...pitches) + Math.max(...pitches)) / 2 : 60
    v.scrollTop = (127 - middle) * ROW - (v.clientHeight - LANE) / 2
    return () => watch.disconnect()
  }, [])
  useLayoutEffect(() => {
    canvas.current!.width = size.width * devicePixelRatio
    canvas.current!.height = size.height * devicePixelRatio
  }, [size])
  useLayoutEffect(() => draw())
  useEffect(() => onTransport((t) => {
    const next = t.playing && !t.song ? t.position : null
    if (next === playhead.current) return
    playhead.current = next
    latest.current()
  }), [])
  useEffect(() => {
    const v = view.current!
    // React's wheel handlers cannot prevent scrolling.
    const wheel = (e: WheelEvent) => {
      if (!e.ctrlKey) return
      e.preventDefault()
      const at = e.clientX - v.getBoundingClientRect().left - KEYS
      setZoom((z) => {
        const next = Math.max(0.03, Math.min(1, z * Math.exp(-e.deltaY / 400)))
        const scroll = ((v.scrollLeft + at) / z) * next - at
        requestAnimationFrame(() => { v.scrollLeft = scroll })
        return next
      })
    }
    v.addEventListener('wheel', wheel, { passive: false })
    return () => v.removeEventListener('wheel', wheel)
  }, [])

  const point = (e: PointerEvent) => {
    const box = canvas.current!.getBoundingClientRect()
    const [px, py] = [e.clientX - box.left, e.clientY - box.top]
    return {
      px, py, lane: py >= size.height - LANE,
      tick: Math.max(0, (px - KEYS + view.current!.scrollLeft) / zoom),
      pitch: Math.max(0, Math.min(127, 127 - Math.floor((py + view.current!.scrollTop) / ROW))),
    }
  }
  const level = (py: number) => (size.height - py) / (LANE - 10)
  const nearest = (tick: number) => {
    const found = notes.filter((n) => Math.abs(n.start + 3 / zoom - tick) * zoom < 9)
    // Prefer the selection, so one note of a chord can be adjusted alone.
    const chosen = found.filter((n) => keys.has(keyOf(n)))
    return chosen.length ? chosen : found
  }

  const down = (e: PointerEvent<HTMLCanvasElement>) => {
    view.current!.focus({ preventScroll: true })
    if (drag.current || e.button > 2 || e.button === 1) return
    const p = point(e)
    e.currentTarget.setPointerCapture(e.pointerId)
    if (p.px < KEYS) {
      if (p.lane) return
      drag.current = { kind: 'keys', pitch: p.pitch }
      return hear(p.pitch)
    }
    if (p.lane) {
      const found = new Set(nearest(p.tick).map(keyOf))
      if (!found.size) return
      drag.current = { kind: 'velocity', notes, keys: found }
      return show(setVelocity(notes, found, level(p.py)))
    }
    const hit = noteAt(notes, p.tick, p.pitch)
    if (e.button === 2) {
      if (hit) void commit({ notes: remove(notes, new Set([keyOf(hit)])), keys: new Set() })
      return
    }
    if (e.shiftKey) {
      if (hit) {
        const next = new Set(keys)
        if (!next.delete(keyOf(hit))) next.add(keyOf(hit))
        return setKeys(next)
      }
      drag.current = { kind: 'box', keys, tick: p.tick, pitch: p.pitch, toTick: p.tick, toPitch: p.pitch }
      return
    }
    if (hit) {
      const chosen = keys.has(keyOf(hit)) ? keys : new Set([keyOf(hit)])
      const edge = (hit.start + hit.length - p.tick) * zoom < Math.min(EDGE, (hit.length * zoom) / 3)
      setKeys(chosen)
      setLast({ length: hit.length, velocity: hit.velocity })
      drag.current = { kind: edge ? 'resize' : 'move', notes, keys: chosen, tick: p.tick, pitch: p.pitch, heard: p.pitch }
      return hear(hit.pitch)
    }
    if (p.tick >= length) return
    const start = Math.floor(p.tick / snap) * snap
    const made = stamp(notes, start, p.pitch, last.length, last.velocity, STAMPS[shape]!)
    show(made)
    drag.current = { kind: 'move', notes: made.notes, keys: made.keys, tick: p.tick, pitch: p.pitch, heard: p.pitch }
    hear(p.pitch)
  }

  const onMove = (e: PointerEvent<HTMLCanvasElement>) => {
    const d = drag.current
    const p = point(e)
    if (!d) {
      const hit = !p.lane && p.px >= KEYS ? noteAt(notes, p.tick, p.pitch) : undefined
      const edge = hit && (hit.start + hit.length - p.tick) * zoom < Math.min(EDGE, (hit.length * zoom) / 3)
      e.currentTarget.style.cursor = edge ? 'ew-resize' : hit ? 'grab' : p.lane ? 'ns-resize' : 'default'
      return
    }
    if (e.buttons === 0) up()
    else track(e)
  }

  const track = (e: PointerEvent<HTMLCanvasElement>) => {
    const d = drag.current
    if (!d) return
    const p = point(e)
    if (d.kind === 'keys') {
      if (p.pitch !== d.pitch) hear(p.pitch)
      d.pitch = p.pitch
    } else if (d.kind === 'velocity') {
      show(setVelocity(d.notes, d.keys, level(p.py)))
    } else if (d.kind === 'box') {
      d.toTick = p.tick
      d.toPitch = p.pitch
      const [a, b] = [Math.min(d.tick, p.tick), Math.max(d.tick, p.tick)]
      const [lo, hi] = [Math.min(d.pitch, p.pitch), Math.max(d.pitch, p.pitch)]
      const inside = notes.filter((n) => n.start < b && n.start + n.length > a && n.pitch >= lo && n.pitch <= hi)
      setKeys(new Set([...d.keys, ...inside.map(keyOf)]))
    } else {
      const ticks = Math.round((p.tick - d.tick) / snap) * snap
      const next = d.kind === 'move' ? move(d.notes, d.keys, ticks, p.pitch - d.pitch, length) : resize(d.notes, d.keys, ticks, Math.max(snap, 30))
      show(next)
      if (d.kind === 'move' && p.pitch !== d.heard) {
        d.heard = p.pitch
        hear(p.pitch)
      }
    }
  }

  /** The browser may merge the last movement into the release, so that position counts too. */
  const release = (e: PointerEvent<HTMLCanvasElement>) => {
    track(e)
    up()
  }

  const up = () => {
    const d = drag.current
    const result = live.current
    drag.current = null
    live.current = null
    if (d?.kind === 'box') return latest.current()
    if (!d || d.kind === 'keys' || !result) return
    const chosen = result.notes.find((n) => result.keys.has(keyOf(n)))
    if (chosen) setLast({ length: chosen.length, velocity: chosen.velocity })
    void commit(result)
  }

  const target = () => (keys.size ? keys : new Set(notes.map(keyOf)))
  const doQuantize = () => void commit(quantize(notes, target(), snap, length))
  const doRepeat = () => void commit(repeat(notes, target(), length))
  const doDelete = () => keys.size && void commit({ notes: remove(notes, keys), keys: new Set() })

  const onKey = (e: KeyboardEvent) => {
    const nudge = (ticks: number, semitones: number) => keys.size && void commit(move(notes, keys, ticks, semitones, length))
    const key = e.key.toLowerCase()
    const action = e.ctrlKey
      ? { a: () => setKeys(new Set(notes.map(keyOf))), d: doRepeat }[key]
      : {
          delete: doDelete, backspace: doDelete, q: doQuantize, escape: () => (keys.size ? setKeys(new Set()) : onClose()),
          arrowleft: () => nudge(-snap, 0), arrowright: () => nudge(snap, 0),
          arrowup: () => nudge(0, e.shiftKey ? 12 : 1), arrowdown: () => nudge(0, e.shiftKey ? -12 : -1),
        }[key]
    if (!action) return
    e.preventDefault()
    action()
  }

  useActions('Notes', [
    ...(snap > 1 && notes.length ? [{ name: `Quantize ${keys.size ? 'selected' : 'all'} notes`, keys: 'Q', run: doQuantize }] : []),
    ...(notes.length ? [
      { name: `Repeat ${keys.size ? 'selected' : 'all'} notes`, keys: 'Ctrl D', run: doRepeat },
      { name: 'Select all notes', keys: 'Ctrl A', run: () => setKeys(new Set(notes.map(keyOf))) },
    ] : []),
    ...(keys.size ? [{ name: 'Delete selected notes', keys: 'Delete', run: () => void doDelete() }] : []),
    { name: `${ghosts ? 'Hide' : 'Show'} other sounds' notes`, run: () => setGhosts(!ghosts) },
    ...Object.keys(GRIDS).filter((n) => n !== grid).map((n) => ({ name: `Snap notes to: ${n}`, run: () => setGrid(n) })),
    ...Object.keys(STAMPS).filter((n) => n !== shape).map((n) => ({ name: n === 'Single note' ? 'Draw single notes' : `Draw ${n} chords`, run: () => setShape(n) })),
    ...Object.keys(SCALES).filter((n) => n !== scale).map((n) => ({ name: `Use scale: ${n}`, run: () => setScale(n) })),
    ...NOTE_NAMES.flatMap((n, i) => (i === root ? [] : [{ name: `Use key: ${n}`, run: () => setRoot(i) }])),
  ])

  const pick = (label: string, value: string, options: string[], set: (v: string) => void) => (
    <label>{label}<select value={value} onChange={(e) => set(e.target.value)}>{options.map((o) => <option key={o}>{o}</option>)}</select></label>
  )
  return (
    <section className="roll" aria-label="Piano roll">
      <div className="tools">
        <label>
          <select aria-label="Sound" value={channel.id} onChange={(e) => onChannel(Number(e.target.value))}>
            {channels.map((c) => <option key={c.id} value={c.id}>{c.name}</option>)}
          </select>
        </label>
        {pick('Snap', grid, Object.keys(GRIDS), setGrid)}
        {pick('Key', NOTE_NAMES[root]!, NOTE_NAMES, (n) => setRoot(NOTE_NAMES.indexOf(n)))}
        {pick('Scale', scale, Object.keys(SCALES), setScale)}
        {pick('Draw', shape, Object.keys(STAMPS), setShape)}
        <button className={ghosts ? 'on' : ''} aria-pressed={ghosts} title="Show other sounds' notes" onClick={() => setGhosts(!ghosts)}>Ghosts</button>
        <button disabled={snap === 1} title="Snap selected notes, or all of them, to the grid (Q)" onClick={doQuantize}>Quantize</button>
        <button title="Repeat selected notes, or all of them (Ctrl+D)" onClick={doRepeat}>Repeat</button>
        <button disabled={!keys.size} title="Delete selected notes (Delete)" onClick={doDelete}>Delete</button>
      </div>
      {channel.instrument && <InstrumentPanel channel={channel.id} instrument={channel.instrument} />}
      {channel.external && <ExternalPanel channel={channel} external={channel.external} />}
      {channel.plugin && <PluginStrip owner={channel.id} plugin={channel.plugin} />}
      {channel.synth && <SynthPanel channel={channel.id} synth={channel.synth} />}
      <div className="rollView" ref={view} tabIndex={0} aria-label={`${channel.name} notes`} data-zoom={zoom} onScroll={draw} onKeyDown={onKey}>
        <canvas ref={canvas} style={{ width: size.width, height: size.height }} onPointerDown={down} onPointerMove={onMove}
          onPointerUp={release} onPointerCancel={up} onLostPointerCapture={up} onContextMenu={(e) => e.preventDefault()} />
        {/* Gives the scrollbars their range; the canvas only ever covers what is visible. */}
        <div style={{ width: KEYS + length * zoom + 120, height: 128 * ROW + LANE - size.height, minHeight: 0 }} />
      </div>
      <p className="hint">Click to draw · drag to move · drag the right edge to resize · right-click to delete · Shift-drag to select · Ctrl+scroll to zoom</p>
    </section>
  )
}
