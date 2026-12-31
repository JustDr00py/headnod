import { useEffect, useRef, useState } from 'react'
import { Dialog } from './Safety'
import { call, type DeviceInfo, update, useStore, type View } from './store'
import { onTransport } from './transport'

const BUFFERS: [number, string][] = [[64, 'shortest delay'], [128, 'short delay'], [256, 'usual'], [512, 'safer'], [1024, 'safest']]

/** Chooses where sound goes and how much is worked out ahead. */
export function SoundSettings({ view, toggle, onClose }: { view: View; toggle: () => void; onClose: () => void }) {
  const { output, buffer } = view.sound
  const error = useStore((s) => s.error)
  const [outputs, setOutputs] = useState<DeviceInfo[] | null>(null)
  const [busy, setBusy] = useState(false)
  const [playing, setPlaying] = useState(false)
  const health = useRef<HTMLSpanElement>(null)
  useEffect(() => void call<DeviceInfo[]>('outputs').then((o) => setOutputs(o ?? [])), [])
  useEffect(() => onTransport((t) => {
    setPlaying(t.playing)
    if (health.current) health.current.textContent = t.dropouts ? `${t.dropouts} dropout${t.dropouts === 1 ? '' : 's'}. Try a larger buffer.` : 'No dropouts'
  }), [])
  const change = async (sound: Partial<View['sound']>) => {
    setBusy(true)
    useStore.setState({ error: null })
    await update('set_sound', { output, buffer, ...sound })
    setBusy(false)
  }
  const locked = busy || view.taking !== null
  const gone = output !== null && outputs !== null && !outputs.some((o) => o.id === output)
  const sizes = BUFFERS.some(([n]) => n === buffer) ? BUFFERS : [...BUFFERS, [buffer, 'custom'] as [number, string]]
  const problem = error ?? view.audioError
  return (
    <Dialog title="Sound settings" onClose={onClose}>
      <label className="setting">Output
        <select aria-label="Sound output" disabled={locked} value={output ?? ''} onChange={(e) => change({ output: e.target.value || null })}>
          <option value="">System default</option>
          {gone && <option value={output}>Chosen output (not connected)</option>}
          {outputs?.map((o) => <option key={o.id} value={o.id}>{o.name}</option>)}
        </select>
      </label>
      <label className="setting">Buffer
        <select aria-label="Buffer size" disabled={locked} value={buffer} onChange={(e) => change({ buffer: Number(e.target.value) })}>
          {sizes.map(([n, about]) => <option key={n} value={n}>{n} samples, {about}</option>)}
        </select>
      </label>
      <p>A smaller buffer lets you hear yourself and your keyboard sooner, but works the computer harder. If the sound crackles, choose a larger one.</p>
      <p className="health"><button disabled={busy} onClick={toggle}>{playing ? 'Stop' : 'Play to test'}</button><span ref={health} role="status" /></p>
      {view.taking !== null && <p>Stop recording to change these.</p>}
      {problem && <p className="problem" role="alert">{problem}</p>}
      <footer><button className="on" onClick={onClose}>Done</button></footer>
    </Dialog>
  )
}
