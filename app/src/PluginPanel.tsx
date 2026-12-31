import { listen } from '@tauri-apps/api/event'
import { useEffect, useRef, useState } from 'react'
import { Automatable } from './Automatable'
import { pluginOf, pluginOwner } from './controls'
import { call, type Channel, edit, type Plugin, type PluginKind, type PluginSetting, type Project, type Trouble, update, useStore, type View } from './store'
import { Knob } from './ui'

/** More settings than this at once would be slow, and hard to look through. */
const MOST = 80

export const openPlugin = (owner: number | null) => useStore.setState({ plugin: owner, eq: null })

/** Opens a plugin's own window, or brings it to the front. */
export const showPlugin = (owner: number) => call('show_plugin', { owner })

/** Every value of a setting that has only a few. Those are chosen from a list. */
const choices = (s: PluginSetting) => (s.stepped && s.max - s.min <= 64 ? Array.from({ length: s.max - s.min + 1 }, (_, i) => s.min + i) : [])

/** Adds a channel that a plugin plays, and selects it so that its settings can be found. */
export async function addInstrument({ id, name }: PluginKind) {
  await edit({ type: 'addPluginChannel', id, name })
  const added = useStore.getState().view?.project.channels.at(-1)
  if (added?.plugin?.id === id) await update('focus_channel', { channel: added.id })
}

const describe = (t: Trouble) => (t.state === 'failed' ? `Not playing: ${t.why}.` : t.state === 'missing' ? 'Not on this computer.' : 'Opening…')

/** What to say at the top of the window about plugins that are not playing. */
export function pluginNotice({ project, plugins }: View): string | null {
  const names = (state: Trouble['state']) => [...new Set(Object.entries(plugins).filter(([, t]) => t.state === state).map(([owner]) => pluginOf(project, Number(owner))?.name ?? '?'))]
  const [failed, missing] = [names('failed'), names('missing')]
  if (failed.length) return `Plugins not playing: ${failed.join(', ')}. Everything else plays on.`
  return missing.length ? `Plugins not on this computer: ${missing.join(', ')}. Everything else plays on.` : null
}

/** Opens a plugin's settings, or says why it is not playing. */
function Controls({ owner }: { owner: number }) {
  const trouble = useStore((s) => s.view?.plugins[owner])
  const open = useStore((s) => s.plugin === owner)
  const window = useStore((s) => s.view?.windows.includes(owner))
  if (!trouble) return <>
    {window && <button title="The plugin's own controls, in a window of their own" onClick={() => showPlugin(owner)}>Open window</button>}
    <button aria-expanded={open} title="The plugin's settings as knobs, which you can automate" onClick={() => openPlugin(open ? null : owner)}>{open ? 'Close settings' : 'Settings'}</button>
  </>
  return <>
    <span className={trouble.state === 'opening' ? 'hint' : 'problem'}>{describe(trouble)}</span>
    {trouble.state === 'failed' && <button onClick={() => update('restart_plugin', { owner })}>Open again</button>}
  </>
}

/** A plugin among the effects of a track. */
export const PluginButton = ({ owner, plugin }: { owner: number; plugin: Plugin }) => <div className="pluginButton" data-plugin={plugin.id}><Controls owner={owner} /></div>

/** The plugin that plays a channel. */
export const PluginStrip = ({ owner, plugin }: { owner: number; plugin: Plugin }) => (
  <div className="instrument" role="group" aria-label={`${plugin.name} plugin`}><strong>{plugin.name}</strong><span className="hint">Use Notes to play melodies with it.</span><Controls owner={owner} /></div>
)

