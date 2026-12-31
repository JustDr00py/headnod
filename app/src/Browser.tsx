import { useState } from 'react'
import { call, type Listing, update } from './store'

export function Browser() {
  const [list, setList] = useState<Listing | null>(null)
  const show = (l: Listing | null | undefined) => l && setList(l)
  const open = async (path: string) => show(await call<Listing>('browse', { path }))
  return (
    <aside className="browser" aria-label="Sample browser">
      <header>
        <h2>Sounds</h2>
        <button title="Choose a sample folder" onClick={async () => show(await call<Listing | null>('pick_sample_folder'))}>Choose…</button>
      </header>
      {!list && <p>Choose a folder of WAV files. Click a sound to hear it, and press + to add it to your beat.</p>}
      {list && (
        <ul>
          {list.parent && <li><button onClick={() => open(list.parent!)}>↑ Up a folder</button></li>}
          {list.folders.map((f) => <li key={`d${f}`}><button onClick={() => open(`${list.path}/${f}`)}>▸ {f}</button></li>)}
          {list.files.map((f) => (
            <li key={`f${f}`}>
              <button onClick={() => call('preview_file', { path: `${list.path}/${f}` })}
                onDoubleClick={() => update('add_file', { path: `${list.path}/${f}` })}>{f}</button>
              <button className="add" aria-label={`Add ${f}`} title="Add to the beat" onClick={() => update('add_file', { path: `${list.path}/${f}` })}>+</button>
            </li>
          ))}
          {!list.folders.length && !list.files.length && <li>No WAV files here.</li>}
        </ul>
      )}
    </aside>
  )
}
