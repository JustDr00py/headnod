import { type KeyboardEvent, type PointerEvent, type ReactNode, useEffect, useRef, useState } from 'react'
import { endGesture } from './store'

const ICONS = {
  play: <path d="M5 3.2v9.6L13 8z" />,
  stop: <rect x="4" y="4" width="8" height="8" rx="1" />,
  record: <circle cx="8" cy="8" r="4.2" />,
  undo: <path d="M6.5 3 3 6.2l3.5 3.2V7.2h3a2.3 2.3 0 0 1 0 4.6H6v1.6h3.5a3.9 3.9 0 0 0 0-7.8h-3z" />,
  redo: <path d="M9.5 3 13 6.2 9.5 9.4V7.2h-3a2.3 2.3 0 0 0 0 4.6H10v1.6H6.5a3.9 3.9 0 0 1 0-7.8h3z" />,
  folder: <path d="M2 4.5c0-.6.4-1 1-1h3.2l1.4 1.6H13c.6 0 1 .4 1 1v6c0 .6-.4 1-1 1H3c-.6 0-1-.4-1-1z" />,
  mixer: <path d="M3.2 2h1.4v5H6v2H4.6v5H3.2V9H2V7h1.2zm4 0h1.4v2H10v2H8.6v8H7.2V6H6V4h1.2zm4 0h1.4v7H14v2h-1.4v3h-1.4v-3H10V9h1.2z" />,
  pads: <path d="M2.5 2.5h5v5h-5zm6 0h5v5h-5zm-6 6h5v5h-5zm6 0h5v5h-5z" />,
  keys: <path d="M2 3h12v10H2zm1.4 1.4v7.2h2.2V9H5V4.4zm3.6 0V9h-.6v2.6h3.2V9H9V4.4zm4 0V9h-.6v2.6h2.2V4.4z" fillRule="evenodd" />,
  more: <path d="M3 6.8h2.4v2.4H3zm3.8 0h2.4v2.4H6.8zm3.8 0H13v2.4h-2.4z" />,
  metronome: <path d="M6 2h4l2.6 11.5H3.4zm1.1 1.4L5.9 8.8h1.6l3-4.6-.6-.8zM5.4 10.900l-.3 1.200h5.800l-.3-1.200z" />,
  search: <path d="M7 2.5a4.5 4.5 0 1 0 2.7 8.1l3 3 1-1-3-3A4.5 4.5 0 0 0 7 2.5zm0 1.5a3 3 0 1 1 0 6 3 3 0 0 1 0-6z" />,
  layers: <path d="M8 2 14.500 5.500 8 9 1.500 5.500zM3.300 7.700 1.500 8.700 8 12.200l6.500-3.500-1.800-1L8 10.300z" />,
  plus: <path d="M7.2 3h1.6v4.2H13v1.6H8.8V13H7.2V8.8H3V7.2h4.2z" />,
}
export const Icon = ({ name }: { name: keyof typeof ICONS }) => <svg className="icon" viewBox="0 0 16 16" aria-hidden>{ICONS[name]}</svg>

export function Menu({ label, className, up, children, content }: { label: string; up?: boolean; className?: string; children: ReactNode; content: { name: string; keys?: string; disabled?: boolean; run: () => void }[] }) {
  const [open, setOpen] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (!open) return
    const away = (e: Event) => !root.current?.contains(e.target as Node) && setOpen(false)
    addEventListener('pointerdown', away, true)
    return () => removeEventListener('pointerdown', away, true)
  }, [open])
  return (
    <div className="menu" ref={root} onKeyDown={(e) => e.key === 'Escape' && setOpen(false)}>
      <button className={className} aria-label={label} title={label} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen(!open)}>{children}</button>
      {open && (
        <div role="menu" className={up ? 'popup up' : 'popup'}>
          {content.map((c) => (
            <button role="menuitem" key={c.name} disabled={c.disabled} onClick={() => { setOpen(false); c.run() }}>
              {c.name}{c.keys && <kbd>{c.keys}</kbd>}
            </button>
          ))}
        </div>
      )}
    </div>
  )
}