/** All settings of one plugin. */
export function PluginPanel({ project, owner, trouble }: { project: Project; owner: number; trouble: Trouble | undefined }) {
  const plugin = pluginOf(project, owner)
  const [info, setInfo] = useState<{ settings: PluginSetting[]; delay: number } | null>(null)
  const [search, setSearch] = useState('')
  const window = useStore((s) => s.view?.windows.includes(owner))
  // What the plugin calls the values it was asked about, and the latest for each setting.
  const [texts, setTexts] = useState<Record<string, string>>({})
  const asking = useRef(false)
  const gone = !plugin
  useEffect(() => { if (gone) openPlugin(null) }, [gone])
  useEffect(() => {
    let current = true
    setInfo(null)
    setTexts({})
    if (!trouble) void call<typeof info>('plugin_info', { owner, read: [] }).then((i) => current && setInfo(i ?? null))
    return () => { current = false }
  }, [owner, plugin?.id, trouble?.state])
  // One setting may change the names and values of others, so it is asked again after a change.
  const values = plugin?.values
  const seen = useRef(values)
  useEffect(() => {
    if (seen.current === values || trouble) return
    const wait = setTimeout(() => {
      // Undo may have put back those that the project no longer mentions.
      const read = Object.keys(seen.current ?? {}).map(Number)
      seen.current = values
      void call<typeof info>('plugin_info', { owner, read }, () => {}).then((i) => {
        if (!i) return
        setInfo((old) => {
          if (old && i.settings.some((s, n) => s.name !== old.settings[n]?.name)) setTexts({})
          return i
        })
      })
    }, 300)
    return () => clearTimeout(wait)
  }, [values, trouble, owner])
  useEffect(() => {
    const key = (e: KeyboardEvent) => { if (e.key === 'Escape' && !document.querySelector('dialog[open], [role=menu]')) openPlugin(null) }
    addEventListener('keydown', key)
    return () => removeEventListener('keydown', key)
  }, [])

  const words = search.toLowerCase().split(/\s+/).filter(Boolean)
  const fits = (s: PluginSetting) => words.every((w) => `${s.group} ${s.name}`.toLowerCase().includes(w))
  const found = info?.settings.filter(fits) ?? []
  const shown = found.slice(0, MOST)
  const now = (s: PluginSetting) => plugin?.values[s.id] ?? s.value
  // Only for what is on the screen, because some plugins are slow to answer.
  const unknown = shown.flatMap((s) => (choices(s).length ? choices(s) : [now(s)]).filter((v) => texts[`${s.id}:${v}`] === undefined).map((v) => [s.id, v] as const)).slice(0, 100)
  useEffect(() => {
    // One question at a time. The answer brings the next one, with whatever changed meanwhile.
    if (!unknown.length || asking.current || trouble) return
    asking.current = true
    void call<string[]>('plugin_text', { owner, values: unknown }, () => {}).then((answers) => {
      asking.current = false
      setTexts((old) => Object.fromEntries([
        ...Object.entries(old).slice(-20000),
        ...unknown.flatMap(([id, value], i) => { const text = answers?.[i] ?? value.toFixed(2); return [[`${id}:${value}`, text], [`${id}`, text]] }),
      ]))
    })
  })
  if (!plugin) return null

  const set = (s: PluginSetting, value: number, gesture: boolean) => edit({ type: 'setPluginValue', owner, setting: s.id, value: s.stepped ? Math.round(value) : value }, gesture)
  const groups = [...new Set(shown.map((s) => s.group))]
  return (
    <section className="plugged" aria-label={`${plugin.name} settings`}>
      <header>
        <strong>{pluginOwner(project, owner) === plugin.name ? '' : `${pluginOwner(project, owner)} · `}{plugin.name}</strong>
        {info && info.delay >= 0.1 && <span className="hint" title="The plugin needs this long to work, so Headnod holds everything else back to keep it together. Keys and inputs that you play are heard that much later too, unless you turn the plugin off.">Adds {info.delay.toFixed(1)} ms</span>}
        {info && info.settings.length > 12 && <input type="search" aria-label="Find a setting" placeholder="Find a setting" value={search} onChange={(e) => setSearch(e.target.value)} />}
        {window && <button onClick={() => showPlugin(owner)}>Open window</button>}
        <button className="quiet" onClick={() => openPlugin(null)}>Close</button>
      </header>
      <div className="settings">
        {trouble ? <p className="hint">{describe(trouble)}</p> : !info ? <p className="hint">Asking the plugin…</p> : !info.settings.length ? <p className="hint">This plugin has no settings.</p> : null}
        {!trouble && groups.map((g) => (
          <section key={g} aria-label={g || 'Settings'}>
            {g && <h3>{g.replaceAll('/', ' · ')}</h3>}
            <div className="knobs">
              {shown.filter((s) => s.group === g).map((s) => {
                const value = now(s)
                const options = choices(s)
                if (options.length) return (
                  <label key={s.id}>{s.name}
                    <select value={Math.round(value)} onChange={(e) => set(s, Number(e.target.value), false)}>
                      {options.map((v) => <option key={v} value={v}>{texts[`${s.id}:${v}`] ?? v}</option>)}
                    </select>
                  </label>
                )
                const knob = <Knob label={s.name} value={value} min={s.min} max={s.max} reset={s.default} show={(v) => texts[`${s.id}:${v}`] ?? texts[s.id] ?? v.toFixed(2)} onChange={(v) => set(s, v, true)} />
                return s.automatable
                  ? <Automatable key={s.id} target={{ type: 'plugin', owner, setting: s.id, name: s.name, min: s.min, max: s.max, default: s.value }}>{knob}</Automatable>
                  : <div className="automatable" key={s.id}>{knob}</div>
              })}
            </div>
          </section>
        ))}
        {info && found.length > MOST && <p className="hint">Showing {MOST} of {found.length} settings. Type above to find the others.</p>}
        {info && info.settings.length > 0 && !found.length && <p className="hint">No setting has that name.</p>}
      </div>
    </section>
  )
}

