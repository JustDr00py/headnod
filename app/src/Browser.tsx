import { type PointerEvent, useEffect, useRef, useState } from 'react'
import { layerDrop, MAX_LAYERS } from './LayerPanel'
import { dragLeave, dragOver, dropSounds } from './drop'
import { call, type Channel, type Listing, update, withFile } from './store'
import { Icon } from './ui'

const isInstrument = (file: string) => /\.sfz$/i.test(file)

export function Browser({ song, addToSong, focused }: { song: boolean; addToSong: (path: string) => void; focused?: Channel | undefined }) {
  const [list, setList] = useState<Listing | null>(null)
  const [dragged, setDragged] = useState<{ name: string; x: number; y: number; action: string } | null>(null)
  const press = useRef<{ name: string; x: number; y: number; moved: boolean } | null>(null)
  const show = (l: Listing | null | undefined) => {
    if (!l) return
    localStorage.setItem('folder', l.path)
    setList(l)
  }
  const open = async (path: string) => show(await call<Listing>('browse', { path }))
  useEffect(() => {
    const last = localStorage.getItem('folder')
    if (last) void open(last)
  }, [])

  const full = (file: string) => `${list!.path}/${file}`
  const add = (file: string) => (song ? addToSong(full(file)) : void withFile(file, () => update('add_file', { path: full(file) })))
  const hear = (file: string) => void withFile(file, () => call('preview_file', { path: full(file) }))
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
        <h2>Sounds</h2>
        <button title="Choose a sample folder" onClick={async () => show(await call<Listing | null>('pick_sample_folder'))}>Choose…</button>
      </header>
      <p>{!list && 'Choose a folder of sounds or SFZ instruments. '}{song ? 'Click to hear a sound. Drag it onto a lane, or press +, to add it to the song.' : 'Click to hear a sound. Drag it onto a row to replace or layer that sound, or below the rows to add it.'}</p>
      {list && (
        <ul>
          {list.parent && <li><button onClick={() => open(list.parent!)}>↑ Up a folder</button></li>}
          {list.folders.map((f) => <li key={`d${f}`}><button onClick={() => open(`${list.path}/${f}`)}>▸ {f}</button></li>)}
          {list.files.map((f) => (
            <li key={`f${f}`}>
              <button data-file={f} onPointerDown={(e) => {
                if (e.button !== 0) return
                e.currentTarget.setPointerCapture(e.pointerId)
                press.current = { name: f, x: e.clientX, y: e.clientY, moved: false }
              }} onPointerMove={move} onPointerUp={up} onPointerCancel={cancel} onKeyDown={(e) => e.key === 'Enter' && hear(f)}>{f}{isInstrument(f) && <small>instrument</small>}</button>
              {!song && focused && <button className="add swap" aria-label={`Replace ${focused.name} with ${f}`} title={`Replace ${focused.name} with this`}
                onClick={() => withFile(f, () => update('replace_sound', { channel: focused.id, path: full(f) }))}>⇄</button>}
              {!song && !isInstrument(f) && focused?.sample && !focused.synth && focused.layers.length + 1 < MAX_LAYERS && <button className="add swap" aria-label={`Layer ${f} on ${focused.name}`}
                title={`Layer this on ${focused.name}`} onClick={() => layerDrop(focused.id, [full(f)])}><Icon name="layers" /></button>}
              <button className="add" aria-label={`Add ${f}`} title={song ? 'Add to the song' : 'Add to the beat'} onClick={() => add(f)}>+</button>
            </li>
          ))}
          {!list.folders.length && !list.files.length && <li>No sounds here.</li>}
        </ul>
      )}
      {dragged && <div className="dragged" style={{ top: dragged.y + 8, ...(dragged.x > innerWidth - 240 ? { right: innerWidth - dragged.x + 8 } : { left: dragged.x + 12 }) }}>{dragged.name}{dragged.action && <small>{dragged.action}</small>}</div>}
    </aside>
  )
}
