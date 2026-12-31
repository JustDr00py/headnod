import { useEffect, useState } from 'react'
import { Dialog } from './Safety'
import { browseTo, call, LIBRARY, type Own, type Pack } from './store'

const mb = (bytes: number) => `${Math.max(1, Math.round(bytes / 1e6))} MB`

const many = (n: number, word: string) => (n ? `${n} ${word}${n === 1 ? '' : 's'}` : '')
/** The kind of what the user added. */
const YOURS = 'Yours'

/** Adds a file, a folder or what a link leads to, and shows it. Returns whether that worked. */
export async function addOwn(source: { path: string } | { link: string }, failed?: (error: string) => void) {
  const name = await call<string | null>('add_own', source, failed)
  if (name) browseTo(`${LIBRARY}/own/${name}`)
  return !!name
}

/** What the user added, and ways to add more. */
function Yours({ setProblem }: { setProblem: (p: string | null) => void }) {
  const [list, setList] = useState<{ own: Own[]; received: number | null }>({ own: [], received: null })
  const [link, setLink] = useState('')
  const [adding, setAdding] = useState(false)
  const [sure, setSure] = useState<string | null>(null)
  const load = async () => setList((await call<typeof list>('own_sounds')) ?? { own: [], received: null })
  const busy = adding || list.received !== null
  useEffect(() => {
    void load()
  }, [])
  useEffect(() => {
    if (!busy) return
    const timer = setInterval(load, 400)
    return () => clearInterval(timer)
  }, [busy])
  const add = async (source: { path: string } | { link: string }) => {
    setProblem(null)
    setAdding(true)
    await addOwn(source, setProblem)
    setAdding(false)
    await load()
  }
  const pick = async (folder: boolean) => {
    const path = await call<string | null>('pick_own', { folder }, setProblem)
    if (path) await add({ path })
  }
  return <>
    <form className="yours" onSubmit={(e) => { e.preventDefault(); if (link.trim() && !busy) void add({ link }) }}>
      <input aria-label="Link to sounds" placeholder="https:// link to a ZIP file, a SoundFont or a GitHub page" value={link} disabled={busy} onChange={(e) => setLink(e.target.value)} />
      <button disabled={busy || !link.trim()}>Add link</button>
      <button type="button" disabled={busy} onClick={() => pick(false)}>Add file…</button>
      <button type="button" disabled={busy} onClick={() => pick(true)}>Add folder…</button>
    </form>
    {busy && <p role="status" className="adding">{list.received ? `Adding… ${mb(list.received)} downloaded` : 'Adding…'} <button className="quiet" onClick={() => call('cancel_own')}>Cancel</button></p>}
    <ul>
      {list.own.map((o) => (
        <li key={o.name} data-own={o.name}>
          <div>
            <b>{o.name}</b>
            <span>{[many(o.instruments, 'instrument'), many(o.sounds, 'sound file'), mb(o.size)].filter(Boolean).join(' · ')}</span>
            {sure === o.name && o.used && <span className="problem">This project plays it, and will be silent there the next time you open it.</span>}
          </div>
          <button className="quiet" aria-label={sure === o.name ? `Yes, remove ${o.name}` : `Remove ${o.name}`} onBlur={() => setSure(null)}
            onClick={async () => {
              if (sure !== o.name) return setSure(o.name)
              setSure(null)
              await call('remove_own', { name: o.name }, setProblem)
              await load()
            }}>{sure === o.name ? 'Remove it?' : 'Remove'}</button>
          <button className="on" aria-label={`Show ${o.name}`} onClick={() => browseTo(`${LIBRARY}/own/${o.name}`)}>Show</button>
        </li>
      ))}
      {!list.own.length && <li><div><span className="about">Nothing yet. Add SFZ instruments, SoundFonts or folders of samples that you found or bought. They are copied here, so you can delete the original.</span></div></li>}
    </ul>
  </>
}

/** Free instruments to download. */
export function Library({ onClose }: { onClose: () => void }) {
  const [packs, setPacks] = useState<Pack[]>([])
  const [group, setGroup] = useState('All')
  const [sure, setSure] = useState<string | null>(null)
  const [problem, setProblem] = useState<string | null>(null)
  const load = async () => setPacks((await call<Pack[]>('library')) ?? [])
  const busy = packs.some((p) => p.received !== null)
  useEffect(() => {
    void load()
  }, [])
  useEffect(() => {
    if (!busy) return
    const timer = setInterval(load, 400)
    return () => clearInterval(timer)
  }, [busy])
  const run = async (name: string, id: string) => {
    setSure(null)
    setProblem(null)
    // Shown here, because the usual place for errors is behind this window.
    await call(name, { id }, setProblem)
    await load()
  }
  const groups = ['All', ...new Set(packs.map((p) => p.group)), YOURS]
  return (
    <Dialog title="Sound Library" className="library" onClose={onClose}>
      <p>Free instruments from the SFZ community and FreePats. Each one is downloaded from GitHub only when you press Install.</p>
      <div className="chips" role="group" aria-label="Kind of instrument">
        {groups.map((g) => <button key={g} aria-pressed={g === group} onClick={() => { setGroup(g); setProblem(null) }}>{g}</button>)}
      </div>
      {problem && <p className="problem" role="alert">{problem}</p>}
      {group === YOURS ? <Yours setProblem={setProblem} /> : <ul>
        {packs.filter((p) => group === 'All' || p.group === group).map((p) => (
          <li key={p.id} data-pack={p.id}>
            <div>
              <b>{p.title}</b>
              <span className="about">{p.about}</span>
              <span>{p.installed ? `${mb(p.size)} on disk` : `${mb(p.download)} to download, ${mb(p.size)} on disk`} · {p.credit} · <i>{p.licence}</i></span>
              {p.error && <span className="problem" role="alert">{p.error}</span>}
              {sure === p.id && p.used && <span className="problem">This project plays it, and will be silent there the next time you open it.</span>}
            </div>
            {p.received !== null ? <>
              {p.received < p.download ? <progress aria-label={`Downloading ${p.title}`} max={p.download} value={p.received} /> : <span role="status">Checking…</span>}
              <button className="quiet" aria-label={`Cancel ${p.title}`} onClick={() => run('cancel_pack', p.id)}>Cancel</button>
            </> : p.installed ? <>
              <button className="quiet" aria-label={sure === p.id ? `Yes, remove ${p.title}` : `Remove ${p.title}`} onBlur={() => setSure(null)}
                onClick={() => (sure === p.id ? run('remove_pack', p.id) : setSure(p.id))}>{sure === p.id ? 'Remove it?' : 'Remove'}</button>
              <button className="on" aria-label={`Show ${p.title}`} onClick={() => browseTo(`${LIBRARY}/${p.id}`)}>Show</button>
            </> : <button aria-label={`Install ${p.title}`} onClick={() => run('install_pack', p.id)}>{p.error ? 'Try again' : 'Install'}</button>}
          </li>
        ))}
      </ul>}
      <footer>
        <p>{group === YOURS ? 'Check the licence of what you add before you share music made with it.' : 'You can use all of these in your music. For the CC BY ones, name the maker when you share it.'}</p>
        <button onClick={onClose}>Done</button>
      </footer>
    </Dialog>
  )
}
