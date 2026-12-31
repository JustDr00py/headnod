import { type KeyboardEvent, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { type Action, search } from './palette'

/** More than this is quicker to narrow by typing than to scroll through. */
const SHOWN = 60

function recentNames(): string[] {
  try {
    const names: unknown = JSON.parse(localStorage.getItem('recent') ?? '[]')
    return Array.isArray(names) ? names.filter((n) => typeof n === 'string') : []
  } catch {
    return []
  }
}

/** Finds any action by typing part of its name. */
export function Palette({ actions, extra, onClose }: { actions: Action[]; extra: (query: string) => Action[]; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null)
  const list = useRef<HTMLUListElement>(null)
  /** Set once an action is chosen, because the dialog's own close event comes later. */
  const done = useRef(false)
  const [query, setQuery] = useState('')
  const [at, setAt] = useState(0)
  const [recent] = useState(recentNames)
  const found = useMemo(() => [...extra(query), ...search(actions, query, recent)].slice(0, SHOWN), [actions, extra, query, recent])
  const current = Math.min(at, found.length - 1)

  useEffect(() => dialog.current?.showModal(), [])
  useLayoutEffect(() => list.current?.querySelector('[aria-selected=true]')?.scrollIntoView({ block: 'nearest' }), [current, found])

  const run = (action: Action | undefined) => {
    if (!action) return
    localStorage.setItem('recent', JSON.stringify([action.name, ...recent.filter((n) => n !== action.name)].slice(0, 6)))
    done.current = true
    // Gives the keyboard focus back to the editor before the action uses it.
    dialog.current?.close()
    onClose()
    action.run()
  }
  const key = (e: KeyboardEvent) => {
    const step = { ArrowDown: 1, ArrowUp: -1, PageDown: 8, PageUp: -8 }[e.key]
    if (step) setAt(Math.max(0, Math.min(found.length - 1, current + step)))
    else if (e.key === 'Enter') run(found[current])
    else if (e.ctrlKey && e.key.toLowerCase() === 'k') dialog.current?.close()
    else return
    e.preventDefault()
  }

  return (
    <dialog ref={dialog} className="palette" aria-label="Find an action" onClose={() => !done.current && onClose()} onKeyDown={key}
      onPointerDown={(e) => e.target === dialog.current && dialog.current.close()}>
      <input autoFocus role="combobox" aria-label="Find an action" aria-expanded aria-controls="found" aria-activedescendant={found.length ? `found${current}` : undefined}
        placeholder="Type what you want to do, such as “mute snare” or “tempo 92”" value={query} onChange={(e) => { setQuery(e.target.value); setAt(0) }} />
      <ul id="found" role="listbox" aria-label="Actions" ref={list}>
        {found.map((a, i) => (
          <li key={i} id={`found${i}`} role="option" aria-selected={i === current} onPointerMove={() => i !== current && setAt(i)} onClick={() => run(a)}>
            <span>{a.name}</span><small>{a.group}</small>{a.keys && <kbd>{a.keys}</kbd>}
          </li>
        ))}
      </ul>
      {!found.length && <p>Nothing matches. Try fewer or shorter words.</p>}
    </dialog>
  )
}
