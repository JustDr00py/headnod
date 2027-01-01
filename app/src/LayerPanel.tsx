import { chop } from './Chop'
import { editSound } from './EditSound'
import { layerEdit } from './sound'
import { useLayoutEffect, useReducer, useRef } from 'react'
import { decibels } from './controls'
import { call, type Channel, edit, ROOT_PITCH, type SampleRef, type Shape, togglePanel, update, useStore } from './store'
import { channelColor } from './theme'
import { Icon, Knob } from './ui'
import { waveOf, waveSeconds } from './waves'

/** Matches the Rust limit, which counts the channel's own sound. */
export const MAX_LAYERS = 6
/** The most time the waves show, so that the starts of long sounds can still be lined up. */
const SHOWN = 0.3

const signed = (v: number, digits: number) => `${v < 0 ? '−' : '+'}${Math.abs(v).toFixed(digits)}`
const speed = (s: Shape) => 2 ** (s.tune / 12)

/** Stacks files on a channel and shows its layers. */
export async function layerDrop(channel: number, paths: string[], hear = true) {
  for (const path of paths) await update('add_layer', { channel, path })
  await update('focus_channel', { channel })
  if (!useStore.getState().panels.layers) togglePanel('layers')
  if (hear) void call('preview_channel', { channel, pitch: ROOT_PITCH })
}

/** The start of a sound as it will be heard, `seconds` wide, so that layers line up below each other. */
function Wave({ sample, shape, seconds, color, onLoad }: { sample: SampleRef; shape: Shape; seconds: number; color: string; onLoad: () => void }) {
  const canvas = useRef<HTMLCanvasElement>(null)
  const [, resized] = useReducer((n: number) => n + 1, 0)
  useLayoutEffect(() => {
    const watch = new ResizeObserver(resized)
    watch.observe(canvas.current!)
    return () => watch.disconnect()
  }, [])
  // Runs after every render, because the wave may just have loaded.
  useLayoutEffect(() => {
    const c = canvas.current!
    const [w, h] = [c.clientWidth, c.clientHeight]
    c.width = w * devicePixelRatio
    c.height = h * devicePixelRatio
    const levels = waveOf(sample.hash, onLoad)
    const perLevel = waveSeconds(sample.hash) / levels.length
    if (!levels.length || !w) return
    const g = c.getContext('2d')!
    g.scale(devicePixelRatio, devicePixelRatio)
    g.fillStyle = color
    const at = (x: number) => Math.floor((((x / w) * seconds - shape.delay) * speed(shape)) / perLevel)
    for (let x = 0; x < w; x++) {
      let level = 0
      const last = Math.min(levels.length - 1, Math.max(at(x), at(x + 1) - 1))
      for (let i = Math.max(0, at(x)); i <= last; i++) level = Math.max(level, levels[i]!)
      const tall = Math.min(1, level * shape.gain) * (h - 2)
      if (tall > 0.2) g.fillRect(x, (h - tall) / 2, 1, tall)
    }
  })
  return <canvas ref={canvas} aria-hidden />
}

export function LayerPanel({ channel }: { channel: Channel }) {
  const open = useStore((s) => s.panels.layers)
  const [, loaded] = useReducer((n: number) => n + 1, 0)
  const layers = [{ sample: channel.sample!, shape: channel.shape }, ...channel.layers]
  const toggle = (
    <button className="fold" aria-expanded={open} onClick={() => togglePanel('layers')}>
      {open ? '▾' : '▸'} {channel.name} · {layers.length === 1 ? '1 sound' : `${layers.length} layers`}
    </button>
  )
  const { group } = channel
  const header = (
    <header>
      {toggle}
      {layers.length === 1 && <button className="quiet" title="Trim, stretch, tune, reverse or fade it" onClick={() => editSound(layerEdit(channel.id, 0, channel.sample!))}>Edit…</button>}
      <button className="quiet" title="Cut a loop into pieces to play from the pads" onClick={() => chop({ ...channel.sample!, channel: channel.id })}>Chop…</button>
      {group !== undefined && <button className="quiet" title="Removes every piece of this loop" onClick={() => edit({ type: 'removePieces', group })}>Remove all pieces</button>}
    </header>
  )
  if (!open) return <div className="layers">{header}</div>
  const color = channelColor(channel.id)
  const longest = Math.max(...layers.map((l) => l.shape.delay + waveSeconds(l.sample.hash) / speed(l.shape)))
  const seconds = Math.min(SHOWN, Math.max(0.05, longest))
  return (
    <div className="layers" role="group" aria-label={`${channel.name} layers`}>
      {header}
      {layers.map(({ sample, shape }, layer) => {
        const set = (next: Partial<Shape>, gesture = true) => edit({ type: 'setLayer', channel: channel.id, layer, shape: { ...shape, ...next } }, gesture)
        return (
          <div className={`layer${shape.muted ? ' muted' : ''}`} key={layer} style={{ '--tint': color }}>
            <button className="lamp" aria-pressed={!shape.muted} aria-label={`${shape.muted ? 'Unmute' : 'Mute'} layer ${sample.name}`} title={shape.muted ? 'Unmute' : 'Mute'} onClick={() => set({ muted: !shape.muted }, false)} />
            <button className="sound" title={`Hear ${sample.name} alone`} onClick={() => call('preview_channel', { channel: channel.id, pitch: ROOT_PITCH, layer })}>{sample.name}</button>
            <Wave sample={sample} shape={shape} seconds={seconds} color={color} onLoad={loaded} />
            <Knob label={`${sample.name} level`} text="Level" value={shape.gain} min={0} max={2} reset={1} show={decibels} color={color} onChange={(gain) => set({ gain })} />
            <Knob label={`${sample.name} tuning`} text="Tune" value={shape.tune} min={-24} max={24} reset={0} show={(v) => `${signed(v, 1)} st`} color={color} onChange={(tune) => set({ tune })} />
            <Knob label={`${sample.name} start`} text="Start" value={shape.delay} min={-0.1} max={0.1} reset={0} show={(v) => `${signed(v * 1000, 1)} ms`} color={color} onChange={(delay) => set({ delay })} />
            {layers.length > 1 && <button className="quiet" aria-label={`Edit ${sample.name}`} title="Trim, stretch, tune, reverse or fade it" onClick={() => editSound(layerEdit(channel.id, layer, sample))}>Edit…</button>}
            <button className="quiet" disabled={layers.length === 1} aria-label={`Remove layer ${sample.name}`} title="Remove this layer" onClick={() => edit({ type: 'removeLayer', channel: channel.id, layer })}>×</button>
          </div>
        )
      })}
      {layers.length === 1 && <p className="hint"><Icon name="layers" /> Drag a sound onto the right half of the {channel.name} row to layer it.</p>}
    </div>
  )
}
