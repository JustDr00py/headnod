import { useEffect, useRef, useState } from 'react'
import { call, type Clip, type DeviceInfo, type Track, update, useStore, type View } from './store'
import { onTransport } from './transport'

interface Settings { countIn: boolean; nudge: number; side: string }

function settings(): Settings {
  const usual = { countIn: true, nudge: 0, side: 'both' }
  try {
    return { ...usual, ...JSON.parse(localStorage.getItem('recording') ?? '{}') }
  } catch {
    return usual
  }
}

/** The Record button: notes go into the pattern, and audio goes into the song. */
export function recordPressed(view: View) {
  if (view.taking !== null) return void update('stop')
  if (!view.song) return void update('record', { on: !view.recording })
  if (view.input === null) {
    useStore.setState({ info: 'To record audio, choose an input above the song. To record notes, go to Beat or Notes.' })
    document.querySelector<HTMLElement>('[aria-label="Audio input"]')?.focus()
    return
  }
  const { countIn, nudge } = settings()
  void update('record_audio', { countIn, nudge: nudge / 1000 })
}

/** Records the looped part of an audio clip again. */
export function punchPressed(clip: Clip) {
  const { view } = useStore.getState()
  if (!view) return
  if (view.input === null) {
    useStore.setState({ info: 'To record this part again, first choose an input next to "Record from".' })
    document.querySelector<HTMLElement>('[aria-label="Audio input"]')?.focus()
    return
  }
  const [from, to] = view.cycle ?? [0, 0]
  if (from >= clip.start + clip.length || to <= clip.start) {
    useStore.setState({ info: 'Mark the part to record again: drag along the bar numbers above the clip. Then press Re-record part.' })
    return
  }
  void update('punch_in', { clip: clip.id, from, to, nudge: settings().nudge / 1000 })
}

/** Stops by itself a moment after the part has ended, so that its last sound is caught. */
export function usePunchOut(punch: [number, number] | null, tempo: number) {
  const end = punch && punch[1] + Math.max(960, 4.8 * tempo)
  useEffect(() => {
    if (end === null) return
    let stopped = false
    return onTransport((t) => {
      if (stopped || t.position < end) return
      stopped = true
      void update('stop')
    })
  }, [end])
}

/** Chooses what to record, and shows how loud it is. */
export function RecordBar({ input, taking, hear, tracks }: { input: string | null; taking: boolean; hear: number | null; tracks: Track[] }) {
  const [inputs, setInputs] = useState<DeviceInfo[]>([])
  const [saved, setSaved] = useState(settings)
  const bar = useRef<HTMLDivElement>(null)
  const delay = useRef<HTMLSpanElement>(null)
  const list = async () => setInputs((await call<DeviceInfo[]>('inputs')) ?? [])
  useEffect(() => void list(), [])
  useEffect(() => {
    if (input === null) return
    let level = 0
    let gone = false
    let shown = 0
    return onTransport((t) => {
      level = Math.max(...(t.input ?? [0]), level * 0.9)
      // From -60 dB to 0 dB.
      const lit = Math.min(1, Math.max(0, 1 + (20 * Math.log10(level + 1e-6)) / 60))
      if (bar.current) {
        bar.current.style.transform = `scaleX(${lit})`
        bar.current.style.background = level >= 0.99 ? 'var(--coral)' : level > 0.7 ? '#f2b872' : 'var(--mint)'
      }
      if (delay.current && performance.now() - shown > 500) {
        shown = performance.now()
        delay.current.textContent = t.delay ? `about ${Math.round(t.delay)} ms late` : ''
      }
      if (t.inputFailed && !gone) {
        gone = true
        void (async () => {
          await update('stop')
          await update('set_input', { id: null })
          useStore.setState({ error: 'The audio input stopped working. Check that it is still plugged in, then choose it again.' })
        })()
      }
    })
  }, [input])
  const change = (next: Partial<Settings>) => {
    const all = { ...saved, ...next }
    localStorage.setItem('recording', JSON.stringify(all))
    setSaved(all)
  }
  const choose = async (id: string) => {
    await update('set_input', { id: id === 'off' ? null : id })
    void call('set_side', { side: saved.side })
  }
  const listen = async (value: string) => {
    if (value !== 'off' && hear === null) useStore.setState({ info: 'You can hear yourself now. Wear headphones: through speakers, the microphone picks itself up and howls.' })
    await update('set_hear', { track: value === 'off' ? null : Number(value) })
  }
  const own = (i: DeviceInfo) => i.id.endsWith('.monitor')
  return <>
    <label title="The app only listens while an input is chosen. Use headphones, so the microphone does not pick up the beat.">Record from
      <select className="input" aria-label="Audio input" disabled={taking} value={input ?? 'off'} onPointerDown={list} onChange={(e) => choose(e.target.value)}>
        <option value="off">Nothing</option>
        <option value="">Default input</option>
        {inputs.filter((i) => !own(i)).map((i) => <option key={i.id} value={i.id}>{i.name}</option>)}
        <optgroup label="Sound playing on this computer">
          {inputs.filter(own).map((i) => <option key={i.id} value={i.id}>{i.name.replace('Monitor of ', '')}</option>)}
        </optgroup>
      </select>
    </label>
    {input !== null && <>
      <div className="inputMeter" title="Input level. Aim for the loudest parts to stay out of the red."><div ref={bar} /></div>
      <select aria-label="Input side" title="For one microphone on a two-input interface, pick the side it is plugged into" disabled={taking} value={saved.side}
        onChange={(e) => { change({ side: e.target.value }); void call('set_side', { side: e.target.value }) }}>
        <option value="both">Stereo</option><option value="left">Left / input 1</option><option value="right">Right / input 2</option>
      </select>
      {!input.endsWith('.monitor') && <label title="Plays the input back to you. Through a track, you hear its effects, and new recordings go on that track. The recording itself stays clean.">Hear myself
        <select className="hear" aria-label="Hear myself" value={hear ?? 'off'} onChange={(e) => listen(e.target.value)}>
          <option value="off">Off</option>
          <option value={0}>Plain</option>
          <optgroup label="With the effects of">{tracks.filter((t) => !t.shared).map((t) => <option key={t.id} value={t.id}>{t.name}</option>)}</optgroup>
        </select>
        {hear !== null && <span className="delay" ref={delay} title="How long after you make a sound you hear it. Shorter is better; most people notice from about 15 ms." />}
      </label>}
      <label title="Click for one bar before recording starts"><input type="checkbox" checked={saved.countIn} onChange={(e) => change({ countIn: e.target.checked })} />Count in</label>
      <label title="Moves new takes later, or earlier if negative. Delay is corrected automatically, so this is rarely needed.">Shift
        <input className="shift" type="number" aria-label="Shift takes" min={-500} max={500} value={saved.nudge} onChange={(e) => change({ nudge: Math.max(-500, Math.min(500, Number(e.target.value) || 0)) })} />ms
      </label>
    </>}
  </>
}
