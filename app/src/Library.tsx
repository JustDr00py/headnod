import { useEffect, useState } from 'react'
import { Dialog } from './Safety'
import { browseTo, call, LIBRARY, type Pack } from './store'

const mb = (bytes: number) => `${Math.max(1, Math.round(bytes / 1e6))} MB`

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
  const groups = ['All', ...new Set(packs.map((p) => p.group))]
  return (
    <Dialog title="Sound Library" className="library" onClose={onClose}>
      <p>Free instruments from the SFZ community. Each one is downloaded from GitHub only when you press Install.</p>
      <div className="chips" role="group" aria-label="Kind of instrument">
        {groups.map((g) => <button key={g} aria-pressed={g === group} onClick={() => setGroup(g)}>{g}</button>)}
      </div>
      {problem && <p className="problem" role="alert">{problem}</p>}
      <ul>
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
      </ul>
      <footer>
        <p>You can use all of these in your music. For the CC BY ones, name the maker when you share it.</p>
        <button onClick={onClose}>Done</button>
      </footer>
    </Dialog>
  )
}
