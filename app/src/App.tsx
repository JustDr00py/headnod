import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { useEffect, useRef, useState } from 'react'
import { allActions } from './actions'
import { Browser } from './Browser'
import { sameTarget, targetName } from './controls'
import { dragLeave, dragOver, dropSounds } from './drop'
import { Guide } from './Guide'
import type { Place } from './guide'
import { InstrumentPanel } from './InstrumentPanel'
import { ExternalPanel, synthName } from './ExternalPanel'
import { pluginNotice, PluginPanel, PluginStrip } from './PluginPanel'
import { LayerPanel } from './LayerPanel'
import { computerKeys, setTyping } from './keys'
import { Chop } from './Chop'
import { EditSound } from './EditSound'
import { StepTools } from './StepTools'
import { Mixer } from './Mixer'
import { NameField } from './NameField'
import { PadPanel } from './PadPanel'
import { Palette } from './Palette'
import { type Action, numbered } from './palette'
import { PRESETS } from './presets'
import { Roll } from './Roll'
import { recordPressed, usePunchOut } from './RecordBar'
import { Recover, Versions } from './Safety'
import { EqPanel } from './EqPanel'
import { addOwn, Library } from './Library'
import { MidiDevices } from './MidiDevices'
import { SoundSettings } from './SoundSettings'
import { Sequencer } from './Sequencer'
import { BAR } from './song'
import { Song } from './Song'
import { clock } from './steps'
import { call, edit, type EffectSpec, type Pattern, type PluginKind, type Target, togglePanel, type Unsaved, type View, update, useStore } from './store'
import { patternColor } from './theme'
import { onTransport } from './transport'
import { Icon, Knob, Menu } from './ui'

let playing = false
/** Where the playhead was last seen in the song. */
let songPosition = 0
// Once a knob is linked, there is nothing more to choose.
useStore.subscribe(({ view }, { view: before }) => {
  const target = before?.linking
  if (!target || !view || view.linking) return
  if (view.project.knobs?.some((k) => sameTarget(k.target, target)))
    useStore.setState({ automate: null, info: `The knob now moves ${targetName(view.project, target)}. It takes over once you turn it past where the control is.` })
})
const songBar = () => Math.floor(songPosition / BAR) * BAR
const toggle = () => (playing ? update('stop') : call('play'))
const create = (demo: boolean) => update('new_project', { demo })
interface Report { path: string; outside: string[]; files: number; seconds: number; peak: number }
async function exportAudio(stems: boolean) {
  useStore.setState({ info: 'Exporting… You can keep working.' })
  const r = await call<Report | null>('export', { stems })
  if (!r) return useStore.setState({ info: null })
  const time = `${Math.floor(r.seconds / 60)}:${String(Math.floor(r.seconds % 60)).padStart(2, '0')}`
  const loud = r.peak > 1 ? ' The loudest parts were cut off. Add a limiter to Master, or turn it down, and export again.' : ''
  const without = r.outside.length ? ` Without ${r.outside.join(', ')}, which plays outside of Headnod. Record it into the song to include it.` : ''
  useStore.setState({ info: `Exported ${stems ? `${r.files} tracks` : time} to ${r.path}. Peak ${(20 * Math.log10(r.peak)).toFixed(1)} dB.${loud}${without}` })
}
const save = (saveAs: boolean) => update('save_project', { saveAs })

/** Shows a bar of the song. */
async function goToBar(bar: number) {
  await update('set_song', { song: true })
  await call('seek', { tick: (bar - 1) * BAR })
}
const withNumber = (query: string) => numbered(query, {
  tempo: (bpm) => update('set_tempo', { bpm }), swing: (percent) => edit({ type: 'setSwing', amount: percent / 100 }), bar: goToBar,
})

