import { addExternal, synthName } from './ExternalPanel'
import { NameField } from './NameField'
import { type MouseEvent, type PointerEvent, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { decibels } from './controls'
import { useDropZone } from './drop'
import { layerDrop, MAX_LAYERS } from './LayerPanel'
import { call, type Channel, edit, endGesture, type Pattern, STEP, stepPitch, togglePanel, update, useStore, withFile } from './store'
import { feel, GAP, MAX_NUDGE, nextRoll, nudgeText, padFor, passed, ROW, stepAt, stepX, velocities } from './steps'
import { channelColor, INK } from './theme'
import { onTransport } from './transport'
import { Icon, Knob } from './ui'
import { useWalk } from './walk'

const clamp = (x: number) => Math.min(1, Math.max(0.05, x))

export function Sequencer({ tempo, channels, pattern, focus, onOpenNotes, onAddSynth, synths }: {
  tempo: number; channels: Channel[]; pattern: Pattern; focus: number | null; onOpenNotes: (channel: number) => void; onAddSynth: () => void; /** Synthesizers connected by MIDI. */ synths: string[]
}) {
  const grid = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const head = useRef<HTMLDivElement>(null)
  const drag = useRef<{ row: number; velocity: number | null; step: number; startY: number; level: boolean; /** Where a hit that is being moved was, and where the drag began. */ move?: { from: number; nudge: number; roll: number; startX: number } } | null>(null)
  const tool = useStore((s) => s.tool)
  /** Squares that the walkthrough asks for. */
  const wanted = useWalk((s) => s.showing?.squares)
  const zone = useRef<HTMLElement>(null)
  /** The row under a dragged sound, one past the last for a new row, and whether it would be a layer there. */
  const [aim, setAim] = useState<{ row: number; layer: boolean } | null>(null)
  const target = aim?.row ?? null
  const playing = useRef(false)
  const [space, setSpace] = useState(0)
  const pad = padFor(space, pattern.steps)
  const width = stepX(pattern.steps - 1, pad) + pad
  const height = channels.length * ROW

  useLayoutEffect(() => {
    const watch = new ResizeObserver(() => setSpace(grid.current?.clientWidth ?? 0))
    watch.observe(grid.current!)
    return () => watch.disconnect()
  }, [])

  useLayoutEffect(() => {
    const c = canvas.current!
    const scale = devicePixelRatio
    c.width = width * scale
    c.height = Math.max(1, height) * scale
    const g = c.getContext('2d')!
    g.scale(scale, scale)
    channels.forEach((channel, row) => {
      const y = row * ROW + 4
      const [w, h] = [pad - 4, ROW - 8]
      const row_ = velocities(pattern.notes[channel.id], pattern.steps)
      const alpha = channel.muted ? 0.35 : 1
      const cell = (x: number) => {
        g.beginPath()
        g.roundRect(x, y, w, h, 5)
      }
      g.globalAlpha = alpha
      row_.forEach((_, step) => {
        g.fillStyle = Math.floor(step / 4) % 2 ? '#212b32' : '#2a363f'
        cell(stepX(step, pad) + 2)
        g.fill()
      })
      // After all squares, because a hit that is early or late reaches over the next one.
      row_.forEach((v, step) => {
        if (v === null) return
        const { nudge, roll } = feel(pattern.notes[channel.id], step)
        const x = stepX(step, pad) + 2 + (nudge / STEP) * pad
        if (nudge) {
          // An edge, so that hits which touch stay apart.
          g.fillStyle = INK.well
          g.globalAlpha = 1
          g.beginPath()
          g.roundRect(x - 2, y - 1, w + 4, h + 2, 6)
          g.fill()
        }
        g.save()
        cell(x)
        g.clip()
        // Louder steps fill higher.
        g.fillStyle = channelColor(channel.id)
        g.globalAlpha = alpha * 0.32
        g.fillRect(x, y, w, h)
        g.globalAlpha = alpha
        g.fillRect(x, y + h * (1 - v), w, h)
        g.fillStyle = INK.well
        for (let hit = 1; hit < roll; hit++) g.fillRect(x + (w * hit) / roll - 1, y, 2, h)
        g.restore()
        const text = tool === 'timing' && nudge ? nudgeText(nudge, tempo) : tool === 'rolls' && roll > 1 ? `×${roll}` : ''
        if (!text) return
        g.font = '600 11px Inter, system-ui, sans-serif'
        g.textAlign = 'center'
        const wide = g.measureText(text).width + 8
        g.fillStyle = INK.well
        g.beginPath()
        g.roundRect(x + (w - wide) / 2, y + h / 2 - 8, wide, 16, 4)
        g.fill()
        g.fillStyle = INK.cream
        g.fillText(text, x + w / 2, y + h / 2 + 4)
      })
      if (channel.name !== wanted?.row) return
      g.globalAlpha = 1
      g.strokeStyle = INK.cream
      g.lineWidth = 2
      for (const step of wanted.steps) {
        if (step >= pattern.steps) continue
        g.beginPath()
        g.roundRect(stepX(step, pad) + 2, y, w, h, 5)
        g.stroke()
      }
    })
  }, [channels, pattern, width, height, pad, tool, tempo, wanted])

  const rowAt = (y: number) => {
    const row = Math.floor((y - canvas.current!.getBoundingClientRect().top) / ROW)
    return row < 0 ? null : Math.min(row, channels.length)
  }
  const canLayer = (c: Channel | undefined) => !!c?.sample && !c.synth && c.layers.length + 1 < MAX_LAYERS
  /** The left half of a row replaces its sound, and the right half adds a layer. */
  const aimAt = (x: number, y: number) => {
    const row = rowAt(y)
    const box = grid.current!.getBoundingClientRect()
    return row === null ? null : { row, layer: canLayer(channels[row]) && x > box.left + box.width / 2 }
  }
  useDropZone(zone, {
    over: (x, y) => {
      const to = aimAt(x, y)
      setAim(to)
      const channel = to && channels[to.row]
      return !to ? '' : !channel ? 'Add to the beat' : to.layer ? `Layer on ${channel.name}` : `Replace ${channel.name}`
    },
    leave: () => setAim(null),
    drop: async (paths, x, y) => {
      const to = aimAt(x, y)
      if (!to) return
      const channel = channels[to.row]
      if (channel && to.layer) return layerDrop(channel.id, paths, !playing.current)
      // Several files replace one sound and add the rest.
      if (channel) await withFile(paths[0]!, () => update('replace_sound', { channel: channel.id, path: paths[0] }))
      for (const path of channel ? paths.slice(1) : paths) await withFile(path, () => update('add_file', { path }))
      const changed = useStore.getState().view?.project.channels.find((c) => c.id === channel?.id)
      if (changed && !playing.current) void call('preview_channel', { channel: changed.id, pitch: stepPitch(changed) })
    },
  })

  useEffect(() => onTransport((t) => {
    playing.current = t.playing
    if (!head.current) return
    head.current.style.opacity = t.playing && !t.song ? '1' : '0'
    head.current.style.transform = `translateX(${stepX(Math.floor(t.position / STEP), pad)}px)`
  }), [pad])

  const set = (row: number, step: number, velocity: number | null) =>
    void edit({ type: 'setStep', pattern: pattern.id, channel: channels[row]!.id, step, velocity }, true)

  const hit = (row: number, step: number, nudge: number, roll: number) =>
    void edit({ type: 'setHit', pattern: pattern.id, channel: channels[row]!.id, step, nudge, roll }, true)
  /** Puts a hit back on the beat. */
  const straighten = (e: MouseEvent<HTMLCanvasElement>) => {
    const row = Math.floor(e.nativeEvent.offsetY / ROW)
    const step = stepAt(e.nativeEvent.offsetX, pattern.steps, pad)
    const notes = pattern.notes[channels[row]?.id ?? -1]
    if (tool === 'timing' && step !== null && feel(notes, step).nudge) hit(row, step, 0, feel(notes, step).roll)
    void endGesture()
  }

  const down = (e: PointerEvent<HTMLCanvasElement>) => {
    const { offsetX, offsetY } = e.nativeEvent
    const row = Math.floor(offsetY / ROW)
    const step = stepAt(offsetX, pattern.steps, pad)
    const channel = channels[row]
    if (step === null || !channel || e.button > 2) return
    e.currentTarget.setPointerCapture(e.pointerId)
    const now = velocities(pattern.notes[channel.id], pattern.steps)[step] ?? null
    if (tool === 'rolls' || tool === 'timing') {
      if (now === null) return
      const { nudge, roll } = feel(pattern.notes[channel.id], step)
      if (tool === 'rolls') {
        drag.current = { row, step, velocity: now, startY: offsetY, level: false, move: { from: nudge, nudge, roll, startX: NaN } }
        return hit(row, step, nudge, nextRoll(roll, e.button === 2 || e.shiftKey ? -1 : 1))
      }
      drag.current = { row, step, velocity: now, startY: offsetY, level: false, move: { from: nudge, nudge, roll, startX: offsetX } }
      return
    }
    // Setting how hard a step hits must not add one.
    if (tool === 'volume' && now === null) return
    const level = tool === 'volume' || e.shiftKey || e.button === 2
    const velocity = level ? (now ?? 0.8) : now === null ? 0.8 : null
    drag.current = { row, step, velocity, startY: offsetY, level }
    set(row, step, velocity)
  }
  const move = (e: PointerEvent) => {
    // No button means the release was missed, for example because another window took focus.
    if (e.buttons === 0) up()
    else track(e)
  }
  const track = (e: PointerEvent) => {
    const d = drag.current
    if (!d) return
    if (d.move) {
      const { from, startX, roll } = d.move
      const nudge = Math.round(Math.max(-MAX_NUDGE, Math.min(MAX_NUDGE, from + ((e.nativeEvent.offsetX - startX) / pad) * STEP)))
      if (Number.isNaN(nudge) || nudge === d.move.nudge) return
      d.move.nudge = nudge
      return hit(d.row, d.step, nudge, roll)
    }
    if (d.level) return set(d.row, d.step, clamp((d.velocity ?? 0.8) + (d.startY - e.nativeEvent.offsetY) / 100))
    const step = stepAt(e.nativeEvent.offsetX, pattern.steps, pad)
    if (step !== null && step !== d.step) {
      for (const s of passed(d.step, step)) set(d.row, s, d.velocity)
      d.step = step
    }
  }
  /** The browser may merge the last movement into the release, so that position counts too. */
  const release = (e: PointerEvent) => {
    track(e)
    up()
  }
  const up = () => {
    if (drag.current) void endGesture()
    drag.current = null
  }

  const renaming = useStore((s) => s.renaming)
  return (
    <section ref={zone} className="sequencer" aria-label="Step sequencer">
      <div className="names">
        <div className="ruler" />
        {channels.map((c, i) => (
          <div className={`name${c.id === focus ? ' focus' : ''}${c.muted ? ' muted' : ''}${i === target ? ' target' : ''}`} key={c.id} style={{ '--tint': channelColor(c.id) }}>
            <button className="lamp" aria-pressed={!c.muted} aria-label={`${c.muted ? 'Unmute' : 'Mute'} ${c.name}`} title={c.muted ? 'Unmute' : 'Mute'}
              onClick={() => edit({ type: 'setChannelMuted', channel: c.id, muted: !c.muted })} />
            {renaming === `channel${c.id}` ? <NameField kind="channel" id={c.id} name={c.name} /> : <button className="sound" title={`${c.name}: hear it, and play it from your keyboard. Double-click to rename.`} onDoubleClick={() => useStore.setState({ renaming: `channel${c.id}` })} onClick={() => {
              void update('focus_channel', { channel: c.id })
              void call('preview_channel', { channel: c.id, pitch: stepPitch(c) })
            }}>{c.name}</button>}
            {c.layers.length > 0 && <button className="quiet stack" title={`${c.layers.length + 1} layers`} aria-label={`${c.name}: show ${c.layers.length + 1} layers`} onClick={() => {
              void update('focus_channel', { channel: c.id })
              if (!useStore.getState().panels.layers) togglePanel('layers')
            }}><Icon name="layers" />{c.layers.length + 1}</button>}
            <button className="quiet reveal" title={`Remove ${c.name}`} aria-label={`Remove ${c.name}`} onClick={() => edit({ type: 'removeChannel', channel: c.id })}>×</button>
            <button className="quiet" title={`Edit ${c.name} in the piano roll`} aria-label={`Edit ${c.name} notes`} onClick={() => onOpenNotes(c.id)}><Icon name="keys" /></button>
            <Knob small label={`${c.name} level`} value={c.gain} min={0} max={1.5} reset={0.8} show={decibels} color={channelColor(c.id)}
              onChange={(gain) => edit({ type: 'setChannelGain', channel: c.id, gain }, true)} />
          </div>
        ))}
        {target === channels.length ? <div className="newRow">Add a sound</div> : <div className="adders">
          <button className="add" onClick={onAddSynth}><Icon name="plus" />Synth</button>
          {synths.filter((s) => !channels.some((c) => c.external?.port === s)).map((s) => (
            <button key={s} className="add" title={`Play your ${synthName(s)} from this beat`} onClick={() => addExternal(s)}><Icon name="plus" />{synthName(s)}</button>
          ))}
        </div>}
      </div>
      <div className="grid" ref={grid}>
        <div style={{ width, position: 'relative' }}>
          <div className="ruler">
            {Array.from({ length: Math.ceil(pattern.steps / 4) }, (_, i) => <span key={i} style={{ left: stepX(i * 4, pad) + 3 }}>{Math.floor(i / 4) + 1}.{(i % 4) + 1}</span>)}
          </div>
          <canvas ref={canvas} data-pad={pad} data-gap={GAP} style={{ width, height, background: INK.well }} onPointerDown={down} onDoubleClick={straighten} onPointerMove={move}
            onPointerUp={release} onPointerCancel={up} onLostPointerCapture={up} onContextMenu={(e) => e.preventDefault()} />
          {aim && channels[aim.row] && <div className="rowTarget" style={{ top: 18 + aim.row * ROW, height: ROW, left: grid.current!.scrollLeft, width: Math.min(width, grid.current!.clientWidth) }}>
            <span className={aim.layer ? '' : 'on'}>Replace</span>
            {canLayer(channels[aim.row]) && <span className={aim.layer ? 'on' : ''}>Layer on top</span>}
          </div>}
          <div ref={head} className="playhead" style={{ width: pad }} />
        </div>
      </div>
    </section>
  )
}
