import { useEffect, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { Browser } from './Browser'
import { computerKeys, setTyping } from './keys'
import { Mixer, Slider } from './Mixer'
import { Roll } from './Roll'
import { Sequencer } from './Sequencer'
import { colorOf } from './song'
import { Song } from './Song'
import { PRESETS } from './presets'
import { call, edit, update, useStore } from './store'
import { onTransport } from './transport'

let playing = false
const toggle = () => (playing ? update('stop') : call('play'))

function shortcut(e: KeyboardEvent) {
  const typing = e.target instanceof HTMLInputElement && e.target.type !== 'range'
  if (e.code === 'Space' && !typing) {
    e.preventDefault()
    if (!e.repeat) void toggle()
    return
  }
  if (!e.ctrlKey || typing) return
  const key = e.key.toLowerCase()
  const action = {
    z: () => update(e.shiftKey ? 'redo' : 'undo'), y: () => update('redo'),
    s: () => update('save_project', { saveAs: e.shiftKey }), o: () => update('open_project'),
    n: () => update('new_project', { demo: false }),
  }[key]
  if (!action) return
  e.preventDefault()
  void action()
}

function Tempo({ value }: { value: number }) {
  const [draft, setDraft] = useState<string | null>(null)
  const commit = () => {
    if (draft !== null && draft !== '' && Number(draft) !== value) void edit({ type: 'setTempo', bpm: Number(draft) })
    setDraft(null)
  }
  return (
    <label>Tempo
      <input type="number" min={20} max={400} value={draft ?? Math.round(value * 100) / 100} onChange={(e) => setDraft(e.target.value)}
        onBlur={commit} onKeyDown={(e) => e.key === 'Enter' && commit()} />
    </label>
  )
}

function PlayButton() {
  const [on, setOn] = useState(false)
  const dropouts = useRef<HTMLSpanElement>(null)
  useEffect(() => onTransport((t) => {
    playing = t.playing
    setOn(t.playing)
    if (dropouts.current) dropouts.current.textContent = t.dropouts ? `⚠ ${t.dropouts}` : ''
  }), [])
  return <>
    <button className="play" onClick={toggle} title="Play or stop (Space)">{on ? '■ Stop' : '▶ Play'}</button>
    <span ref={dropouts} className="warn" title="Audio dropouts since the app opened" />
  </>
}

export function App() {
  const { view, error, typing } = useStore()
  const [rollChannel, openRoll] = useState<number | null>(null)
  const setRollChannel = (channel: number | null) => {
    openRoll(channel)
    if (channel !== null) void update('focus_channel', { channel })
  }
  useEffect(() => {
    void update('view')
    addEventListener('keydown', shortcut)
    const stopKeys = computerKeys()
    const changes = listen('changed', () => update('view'))
    return () => {
      removeEventListener('keydown', shortcut)
      stopKeys()
      void changes.then((stop) => stop())
    }
  }, [])
  if (!view) return error ? <p className="error">{error}</p> : null
  const { project } = view
  const pattern = project.patterns.find((p) => p.id === view.pattern) ?? project.patterns[0]!
  const addSynth = async () => {
    await edit({ type: 'addSynth', name: 'Synth', synth: PRESETS['Round bass']! })
    setRollChannel(useStore.getState().view?.project.channels.at(-1)?.id ?? null)
  }
  const rolled = project.channels.find((c) => c.id === rollChannel)
  const notice = error ?? view.audioError ?? (view.missing.length ? `Missing sounds: ${view.missing.join(', ')}` : null)

  return (
    <div className="app">
      <header className="bar">
        <PlayButton />
        <button className={view.recording ? 'record on' : 'record'} aria-pressed={view.recording} title="Record what you play into this pattern"
          onClick={() => update('record', { on: !view.recording })}>● Rec</button>
        <Tempo value={project.tempo} />
        <label>Swing <Slider label="Swing" value={project.swing} min={0} max={1} reset={0} onChange={(amount) => ({ type: 'setSwing', amount })} /></label>
        <div className="pair">
          <button disabled={!view.canUndo} onClick={() => update('undo')} title="Undo (Ctrl+Z)">Undo</button>
          <button disabled={!view.canRedo} onClick={() => update('redo')} title="Redo (Ctrl+Shift+Z)">Redo</button>
        </div>
        <span className="title">{view.path?.split('/').pop() ?? project.name}{view.dirty && ' •'}</span>
        <button onClick={() => update('new_project', { demo: false })}>New</button>
        <button onClick={() => update('new_project', { demo: true })}>Demo</button>
        <button onClick={() => update('open_project')}>Open</button>
        <button onClick={() => update('save_project', { saveAs: false })} title="Save (Ctrl+S)">Save</button>
      </header>
      {notice && <div className="error" role="alert">{notice}{error && <button onClick={() => useStore.setState({ error: null })}>Dismiss</button>}</div>}
      <Browser />
      <main>
        <nav className="patterns" aria-label="Patterns">
          <div className="pair">
            <button className={view.song ? '' : 'on'} aria-pressed={!view.song} onClick={() => update('set_song', { song: false })}>Beat</button>
            <button className={view.song ? 'on' : ''} aria-pressed={view.song} onClick={() => update('set_song', { song: true })}>Song</button>
          </div>
          {project.patterns.map((p) => (
            <button key={p.id} className={p === pattern ? 'on' : ''} aria-pressed={p === pattern} onClick={() => update('select_pattern', { pattern: p.id })}><span className="swatch" style={{ background: colorOf(p.id) }} />{p.name}</button>
          ))}
          <button onClick={() => edit({ type: 'addPattern', name: `Pattern ${project.patterns.length + 1}` })}>+ New</button>
          <button onClick={() => edit({ type: 'duplicatePattern', pattern: pattern.id })}>Duplicate</button>
          <button disabled={project.patterns.length === 1} onClick={() => edit({ type: 'removePattern', pattern: pattern.id })}>Delete</button>
          <button onClick={addSynth}>+ Synth</button>
          <label>Length
            <select value={pattern.steps} onChange={(e) => edit({ type: 'setPatternSteps', pattern: pattern.id, steps: Number(e.target.value) })}>
              {[...new Set([8, 16, 32, 64, pattern.steps])].sort((a, b) => a - b).map((n) => <option key={n} value={n}>{n} steps</option>)}
            </select>
          </label>
        </nav>
        {view.song ? <Song project={project} pattern={pattern.id} /> : rolled ? (
          <Roll key={`${rolled.id}:${pattern.id}`} channels={project.channels} channel={rolled} pattern={pattern} onChannel={setRollChannel} />
        ) : <>
        <Sequencer channels={project.channels} pattern={pattern} focus={view.focus} onOpenNotes={setRollChannel} />
        <p className="hint">Click or drag to paint steps. Right-drag (or Shift-drag) up or down on a step to set how hard it hits. Press ♪ to edit pitches.</p>
        </>}
      </main>
      <Mixer project={project} />
      <footer className="status">
        <button className={typing ? 'on' : ''} aria-pressed={typing} onClick={() => setTyping(!typing)}
          title="Z to M and Q to U play notes, with black keys on the row above. Press [ or ] to change octave.">⌨ Play with keyboard</button>
        <label title="Move recorded notes onto the nearest step"><input type="checkbox" checked={view.tidy} onChange={(e) => update('set_tidy', { tidy: e.target.checked })} /> Tidy timing</label>
        <span>Playing: {project.channels.find((c) => c.id === view.focus)?.name ?? 'nothing'}</span>
        <span className="midi">{view.keyboards.length ? `MIDI: ${view.keyboards.join(', ')}` : 'No MIDI keyboard connected'}</span>
      </footer>
    </div>
  )
}
