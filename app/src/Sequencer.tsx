import { type PointerEvent, useEffect, useRef } from 'react'
import { call, type Channel, edit, endGesture, type Pattern, ROOT_PITCH, update } from './store'
import { GAP, PAD, passed, ROW, playheadX, stepAt, stepX, velocities } from './steps'
import { onTransport } from './transport'

const clamp = (x: number) => Math.min(1, Math.max(0.05, x))

export function Sequencer({ channels, pattern, focus, onOpenNotes }: { focus: number | null; channels: Channel[]; pattern: Pattern; onOpenNotes: (channel: number) => void }) {
  const canvas = useRef<HTMLCanvasElement>(null)
  const head = useRef<HTMLDivElement>(null)
  const drag = useRef<{ row: number; velocity: number | null; step: number; startY: number; level: boolean } | null>(null)
  const width = stepX(pattern.steps - 1) + PAD + GAP
  const height = channels.length * ROW

  useEffect(() => {
    const c = canvas.current!
    const scale = devicePixelRatio
    c.width = width * scale
    c.height = Math.max(1, height) * scale
    const g = c.getContext('2d')!
    g.scale(scale, scale)
    channels.forEach((channel, row) => {
      const y = row * ROW + 5
      velocities(pattern.notes[channel.id], pattern.steps).forEach((v, step) => {
        const x = stepX(step) + 2
        const size = [PAD - 4, ROW - 10] as const
        g.globalAlpha = channel.muted ? 0.35 : 1
        g.fillStyle = Math.floor(step / 4) % 2 ? '#26333b' : '#2e3f48'
        g.beginPath()
        g.roundRect(x, y, ...size, 7)
        g.fill()
        if (v === null) return
        // Louder steps fill higher.
        g.save()
        g.clip()
        g.fillStyle = '#8d8266'
        g.fillRect(x, y, ...size)
        g.fillStyle = '#f0e2c4'
        g.fillRect(x, y + size[1] * (1 - v), ...size)
        g.restore()
      })
    })
  }, [channels, pattern, width, height])

  useEffect(() => onTransport((t) => {
    if (!head.current) return
    head.current.style.opacity = t.playing && !t.song ? '1' : '0'
    head.current.style.transform = `translateX(${playheadX(t.position)}px)`
  }), [])

  const set = (row: number, step: number, velocity: number | null) =>
    void edit({ type: 'setStep', pattern: pattern.id, channel: channels[row]!.id, step, velocity }, true)

  const down = (e: PointerEvent<HTMLCanvasElement>) => {
    const { offsetX, offsetY } = e.nativeEvent
    const row = Math.floor(offsetY / ROW)
    const step = stepAt(offsetX, pattern.steps)
    const channel = channels[row]
    if (step === null || !channel || e.button > 2) return
    e.currentTarget.setPointerCapture(e.pointerId)
    const now = velocities(pattern.notes[channel.id], pattern.steps)[step] ?? null
    const level = e.shiftKey || e.button === 2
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
    if (d.level) return set(d.row, d.step, clamp((d.velocity ?? 0.8) + (d.startY - e.nativeEvent.offsetY) / 100))
    const step = stepAt(e.nativeEvent.offsetX, pattern.steps)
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

  return (
    <section className="sequencer" aria-label="Step sequencer">
      <div className="names">
        {channels.map((c) => (
          <div className={c.id === focus ? 'name focus' : 'name'} key={c.id}>
            <button className={c.muted ? 'lamp off' : 'lamp'} aria-pressed={!c.muted} title={c.muted ? 'Unmute' : 'Mute'}
              onClick={() => edit({ type: 'setChannelMuted', channel: c.id, muted: !c.muted })} />
            <button className="sound" title="Hear this sound and play it from your keyboard" onClick={() => {
              void update('focus_channel', { channel: c.id })
              void call('preview_channel', { channel: c.id, pitch: ROOT_PITCH })
            }}>{c.name}</button>
            <button className="notes" title={`Edit ${c.name} in the piano roll`} aria-label={`Edit ${c.name} notes`} onClick={() => onOpenNotes(c.id)}>♪</button>
            <button className="remove" title={`Remove ${c.name}`} aria-label={`Remove ${c.name}`}
              onClick={() => edit({ type: 'removeChannel', channel: c.id })}>×</button>
          </div>
        ))}
      </div>
      <div className="grid">
        <div style={{ width, height, position: 'relative' }}>
          <canvas ref={canvas} style={{ width, height }} onPointerDown={down} onPointerMove={move} onPointerUp={release}
            onPointerCancel={up} onLostPointerCapture={up} onContextMenu={(e) => e.preventDefault()} />
          <div ref={head} className="playhead" />
        </div>
      </div>
      {channels.length === 0 && <p className="empty">Add a sound from the browser to start a beat.</p>}
    </section>
  )
}

