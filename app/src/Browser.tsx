import { type PointerEvent, useEffect, useRef, useState } from 'react'
import { PluginList } from './PluginPanel'
import { layerDrop, MAX_LAYERS } from './LayerPanel'
import { dragLeave, dragOver, dropSounds } from './drop'
import { listen } from '@tauri-apps/api/event'
import { call, type Channel, isInstrument, isSoundFont, LIBRARY, type Listing, update, useStore, withFile } from './store'
import { Icon } from './ui'

export function Browser({ song, addToSong, focused }: { song: boolean; addToSong: (path: string) => void; focused?: Channel | undefined }) {
  const [list, setList] = useState<Listing | null>(null)
  const [dragged, setDragged] = useState<{ name: string; x: number; y: number; action: string } | null>(null)
  const press = useRef<{ name: string; x: number; y: number; moved: boolean } | null>(null)
  const [plugins, setPlugins] = useState(() => localStorage.getItem('browsing') === 'plugins')
  const show = (l: Listing | null | undefined) => {
    if (!l) return
    setPlugins(false)
    localStorage.setItem(l.path.startsWith(LIBRARY) ? 'shelf' : 'folder', l.path)
    localStorage.setItem('browsing', l.path)
    setList(l)
  }
  const open = async (path: string) => show(await call<Listing>('browse', { path }))
  const goTo = useStore((s) => s.goTo)
  const at = useRef('')
  at.current = list?.path ?? ''
  useEffect(() => {
    if (!goTo && !plugins) void open(localStorage.getItem('browsing') ?? localStorage.getItem('folder') ?? LIBRARY)
  }, [])
  useEffect(() => {
    if (!goTo) return
    void open(goTo)
    useStore.setState({ goTo: null })
  }, [goTo])
  useEffect(() => {
    // What is installed changed.
    const changes = listen('library', () => at.current.startsWith(LIBRARY) && void open(at.current))
    return () => void changes.then((stop) => stop())
  }, [])
  const shelf = list?.path.startsWith(LIBRARY) ?? false
  const inFont = isSoundFont(list?.path ?? '')
  const label = (name: string) => list?.labels[name] ?? name
  const choose = async () => show(await call<Listing | null>('pick_sample_folder'))
  const folders = () => {
    const last = localStorage.getItem('folder')
    void (last ? open(last) : choose())
  }

  const full = (file: string) => `${list!.path}/${file}`
  const add = (file: string) => (song ? addToSong(full(file)) : void withFile(full(file), () => update('add_file', { path: full(file) }), label(file)))
  const hear = (file: string) => void withFile(full(file), () => call('preview_file', { path: full(file) }), label(file))
  const move = (e: PointerEvent) => {
    const p = press.current
    if (!p) return
    p.moved ||= Math.hypot(e.clientX - p.x, e.clientY - p.y) > 6
    if (p.moved) setDragged({ name: p.name, x: e.clientX, y: e.clientY, action: dragOver(e.clientX, e.clientY) })
  }
  const up = (e: PointerEvent) => {
    const p = press.current
    press.current = null
    setDragged(null)
    if (!p) return
    if (!p.moved) return hear(p.name)
    dropSounds([full(p.name)], e.clientX, e.clientY)
  }
  const cancel = () => {
    press.current = null
    setDragged(null)
    dragLeave()
  }

  return (
    <aside className="browser" aria-label="Sample browser">
      <header>
        <div className="tabs" role="tablist" aria-label="Where to look for sounds">
          <button role="tab" aria-selected={shelf && !plugins} onClick={() => open(LIBRARY)}>Library</button>
          <button role="tab" aria-selected={!shelf && !plugins} onClick={folders}>Folders</button>
          <button role="tab" aria-selected={plugins} onClick={() => {
            localStorage.setItem('browsing', 'plugins')
            setPlugins(true)
          }}>Plugins</button>
        </div>
        {plugins ? null : shelf ? <button title="Download free instruments" onClick={() => useStore.setState({ library: true })}>Get more…</button>
          : <button title="Choose a sample folder" onClick={choose}>Choose…</button>}
      </header>
      {plugins ? <PluginList focused={focused} /> : <>
      <p>{!list && 'Choose a folder of sounds or instruments. '}{song ? 'Click to hear a sound. Drag it onto a lane, or press +, to add it to the song.' : 'Click to hear a sound. Drag it onto a row to replace or layer that sound, or below the rows to add it.'}</p>
      {list && (
        <ul>
          {list.parent && <li><button onClick={() => open(list.parent!)}>↑ {shelf ? 'Whole library' : 'Up a folder'}</button></li>}
          {list.folders.map((f) => <li key={`d${f}`}><button onClick={() => open(`${list.path}/${f}`)}>▸ {label(f)}{isSoundFont(f) && <small>SoundFont</small>}</button></li>)}
          {list.files.map((f) => (
            <li key={`f${f}`}>
              <button data-file={f} onPointerDown={(e) => {
                if (e.button !== 0) return
                e.currentTarget.setPointerCapture(e.pointerId)
                press.current = { name: f, x: e.clientX, y: e.clientY, moved: false }
              }} onPointerMove={move} onPointerUp={up} onPointerCancel={cancel} onKeyDown={(e) => e.key === 'Enter' && hear(f)}>{label(f)}{inFont ? f.startsWith('128-') && <small>drum kit</small> : isInstrument(f) && !shelf && <small>instrument</small>}</button>
              {!song && focused && <button className="add swap" aria-label={`Replace ${focused.name} with ${label(f)}`} title={`Replace ${focused.name} with this`}
                onClick={() => withFile(full(f), () => update('replace_sound', { channel: focused.id, path: full(f) }), label(f))}>⇄</button>}
              {!song && !isInstrument(full(f)) && focused?.sample && !focused.synth && focused.layers.length + 1 < MAX_LAYERS && <button className="add swap" aria-label={`Layer ${f} on ${focused.name}`}
                title={`Layer this on ${focused.name}`} onClick={() => layerDrop(focused.id, [full(f)])}><Icon name="layers" /></button>}
              <button className="add" aria-label={`Add ${label(f)}`} title={song ? 'Add to the song' : 'Add to the beat'} onClick={() => add(f)}>+</button>
            </li>
          ))}
          {!list.folders.length && !list.files.length && <li>No sounds here.</li>}
        </ul>
      )}
      </>}
      {dragged && <div className="dragged" style={{ top: dragged.y + 8, ...(dragged.x > innerWidth - 240 ? { right: innerWidth - dragged.x + 8 } : { left: dragged.x + 12 }) }}>{label(dragged.name)}{dragged.action && <small>{dragged.action}</small>}</div>}
    </aside>
  )
}
