import { type PointerEvent, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { takeSpans } from './song'
import { type Clip, edit, type Project, STEP } from './store'
import { channelColor, INK } from './theme'
import { onTransport } from './transport'
import { waveOf } from './waves'

const ROW = 38
type Swipe = { take: number; from: number; to: number; x: number }

/** Every take of a loop recording, one per row. Dragging across a row uses that part of it. */
export function Takes({ project, clip, onClose }: { project: Project; clip: Clip; onClose: () => void }) {
  const audio = clip.audio!
  const takes = audio.takes!
  const box = useRef<HTMLDivElement>(null)
  const canvas = useRef<HTMLCanvasElement>(null)
  const line = useRef<HTMLDivElement>(null)
  const [width, setWidth] = useState(0)
  const [swipe, setSwipe] = useState<Swipe | null>(null)
  const sound = project.channels.find((c) => c.id === audio.channel)
  const height = takes.count * ROW
  const spans = takeSpans(clip, project.tempo)
  const rate = 60 / (project.tempo * 960)

  const draw = () => {
    const g = canvas.current?.getContext('2d')
    if (!g || !width) return
    const x = (tick: number) => (tick / clip.length) * width
    g.setTransform(devicePixelRatio, 0, 0, devicePixelRatio, 0, 0)
    g.clearRect(0, 0, width, height)
    const wave = sound?.sample ? waveOf(sound.sample.hash, () => latest.current()) : []
    const perPixel = ((clip.length / width) * rate * wave.length) / audio.seconds
    for (let take = 0; take < takes.count; take++) {
      const top = take * ROW
      g.fillStyle = INK.well
      g.fillRect(0, top, width, ROW - 2)
      const used = spans.filter((s) => s.take === take)
      g.fillStyle = INK.raised
      for (const s of used) g.fillRect(x(s.from), top, x(s.to) - x(s.from), ROW - 2)
      for (let px = 0; px < width; px++) {
        const tick = (px / width) * clip.length
        const time = audio.offset + tick * rate
        if (time >= takes.seconds) break
        const first = Math.floor(((take * takes.seconds + time) / audio.seconds) * wave.length)
        let peak = 0
        for (let i = first; i < first + Math.max(1, perPixel) && i < wave.length; i++) peak = Math.max(peak, wave[i]!)
        g.fillStyle = sound && used.some((s) => tick >= s.from && tick < s.to) ? channelColor(sound.id) : INK.strong
        const tall = Math.max(0.5, (Math.min(1, peak) * (ROW - 8)) / 2)
        g.fillRect(px, top + ROW / 2 - 1 - tall, 1, tall * 2)
      }
    }
    // Beats, to aim at.
    for (let tick = 960 - (clip.start % 960); tick < clip.length; tick += 960) {
      g.fillStyle = (clip.start + tick) % 3840 ? '#ffffff0d' : '#ffffff30'
      g.fillRect(x(tick), 0, 1, height)
    }
    if (swipe) {
      g.fillStyle = `${INK.mint}55`
      g.fillRect(x(swipe.from), swipe.take * ROW, x(swipe.to) - x(swipe.from), ROW - 2)
    }
  }
  const latest = useRef(draw)
  latest.current = draw
  useLayoutEffect(() => {
    const watch = new ResizeObserver(() => setWidth(box.current?.clientWidth ?? 0))
    watch.observe(box.current!)
    return () => watch.disconnect()
  }, [])
  useLayoutEffect(() => {
    canvas.current!.width = width * devicePixelRatio
    canvas.current!.height = height * devicePixelRatio
  }, [width, height])
  useLayoutEffect(() => draw())
  useEffect(() => onTransport((t) => {
    const part = (t.position - clip.start) / clip.length
    if (!line.current) return
    line.current.style.opacity = t.song && part >= 0 && part < 1 ? '1' : '0'
    line.current.style.transform = `translateX(${part * width}px)`
  }), [clip.start, clip.length, width])

  const use = (take: number, from: number, to: number) =>
    edit({ type: 'useTake', clip: clip.id, take, from: Math.round(clip.start + from), to: Math.round(clip.start + to) })
  const at = (e: PointerEvent) => {
    const r = canvas.current!.getBoundingClientRect()
    const tick = Math.max(0, Math.min(clip.length, ((e.clientX - r.left) / width) * clip.length))
    return { tick, take: Math.max(0, Math.min(takes.count - 1, Math.floor((e.clientY - r.top) / ROW))) }
  }
  /** The steps between two places, counted from the start of the song. */
  const stretch = (a: number, b: number) => {
    const snap = (tick: number, round: (n: number) => number) => Math.max(0, Math.min(clip.length, round((clip.start + tick) / STEP) * STEP - clip.start))
    return { from: snap(Math.min(a, b), Math.floor), to: snap(Math.max(a, b), Math.ceil) }
  }
  const start = useRef(0)
  const down = (e: PointerEvent<HTMLCanvasElement>) => {
    if (e.button !== 0) return
    e.currentTarget.setPointerCapture(e.pointerId)
    const p = at(e)
    start.current = p.tick
    setSwipe({ take: p.take, x: e.clientX, from: p.tick, to: p.tick })
  }
  const move = (e: PointerEvent) => {
    if (!swipe) return
    // A few pixels of movement still count as a click.
    if (swipe.from === swipe.to && Math.abs(e.clientX - swipe.x) < 5) return
    setSwipe({ ...swipe, ...stretch(start.current, at(e).tick) })
  }
  const up = () => {
    if (!swipe) return
    setSwipe(null)
    if (swipe.from !== swipe.to) return void use(swipe.take, swipe.from, swipe.to)
    const part = spans.find((s) => start.current >= s.from && start.current < s.to)
    if (part) void use(swipe.take, part.from, part.to)
  }

  return (
    <section className="takes" aria-label="Takes">
      <header>
        <strong>{sound?.name}</strong>
        <span className="hint">Drag across a take to use that part · click to swap one part · click a name to use the whole take</span>
        <button onClick={onClose}>Done</button>
      </header>
      <div className="takeRows">
        <div className="takeNames">
          {Array.from({ length: takes.count }, (_, i) => (
            <button key={i} style={{ height: ROW - 2 }} className={spans.some((s) => s.take === i) ? 'used' : ''} title={`Use all of take ${i + 1}`}
              onClick={() => use(i, 0, clip.length)}>Take {i + 1}</button>
          ))}
        </div>
        <div className="takeWaves" ref={box}>
          <canvas ref={canvas} style={{ width, height }} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={() => setSwipe(null)} />
          <div className="takeLine" ref={line} style={{ height }} />
        </div>
      </div>
    </section>
  )
}
