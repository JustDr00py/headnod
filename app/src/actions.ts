import { addExternal, synthName } from './ExternalPanel'
import { chop } from './Chop'
import { allTargets, feeds, targetName } from './controls'
import { setTyping } from './keys'
import { type Action, localActions } from './palette'
import { addInstrument, openPlugin, showPlugin } from './PluginPanel'
import { PRESETS } from './presets'
import { recordPressed } from './RecordBar'
import { addShared, call, edit, type Effect, setRack, stepPitch, type Target, togglePanel, update, useStore, type View } from './store'

/** What only the app shell can do. */
export interface Shell {
  menu: Omit<Action, 'group'>[]
  playing: boolean
  toggle: () => void
  show: (tab: string) => void
  openNotes: (channel: number) => void
  addSynth: (preset: string) => void
  showAutomation: (target: Target) => void
  showPads: () => void
}

/** Everything the app can do right now, for the command palette. */
export function allActions(view: View, shell: Shell): Action[] {
  const { project } = view
  const { panels, typing, effects } = useStore.getState()
  const plugins = useStore.getState().plugins
  const pattern = project.patterns.find((p) => p.id === view.pattern)
  const beats = project.channels.filter((c) => !c.timeline)
  const all: Action[] = []
  const add = (group: string, name: string, run: () => void, keys?: string) => void all.push({ group, name, run, keys })

  all.push(...localActions())
  add('Transport', shell.playing ? 'Stop' : 'Play', shell.toggle, 'Space')
  add('Transport', view.recording || view.taking !== null ? 'Stop recording' : view.song ? (view.input === null ? 'Record knobs and faders' : 'Record audio') : 'Record notes', () => recordPressed(view))
  add('Transport', `Turn ${view.metronome ? 'off' : 'on'} metronome`, () => update('set_metronome', { on: !view.metronome }))
  if (view.input !== null && !view.input.endsWith('.monitor')) add('Transport', view.hear === null ? 'Hear myself' : 'Stop hearing myself', () => update('set_hear', { track: view.hear === null ? 0 : null }))
  if (view.canUndo) add('Edit', 'Undo', () => update('undo'), 'Ctrl Z')
  if (view.canRedo) add('Edit', 'Redo', () => update('redo'), 'Ctrl Shift Z')
  for (const tab of ['Beat', 'Notes', 'Song']) if (tab !== 'Notes' || view.focus !== null) add('View', `Show ${tab}`, () => shell.show(tab))
  add('View', `${panels.browser ? 'Hide' : 'Show'} sound browser`, () => togglePanel('browser'))
  add('View', `${panels.mixer ? 'Hide' : 'Show'} mixer`, () => togglePanel('mixer'))
  add('View', `${panels.synth ? 'Fold away' : 'Unfold'} synth settings`, () => togglePanel('synth'))
  add('View', `${panels.layers ? 'Fold away' : 'Unfold'} sound layers`, () => togglePanel('layers'))
  add('View', 'Show or hide the drum pads', shell.showPads)
  add('Transport', `${typing ? 'Stop playing' : 'Play'} notes with the computer keyboard`, () => setTyping(!typing))
  add('Transport', `Turn ${view.tidy ? 'off' : 'on'} tidy timing for recording`, () => update('set_tidy', { tidy: !view.tidy }))
  for (const m of shell.menu) all.push({ ...m, group: 'Project' })

  if (pattern) {
    add('Pattern', 'New pattern', () => edit({ type: 'addPattern', name: `Pattern ${project.patterns.length + 1}` }))
    add('Pattern', `Rename ${pattern.name}`, () => useStore.setState({ renaming: `pattern${pattern.id}` }))
    add('Pattern', `Duplicate ${pattern.name}`, () => edit({ type: 'duplicatePattern', pattern: pattern.id }))
    if (project.patterns.length > 1) add('Pattern', `Delete ${pattern.name}`, () => edit({ type: 'removePattern', pattern: pattern.id }))
    for (const steps of [8, 16, 32, 64]) if (steps !== pattern.steps) add('Pattern', `Set ${pattern.name} to ${steps} steps`, () => edit({ type: 'setPatternSteps', pattern: pattern.id, steps }))
  }
  for (const p of project.patterns) if (p !== pattern) add('Pattern', `Go to ${p.name}`, () => update('select_pattern', { pattern: p.id }))

  for (const name of Object.keys(PRESETS)) add('Sound', `Add synth: ${name}`, () => shell.addSynth(name))
  for (const s of view.synths) add('Sound', `Add external synth: ${synthName(s)}`, () => addExternal(s))
  for (const p of plugins) if (p.instrument) add('Sound', `Add plugin: ${p.name}`, () => addInstrument(p))
  for (const c of beats) {
    add('Sound', `Edit ${c.name} notes`, () => shell.openNotes(c.id))
    add('Sound', `${c.muted ? 'Unmute' : 'Mute'} ${c.name} in the beat`, () => edit({ type: 'setChannelMuted', channel: c.id, muted: !c.muted }))
    if (c.plugin) add('Sound', `Open ${c.name} settings`, () => openPlugin(c.id))
    if (view.windows.includes(c.id)) add('Sound', `Open ${c.name} window`, () => showPlugin(c.id))
    add('Sound', `Hear ${c.name}`, () => call('preview_channel', { channel: c.id, pitch: stepPitch(c) }))
    add('Sound', `Rename ${c.name}`, () => {
      shell.show('Beat')
      useStore.setState({ renaming: `channel${c.id}` })
    })
    if (c.sample && !c.synth) add('Sound', `Chop ${c.name} into pieces`, () => chop({ ...c.sample!, channel: c.id }))
    if (c.group === c.id) add('Sound', `Remove all pieces from ${c.name} on`, () => edit({ type: 'removePieces', group: c.id }))
    add('Sound', `Remove ${c.name}`, () => edit({ type: 'removeChannel', channel: c.id }))
  }

  const chain = (track: number | null, name: string, list: Effect[]) => {
    add('Mixer', `Show ${name} effects`, () => setRack(track ?? 'master'))
    for (const e of list) {
      if (e.kind === 'eq') add('Mixer', `Open ${name} EQ`, () => useStore.setState({ eq: e.id, plugin: null }))
      if (e.plugin) add('Mixer', `Open ${name} ${e.plugin.name} settings`, () => openPlugin(e.id))
      if (e.plugin && view.windows.includes(e.id)) add('Mixer', `Open ${name} ${e.plugin.name} window`, () => showPlugin(e.id))
      const label = e.plugin?.name ?? effects.find((s) => s.kind === e.kind)?.label ?? e.kind
      add('Mixer', `${e.on ? 'Bypass' : 'Turn on'} ${name} ${label}`, () => edit({ type: 'setEffectOn', effect: e.id, on: !e.on }))
      add('Mixer', `Remove ${name} ${label}`, () => edit({ type: 'removeEffect', effect: e.id }))
    }
    for (const p of plugins) if (!p.instrument) add('Mixer', `Add plugin ${p.name} to ${name}`, async () => {
      await edit({ type: 'addPluginEffect', track, id: p.id, name: p.name })
      setRack(track ?? 'master')
    })
    for (const s of effects) add('Mixer', `Add ${s.label} to ${name}`, async () => {
      await edit({ type: 'addEffect', track, kind: s.kind })
      setRack(track ?? 'master')
    })
  }
  for (const t of project.mixer.tracks) {
    add('Mixer', `${t.muted ? 'Unmute' : 'Mute'} ${t.name} track`, () => edit({ type: 'setTrackMuted', track: t.id, muted: !t.muted }))
    add('Mixer', `${t.solo ? 'Stop soloing' : 'Solo'} ${t.name} track`, () => edit({ type: 'setTrackSolo', track: t.id, solo: !t.solo }))
    add('Mixer', `Rename ${t.name} track`, () => {
      if (!useStore.getState().panels.mixer) togglePanel('mixer')
      useStore.setState({ renaming: `track${t.id}` })
    })
    chain(t.id, t.name, t.effects)
  }
  chain(null, 'Master', project.mixer.effects)
  for (const s of effects) add('Mixer', `Add shared effect: ${s.label}`, () => addShared(s))
  for (const [from, to] of feeds(project)) {
    const amount = from.sends[to.id] ?? 0
    add('Mixer', amount ? `Stop sending ${from.name} to ${to.name}` : `Send ${from.name} to ${to.name}`, async () => {
      await edit({ type: 'setSend', track: from.id, to: to.id, amount: amount ? 0 : 0.25 })
      setRack(from.id)
    })
  }
  for (const t of project.mixer.tracks) if (t.shared) add('Mixer', `Remove shared ${t.name}`, () => edit({ type: 'removeShared', track: t.id }))

  add('Song', 'Add a lane', () => edit({ type: 'addLane' }))
  project.song.lanes.forEach((l, lane) => add('Song', `${l.muted ? 'Unmute' : 'Mute'} ${l.name}`, () => edit({ type: 'setLaneMuted', lane, muted: !l.muted })))
  for (const target of allTargets(project)) add('Song', `Automate ${targetName(project, target)}`, () => shell.showAutomation(target))
  return all
}