const point = (turn: number, r: number) => {
  const a = (turn * 270 - 225) * (Math.PI / 180)
  return `${(16 + r * Math.cos(a)).toFixed(2)} ${(16 + r * Math.sin(a)).toFixed(2)}`
}
const arc = (from: number, to: number) => {
  const [a, b] = from < to ? [from, to] : [to, from]
  return `M${point(a, 13)}A13 13 0 ${(b - a) * 270 > 180 ? 1 : 0} 1 ${point(b, 13)}`
}

/** Drag up or down to turn; hold Shift for fine control; double-click to reset. */
export function Knob({ label, text, value, min, max, reset, log, small, color, show, onChange }: {
  label: string; /** Shown instead of a long label. */ text?: string; value: number; min: number; max: number; reset: number; log?: boolean; small?: boolean; color?: string
  show: (v: number) => string; onChange: (v: number) => void
}) {
  const drag = useRef<{ y: number; at: number } | null>(null)
  const [turning, setTurning] = useState(false)
  const toTurn = (v: number) => (log ? Math.log(v / min) / Math.log(max / min) : (v - min) / (max - min))
  const at = Math.min(1, Math.max(0, toTurn(value)))
  const set = (turn: number) => {
    const t = Math.min(1, Math.max(0, turn))
    onChange(Math.min(max, Math.max(min, log ? min * (max / min) ** t : min + t * (max - min))))
  }
  const down = (e: PointerEvent) => {
    if (e.button !== 0) return
    e.currentTarget.setPointerCapture(e.pointerId)
    drag.current = { y: e.clientY, at }
    setTurning(true)
  }
  const move = (e: PointerEvent) => {
    const d = drag.current
    if (!d || e.clientY === d.y) return
    // Accumulate, so pressing Shift partway does not make the knob jump.
    d.at = Math.min(1, Math.max(0, d.at + (d.y - e.clientY) / (e.shiftKey ? 700 : 150)))
    d.y = e.clientY
    set(d.at)
  }
  const up = () => {
    if (drag.current) void endGesture()
    drag.current = null
    setTurning(false)
  }
  const key = (e: KeyboardEvent) => {
    const next = { ArrowUp: at + 0.02, ArrowRight: at + 0.02, ArrowDown: at - 0.02, ArrowLeft: at - 0.02, PageUp: at + 0.1, PageDown: at - 0.1, Home: 0, End: 1 }[e.key]
    if (next === undefined) return
    e.preventDefault()
    e.stopPropagation()
    set(next)
  }
  // A control with a middle, such as pan, fills outwards from it.
  const origin = min < 0 ? toTurn(0) : 0
  return (
    <div className={small ? 'knob small' : 'knob'} role="slider" tabIndex={0} aria-label={label} aria-valuemin={min} aria-valuemax={max} aria-valuenow={value}
      aria-valuetext={show(value)} title={`${label}: ${show(value)}. Double-click to reset.`} onPointerDown={down} onPointerMove={move} onPointerUp={up}
      onLostPointerCapture={up} onKeyDown={key} onKeyUp={endGesture} onDoubleClick={() => { onChange(reset); void endGesture() }}>
      <svg viewBox="0 0 32 32" aria-hidden>
        <path className="rail" d={arc(0, 1)} />
        {Math.abs(at - origin) > 0.004 && <path className="fill" d={arc(origin, at)} style={{ stroke: color }} />}
        <circle className="cap" cx="16" cy="16" r="9" />
        <path className="mark" d={`M${point(at, 4)}L${point(at, 8.2)}`} />
      </svg>
      {!small && <span>{turning ? show(value) : (text ?? label)}</span>}
    </div>
  )
}