function shortcut(e: KeyboardEvent) {
  if (document.querySelector('dialog[open]')) return
  if (e.ctrlKey && e.key.toLowerCase() === 'k') {
    e.preventDefault()
    dispatchEvent(new Event('palette'))
    return
  }
  if (e.key === 'F1') {
    e.preventDefault()
    if (!e.repeat) togglePanel('guide')
    return
  }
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
    s: () => save(e.shiftKey), o: () => update('open_project'), n: () => create(false),
  }[key]
  if (!action) return
  e.preventDefault()
  void action()
}

function Tempo({ value }: { value: number }) {
  const [draft, setDraft] = useState<string | null>(null)
  const busy = useRef(false)
  // Shows the new tempo while sounds are stretched to it.
  const commit = async () => {
    if (busy.current) return
    busy.current = true
    if (draft !== null && draft !== '' && Number(draft) !== value) await update('set_tempo', { bpm: Number(draft) })
    busy.current = false
    setDraft(null)
  }
  return (
    <label className="readout" title="Tempo in beats per minute">
      <input type="number" aria-label="Tempo" min={20} max={400} value={draft ?? Math.round(value * 100) / 100} onChange={(e) => setDraft(e.target.value)}
        onBlur={commit} onKeyDown={(e) => e.key === 'Enter' && e.currentTarget.blur()} />
      <small>BPM</small>
    </label>
  )
}

/** A pattern's button, or a field while its name is typed. */
function PatternTab({ pattern, on }: { pattern: Pattern; on: boolean }) {
  const renaming = useStore((s) => s.renaming === `pattern${pattern.id}`)
  const tint = { '--tint': patternColor(pattern.id) }
  if (renaming) return <NameField kind="pattern" id={pattern.id} name={pattern.name} style={tint} />
  return (
    <button className={on ? 'on' : ''} aria-pressed={on} title="Double-click to rename" style={tint} onClick={() => update('select_pattern', { pattern: pattern.id })}
      onDoubleClick={() => useStore.setState({ renaming: `pattern${pattern.id}` })}>{pattern.name}</button>
  )
}

function Transport({ view }: { view: View }) {
  const recording = view.recording || view.taking !== null
  const [on, setOn] = useState(false)
  const position = useRef<HTMLSpanElement>(null)
  const dropouts = useRef<HTMLSpanElement>(null)
  useEffect(() => onTransport((t) => {
    playing = t.playing
    if (t.song) songPosition = t.position
    setOn(t.playing)
    if (position.current) position.current.textContent = clock(t.position)
    if (dropouts.current) dropouts.current.textContent = t.dropouts ? `⚠ ${t.dropouts}` : ''
  }), [])
  return <>
    <button className={on ? 'play running' : 'play'} onClick={toggle} aria-label={on ? 'Stop' : 'Play'} title={`${on ? 'Stop' : 'Play'} (Space)`}><Icon name={on ? 'stop' : 'play'} /></button>
    <button className={recording ? 'record on' : 'record'} aria-label="Record" aria-pressed={recording} title={view.song ? (view.input === null ? 'Record the knobs and faders that you move' : 'Record audio into the song') : 'Record what you play into this pattern'}
      onClick={() => recordPressed(view)}><Icon name="record" /></button>
    <div className="readout wide" title="Bar, beat and step"><span ref={position}>1.1.1</span><small>BAR</small></div>
    <span ref={dropouts} className="warn" title="Audio dropouts. A larger buffer in Sound settings helps." />
  </>
}