export const format = (p: PluginKind) => (p.id.startsWith('vst3:') ? 'VST3' : 'CLAP')

/** The plugins on this computer, in the sound browser. */
export function PluginList({ focused }: { focused?: Channel | undefined }) {
  const plugins = useStore((s) => s.plugins)
  const [list, setList] = useState<{ problems: [string, string][]; folders: string[] } | null>(null)
  const [looking, setLooking] = useState(false)
  // Where effects go: the track whose effects are showing, or the sound being worked on.
  const target = useStore((s) => (s.rack === 'master' ? null : (s.rack ?? s.view?.project.channels.find((c) => c.id === s.view!.focus)?.track ?? null)))
  const track = useStore((s) => s.view?.project.mixer.tracks.find((t) => t.id === target)?.name) ?? 'Master'
  useEffect(() => {
    const ask = () => void call<typeof list>('plugins').then((l) => l && setList(l))
    ask()
    const changes = listen('plugins', ask)
    return () => void changes.then((stop) => stop())
  }, [])
  const look = async () => {
    setLooking(true)
    await call('find_plugins')
    setLooking(false)
  }
  const addEffect = async (p: PluginKind) => {
    await edit({ type: 'addPluginEffect', track: target, id: p.id, name: p.name })
    useStore.setState({ rack: target ?? 'master' })
  }
  const row = (p: PluginKind) => (
    <li key={p.id}>
      <span title={`${p.name} ${p.version}`}>{p.name}<small>{[p.vendor, format(p)].filter(Boolean).join(' · ')}</small></span>
      {p.instrument && focused && <button className="add swap" aria-label={`Replace ${focused.name} with ${p.name}`} title={`Replace ${focused.name} with this`}
        onClick={() => edit({ type: 'setPluginChannel', channel: focused.id, id: p.id, name: p.name })}>⇄</button>}
      <button className="add" aria-label={p.instrument ? `Add ${p.name}` : `Add ${p.name} to ${track}`} title={p.instrument ? 'Add to the beat' : `Add to ${track}`}
        onClick={() => (p.instrument ? addInstrument(p) : addEffect(p))}>+</button>
    </li>
  )
  const [instruments, effects] = [plugins.filter((p) => p.instrument), plugins.filter((p) => !p.instrument)]
  return (
    <div className="plugins">
      <button disabled={looking} title="Search the plugin folders again" onClick={look}>{looking ? 'Looking…' : 'Look again'}</button>
      {!plugins.length && <p>No plugins were found. Put them in one of these folders, then look again:</p>}
      {!plugins.length && <ul>{list?.folders.map((f) => <li key={f}><small>{f}</small></li>)}</ul>}
      {instruments.length > 0 && <><h3>Instruments</h3><ul aria-label="Instruments">{instruments.map(row)}</ul></>}
      {effects.length > 0 && <><h3>Effects, for {track}</h3><ul aria-label="Effects">{effects.map(row)}</ul></>}
      {list && list.problems.length > 0 && <><h3>Not usable</h3>{list.problems.map(([file, why]) => <p key={file} className="problem" title={file}>{file.split('/').pop()}: {why}</p>)}</>}
    </div>
  )
}
