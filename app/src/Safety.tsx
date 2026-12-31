import { type ReactNode, useEffect, useRef, useState } from 'react'
import { call, type Project, type Unsaved, update, type Version, type View } from './store'

const when = (time: number) => new Date(time).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })
const count = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`
const length = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`
/** Enough about a project to recognize it. */
const summary = (p: Project) =>
  `${Math.round(p.tempo)} BPM · ${count(p.channels.length, 'sound')} · ${count(p.patterns.length, 'pattern')} · ${count(p.song.clips.length, 'song clip')}`

export function Dialog({ title, className, onClose, children }: { title: string; className?: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    ref.current?.showModal()
    // Otherwise the first button is focused, which may be the one that deletes.
    ref.current?.querySelector<HTMLElement>('button.on')?.focus()
  }, [])
  return <dialog ref={ref} className={className} aria-label={title} onClose={onClose}><h2>{title}</h2>{children}</dialog>
}

/** Offers work that was not saved because the app stopped unexpectedly. */
export function Recover({ unsaved, onClose }: { unsaved: Unsaved[]; onClose: () => void }) {
  const [sure, setSure] = useState<number | null>(null)
  const recover = async (id: number) => {
    await update('recover', { id })
    onClose()
  }
  return (
    <Dialog title="Unsaved work was found" onClose={onClose}>
      <p>The app closed before this was saved. Recovering it does not change the saved project until you save.</p>
      <ul>
        {unsaved.map((u) => (
          <li key={u.id}>
            <div><b>{u.path?.split('/').pop() ?? `${u.project.name} (never saved)`}</b><span>{when(u.time)}</span><span>{summary(u.project)}</span>{u.recording !== null && <span>With the recording in progress, {length(u.recording)} long</span>}</div>
            <button className="quiet" onBlur={() => setSure(null)} onClick={() => (sure === u.id ? update('forget_unsaved', { id: u.id }) : setSure(u.id))}>
              {sure === u.id ? 'Delete for good?' : 'Delete'}
            </button>
            <button className="on" onClick={() => recover(u.id)}>Recover</button>
          </li>
        ))}
      </ul>
      <footer><button onClick={onClose}>Decide later</button></footer>
    </Dialog>
  )
}

/** Earlier saved states of this project. */
export function Versions({ view, onClose }: { view: View; onClose: () => void }) {
  const [versions, setVersions] = useState<Version[] | null>(null)
  const [name, setName] = useState('')
  // Saving or restoring changes the view, and may add a version.
  useEffect(() => {
    let current = true
    if (view.path) void call<Version[]>('versions').then((v) => current && setVersions(v ?? []))
    return () => { current = false }
  }, [view.path, view.revision])
  const keep = async () => {
    await update('save_version', { name: name.trim() })
    setName('')
  }
  const restore = async (id: string) => {
    await update('restore_version', { id })
    onClose()
  }
  return (
    <Dialog title="Versions" onClose={onClose}>
      {!view.path ? <>
        <p>Every time you save, the app keeps a version you can go back to. Save this project once to begin.</p>
        <footer><button onClick={onClose}>Close</button><button className="on" onClick={() => update('save_project', { saveAs: false })}>Save project…</button></footer>
      </> : <>
        <p>Every save keeps a version. Restoring one can be undone. Older versions are thinned to one a day, but named ones always stay.</p>
        <form onSubmit={(e) => { e.preventDefault(); if (name.trim()) void keep() }}>
          <input aria-label="Version name" placeholder="Name this version, such as “Before the new drums”" maxLength={80} value={name} onChange={(e) => setName(e.target.value)} />
          <button disabled={!name.trim()}>Save version</button>
        </form>
        <ul>
          {versions?.map((v) => (
            <li key={v.id}>
              <div><b>{v.name ?? when(v.time)}</b>{v.name && <span>{when(v.time)}</span>}<span>{summary(v.project)}</span></div>
              <button aria-label={`Restore ${v.name ?? when(v.time)}`} onClick={() => restore(v.id)}>Restore</button>
            </li>
          ))}
          {versions?.length === 0 && <li>No versions yet. Save to make the first one.</li>}
        </ul>
        <footer><button onClick={onClose}>Close</button></footer>
      </>}
    </Dialog>
  )
}