export function App() {
  const { view, error, typing, panels, automate, info, effects, library, eq, plugin, chopping, editing } = useStore()
  const [notes, setNotes] = useState(false)
  const [dialog, setDialog] = useState<'recover' | 'versions' | 'sound' | 'midi' | null>(null)
  const [unsaved, setUnsaved] = useState<Unsaved[]>([])
  const [palette, setPalette] = useState<Action[] | null>(null)
  const openPalette = useRef(() => {})
  useEffect(() => {
    const open = () => openPalette.current()
    addEventListener('palette', open)
    return () => removeEventListener('palette', open)
  }, [])
  usePunchOut(view?.punch ?? null, view?.project.tempo ?? 90)
  const found = view?.unsaved ?? 0
  useEffect(() => {
    if (!found) return setUnsaved([])
    void call<Unsaved[]>('unsaved').then((u) => {
      setUnsaved(u ?? [])
      setDialog('recover')
    })
  }, [found])
  useEffect(() => {
    void update('view')
    void call<EffectSpec[]>('effects').then((effects) => effects && useStore.setState({ effects }))
    addEventListener('keydown', shortcut)
    const stopKeys = computerKeys()
    const findPlugins = () => void call<{ found: PluginKind[] }>('plugins').then((l) => l && useStore.setState({ plugins: l.found }))
    findPlugins()
    const plugins = listen('plugins', findPlugins)
    const changes = listen('changed', () => update('view'))
    const installs = listen<string | null>('library', ({ payload }) => payload && !useStore.getState().library && useStore.setState({ info: `${payload} is installed. Find it in Sounds, under Library.` }))
    // Files dragged in from other programs. The position is called physical, but on Linux it is in page pixels.
    const files = getCurrentWebview().onDragDropEvent(({ payload: p }) => {
      if (p.type === 'leave' || document.querySelector('dialog[open]')) return dragLeave()
      const { x, y } = p.position
      if (p.type !== 'drop') return void dragOver(x, y)
      const sounds = p.paths.filter((f) => /\.(wav|flac|ogg|mp3|aiff?|aifc|sfz|sf[23])$/i.test(f))
      // An archive, or something without an ending, which is probably a folder.
      const pack = p.paths.find((f) => /\.(zip|tgz|tar\.gz)$/i.test(f) || !/\.[a-z][a-z0-9]{0,4}$/i.test(f))
      if (!sounds.length && pack) {
        dragLeave()
        useStore.setState({ error: null, info: `Adding ${pack.split('/').pop()} to your library…` })
        void addOwn({ path: pack }).then((done) => useStore.setState({ info: done ? 'Added to your library. Drag its sounds onto the beat, or press +.' : null }))
      } else if (!sounds.length) {
        dragLeave()
        useStore.setState({ error: 'Only sound files (WAV, FLAC, OGG, MP3, AIFF) and instruments (SFZ, SF2, SF3) can be added.' })
      } else if (!dropSounds(sounds, x, y)) useStore.setState({ info: 'Drop sounds on the beat, or on a lane in the song.' })
    })
    return () => {
      void files.then((stop) => stop())
      removeEventListener('keydown', shortcut)
      stopKeys()
      void changes.then((stop) => stop())
      void installs.then((stop) => stop())
      void plugins.then((stop) => stop())
    }
  }, [])
  if (!view || !effects.length) return error ? <p className="error">{error}</p> : null
  const { project } = view
  const pattern = project.patterns.find((p) => p.id === view.pattern) ?? project.patterns[0]!
  const focused = project.channels.find((c) => c.id === view.focus)
  const notice = error ?? view.warning ?? view.audioError ?? (view.missing.length ? `Missing sounds: ${view.missing.join(', ')}` : pluginNotice(view))
  const tab = view.song ? 'Song' : notes && focused ? 'Notes' : 'Beat'
  const show = async (name: string) => {
    setNotes(name === 'Notes')
    await update('set_song', { song: name === 'Song' })
  }
  const openNotes = async (channel: number) => {
    await update('focus_channel', { channel })
    if (view.song) await update('set_song', { song: false })
    setNotes(true)
  }
  const openPattern = async (id: number) => {
    setNotes(false)
    await update('edit_pattern', { pattern: id })
  }
  const addSynth = async (preset: string) => {
    await edit({ type: 'addSynth', name: 'Synth', synth: PRESETS[preset]! })
    const added = useStore.getState().view?.project.channels.at(-1)
    if (added?.synth) await openNotes(added.id)
  }

  const beats = project.channels.filter((c) => !c.timeline)
  const addToSong = (path: string) => void update('add_audio', { path, lane: null, start: songBar() })
  const isAutomated = (target: Target) => project.song.clips.some((c) => c.automation && sameTarget(c.automation.target, target))
  const isLinked = (target: Target) => !!project.knobs?.some((k) => sameTarget(k.target, target))
  const closeControl = () => {
    useStore.setState({ automate: null })
    if (view.linking) void update('link_knob', { target: null })
  }
  const showAutomation = async (target: Target) => {
    useStore.setState({ automate: null })
    if (!isAutomated(target)) await edit({ type: 'addAutomation', target, lane: null, start: songBar(), length: 4 * BAR })
    await show('Song')
  }
  /** Shows the pads, or hides them if they are showing. */
  const showPads = () => {
    if (!panels.pads || tab === 'Beat') togglePanel('pads')
    // The computer keyboard then plays the pads.
    if (!panels.pads) setTyping(false)
    if (tab !== 'Beat') void show('Beat')
  }
  const visit = (place: Place) => {
    if (place === 'library') useStore.setState({ library: true })
    else if (place === 'sound' || place === 'midi' || place === 'versions') setDialog(place)
    else if (place === 'mixer' || place === 'browser') { if (!panels[place]) togglePanel(place) }
    else void show(place)
  }
  const menu = [
    { name: 'New project', keys: 'Ctrl N', run: () => create(false) },
    { name: 'Open…', keys: 'Ctrl O', run: () => update('open_project') },
    { name: 'Save', keys: 'Ctrl S', run: () => save(false) },
    { name: 'Save as…', keys: 'Ctrl Shift S', run: () => save(true) },
    { name: 'Versions…', run: () => setDialog('versions') },
    ...(unsaved.length ? [{ name: 'Recover unsaved work…', run: () => setDialog('recover') }] : []),
    { name: 'Export song as WAV…', run: () => exportAudio(false) },
    { name: 'Export each track as WAV…', run: () => exportAudio(true) },
    { name: 'Sound Library…', run: () => useStore.setState({ library: true }) },
    { name: 'Sound settings…', run: () => setDialog('sound') },
    { name: 'MIDI devices…', run: () => setDialog('midi') },
    { name: 'Guide', keys: 'F1', run: () => { if (!panels.guide) togglePanel('guide') } },
    { name: 'Open the demo', run: () => create(true) },
  ]
  openPalette.current = () => setPalette(allActions(view, { menu, playing, toggle, show, openNotes, addSynth, showAutomation, showPads }))

  return (
    <div className={`app${panels.browser ? ' withBrowser' : ''}${panels.guide ? ' withGuide' : ''}`}>
      <header className="bar">
        <div className="side">
          <Menu label="Project menu" className="project" content={menu}>
            <span>{view.path?.split('/').pop() ?? project.name}</span>
            {view.dirty && <i title="Unsaved changes. A copy is kept in case of a crash." />}
          </Menu>
        </div>
        <div className="deck">
          <Transport view={view} />
          <button className={view.metronome ? 'metronome on' : 'metronome'} aria-label="Metronome" aria-pressed={view.metronome} title="Metronome: clicks on every beat, and is never exported" onClick={() => update('set_metronome', { on: !view.metronome })}><Icon name="metronome" /></button>
          <Tempo value={project.tempo} />
          <Knob label="Swing" value={project.swing} min={0} max={1} reset={0} show={(v) => `${Math.round(v * 100)}%`} onChange={(amount) => edit({ type: 'setSwing', amount }, true)} />
        </div>
        <div className="side end">
          <button className="quiet find" title="Find any action (Ctrl+K)" onClick={() => openPalette.current()}><Icon name="search" />Find an action<kbd>Ctrl K</kbd></button>
          <button className="quiet" disabled={!view.canUndo} aria-label="Undo" onClick={() => update('undo')} title="Undo (Ctrl+Z)"><Icon name="undo" /></button>
          <button className="quiet" disabled={!view.canRedo} aria-label="Redo" onClick={() => update('redo')} title="Redo (Ctrl+Shift+Z)"><Icon name="redo" /></button>
        </div>
      </header>
      {notice && <div className="error" role="alert">{notice}{error && <button onClick={() => useStore.setState({ error: null })}>Dismiss</button>}</div>}
      {!notice && info && <div className="error info" role="status"><span>{info}</span>{!info.startsWith('Exporting') && !info.startsWith('Loading') && <button onClick={() => useStore.setState({ info: null })}>Dismiss</button>}</div>}
      {panels.browser && <Browser song={view.song} addToSong={addToSong} focused={tab === 'Beat' && focused && !focused.timeline ? focused : undefined} />}
      <main>
        <div className="heading">
          <div className="tabs" role="tablist">
            {['Beat', 'Notes', 'Song'].map((t) => <button key={t} role="tab" aria-selected={t === tab} disabled={t === 'Notes' && !focused} onClick={() => show(t)}>{t}</button>)}
          </div>
          <nav className="patterns" aria-label="Patterns">
            {project.patterns.map((p) => <PatternTab key={p.id} pattern={p} on={p === pattern} />)}
          </nav>
          <button className="quiet" aria-label="New pattern" title="New pattern" onClick={() => edit({ type: 'addPattern', name: `Pattern ${project.patterns.length + 1}` })}><Icon name="plus" /></button>
          <Menu label="Pattern actions" className="quiet" content={[
            { name: 'Rename pattern', run: () => useStore.setState({ renaming: `pattern${pattern.id}` }) },
            { name: 'Duplicate pattern', run: () => edit({ type: 'duplicatePattern', pattern: pattern.id }) },
            { name: 'Delete pattern', disabled: project.patterns.length === 1, run: () => edit({ type: 'removePattern', pattern: pattern.id }) },
          ]}><Icon name="more" /></Menu>
          <select aria-label="Pattern length" title="Pattern length" value={pattern.steps} onChange={(e) => edit({ type: 'setPatternSteps', pattern: pattern.id, steps: Number(e.target.value) })}>
            {[...new Set([8, 16, 32, 64, pattern.steps])].sort((a, b) => a - b).map((n) => <option key={n} value={n}>{n} steps</option>)}
          </select>
        </div>
        {tab === 'Song' && <Song project={project} pattern={pattern.id} bar={songBar} input={view.input} taking={view.taking} punch={view.punch} cycle={view.cycle} hear={view.hear} onOpenPattern={openPattern} />}
        {tab === 'Notes' && <Roll key={`${focused!.id}:${pattern.id}`} channels={beats} channel={focused!} pattern={pattern} onChannel={openNotes} onClose={() => setNotes(false)} />}
        {tab === 'Beat' && <>
          <div className="beat">
            <Sequencer tempo={project.tempo} channels={beats} pattern={pattern} focus={view.focus} onOpenNotes={openNotes} onAddSynth={() => addSynth('Round bass')} synths={view.synths} />
            {panels.pads && <PadPanel channels={beats} pads={view.pads} keyboards={view.keyboards} />}
          </div>
          <StepTools channel={beats.find((c) => c.id === view.focus)} swing={project.swing} />
          {focused?.instrument && <InstrumentPanel channel={focused.id} instrument={focused.instrument} />}
          {focused?.external && <ExternalPanel channel={focused} external={focused.external} />}
          {focused?.plugin && <PluginStrip owner={focused.id} plugin={focused.plugin} />}
          {focused?.sample && !focused.synth && !focused.timeline && <LayerPanel channel={focused} />}
        </>}
        {plugin !== null && <PluginPanel key={plugin} project={project} owner={plugin} trouble={view.plugins[plugin]} />}
        {eq !== null && <EqPanel key={eq} project={project} id={eq} />}
      </main>
      {panels.guide && <Guide visit={visit} />}
      {panels.mixer && <Mixer project={project} />}
      {automate && <div className="shade" onPointerDown={closeControl} onContextMenu={(e) => e.preventDefault()}>
        <div className="popup" role="menu" style={{ left: Math.min(automate.x, innerWidth - 260), top: Math.min(automate.y, innerHeight - 100) }} onPointerDown={(e) => e.stopPropagation()}>
          {view.linking ? <p role="status">Turn a knob on your controller to link it to {targetName(project, automate.target)}.</p> : <>
          <button role="menuitem" autoFocus onKeyDown={(e) => e.key === 'Escape' && useStore.setState({ automate: null })} onClick={() => showAutomation(automate.target)}>
            {isAutomated(automate.target) ? 'Show automation in the song' : `Automate ${targetName(project, automate.target)}`}
          </button>
          {isLinked(automate.target)
            ? <button role="menuitem" onClick={() => { void edit({ type: 'unlinkKnob', target: automate.target }); useStore.setState({ automate: null }) }}>Unlink the MIDI knob</button>
            : <button role="menuitem" disabled={!view.keyboards.length} title={view.keyboards.length ? undefined : 'Connect a MIDI controller first'}
              onClick={() => update('link_knob', { target: automate.target })}>Link a MIDI knob</button>}
          </>}
        </div>
      </div>}
      {dialog === 'recover' && unsaved.length > 0 && <Recover unsaved={unsaved} onClose={() => setDialog(null)} />}
      {dialog === 'versions' && <Versions view={view} onClose={() => setDialog(null)} />}
      {dialog === 'midi' && <MidiDevices onClose={() => setDialog(null)} />}
      {dialog === 'sound' && <SoundSettings view={view} toggle={toggle} onClose={() => setDialog(null)} />}
      {editing && <EditSound {...editing} tempo={project.tempo} />}
      {chopping && <Chop {...chopping} view={view} />}
      {library && <Library onClose={() => useStore.setState({ library: false })} />}
      {palette && <Palette actions={palette} extra={withNumber} onClose={() => setPalette(null)} />}
      <footer className="status">
        <button className={panels.browser ? 'on' : ''} aria-pressed={panels.browser} onClick={() => togglePanel('browser')}><Icon name="folder" />Sounds</button>
        <button className={panels.mixer ? 'on' : ''} aria-pressed={panels.mixer} onClick={() => togglePanel('mixer')}><Icon name="mixer" />Mixer</button>
        <button className={panels.pads && tab === 'Beat' ? 'on' : ''} aria-pressed={panels.pads && tab === 'Beat'} title="Play the rows of the beat like a drum machine" onClick={showPads}><Icon name="pads" />Pads</button>
        <button className={typing ? 'on' : ''} aria-pressed={typing} aria-label="Play with keyboard" onClick={() => setTyping(!typing)}
          title="Z to M and Q to U play notes, with black keys on the row above. Press [ or ] to change octave."><Icon name="keys" />Keyboard{typing && focused ? `: ${focused.name}` : ''}</button>
        <label title="Move recorded notes onto the nearest step"><input type="checkbox" checked={view.tidy} onChange={(e) => update('set_tidy', { tidy: e.target.checked })} />Tidy timing</label>
        <button className={panels.guide ? 'help on' : 'help'} aria-pressed={panels.guide} title="How to use Headnod (F1)" onClick={() => togglePanel('guide')}>Guide</button>
        <button className="midi" title="Your keyboards, pads, knobs and synths" onClick={() => setDialog('midi')}>{view.keyboards.length ? `MIDI: ${view.keyboards.map(synthName).join(', ')}` : 'MIDI devices'}</button>
      </footer>
    </div>
  )
}
