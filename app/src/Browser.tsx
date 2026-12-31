import { type PointerEvent, useEffect, useRef, useState } from 'react'
import { call, type Listing, update } from './store'

export interface SoundDrop { path: string; x: number; y: number }

export function Browser({ song, addToSong }: { song: boolean; addToSong: (path: string) => void }) {
  const [list, setList] = useState<Listing | null>(null)
  const [dragged, setDragged] = useState<{ name: string; x: number; y: number } | null>(null)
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
  const add = (file: string) => (song ? addToSong(full(file)) : void update('add_file', { path: full(file) }))
  const move = (e: PointerEvent) => {
    const p = press.current
    if (!p || !song) return
    p.moved ||= Math.hypot(e.clientX - p.x, e.clientY - p.y) > 6
    if (p.moved) setDragged({ name: p.name, x: e.clientX, y: e.clientY })
  }
  const up = (e: PointerEvent) => {
    const p = press.current
    press.current = null
    setDragged(null)
    if (!p) return
    if (!p.moved) return void call('preview_file', { path: full(p.name) })
    const detail: SoundDrop = { path: full(p.name), x: e.clientX, y: e.clientY }
    document.elementFromPoint(e.clientX, e.clientY)?.closest('.timeline')?.dispatchEvent(new CustomEvent('sounddrop', { detail }))
  }
  const cancel = () => {
    press.current = null
    setDragged(null)
  }

  return (
    <aside className="browser" aria-label="Sample browser">
      <header>
        <h2>Sounds</h2>
        <button title="Choose a sample folder" onClick={async () => show(await call<Listing | null>('pick_sample_folder'))}>Choose…</button>
      </header>
      <p>{!list && 'Choose a folder of WAV files. '}{song ? 'Click to hear a sound. Drag it onto a lane, or press +, to add it to the song.' : 'Click to hear a sound, and press + to add it to your beat.'}</p>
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
              }} onPointerMove={move} onPointerUp={up} onPointerCancel={cancel} onKeyDown={(e) => e.key === 'Enter' && call('preview_file', { path: full(f) })}>{f}</button>
              <button className="add" aria-label={`Add ${f}`} title={song ? 'Add to the song' : 'Add to the beat'} onClick={() => add(f)}>+</button>
            </li>
          ))}
          {!list.folders.length && !list.files.length && <li>No WAV files here.</li>}
        </ul>
      )}
      {dragged && <div className="dragged" style={{ left: dragged.x + 12, top: dragged.y + 8 }}>{dragged.name}</div>}
    </aside>
  )
}
