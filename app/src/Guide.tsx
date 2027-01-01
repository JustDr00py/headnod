import { getVersion } from '@tauri-apps/api/app'
import { useEffect, useRef, useState } from 'react'
import { GUIDE, lookUp, type Place, type Section } from './guide'
import { Line } from './GuideLine'
import { togglePanel } from './store'
import { Walk } from './Walk'

const Part = ({ section, from }: { section: Section; from?: string }) => (
  <section>
    <h3>{section.title}{from && <small>{from}</small>}</h3>
    <ul>{section.lines.map((l) => <Line key={l} text={l} />)}</ul>
  </section>
)

/** Sits beside the editors, so that they can be used while reading. */
export function Guide({ visit }: { visit: (place: Place) => void }) {
  const [id, setId] = useState(() => localStorage.getItem('chapter') ?? '')
  const [query, setQuery] = useState('')
  const [version, setVersion] = useState('')
  const root = useRef<HTMLElement>(null)
  const page = useRef<HTMLDivElement>(null)
  const at = Math.max(0, GUIDE.findIndex((c) => c.id === id))
  const chapter = GUIDE[at]!
  const next = GUIDE[at + 1]
  const found = lookUp(query)
  // Not the search field, so that Space still plays.
  useEffect(() => root.current?.focus(), [])
  useEffect(() => void getVersion().then(setVersion, () => {}), [])
  useEffect(() => page.current?.scrollTo(0, 0), [id, query])
  const open = (to: string) => {
    localStorage.setItem('chapter', to)
    setId(to)
    setQuery('')
  }
  return (
    <aside className="guide" aria-label="Guide" ref={root} tabIndex={-1} onKeyDown={(e) => {
      if (e.key !== 'Escape') return
      if (query) setQuery('')
      else togglePanel('guide')
    }}>
      <header>
        <strong>Guide</strong>
        <button className="quiet" title="Close (F1)" onClick={() => togglePanel('guide')}>Close</button>
      </header>
      <input type="search" aria-label="Search the guide" placeholder="Search the guide" value={query} onChange={(e) => setQuery(e.target.value)} />
      {!query.trim() && <select aria-label="Chapter" value={chapter.id} onChange={(e) => open(e.target.value)}>
        {GUIDE.map((c, i) => <option key={c.id} value={c.id}>{i + 1}. {c.title}</option>)}
      </select>}
      <div className="page" ref={page}>
        {query.trim() ? <>
          {found.map(({ chapter: c, section }) => <Part key={`${c.id} ${section.title}`} section={section} from={c.title} />)}
          {!found.length && <p>Nothing here matches. Try fewer or shorter words.</p>}
        </> : chapter.id === 'start' ? <Walk visit={visit} next={next && { title: next.title, open: () => open(next.id) }} /> : <>
          {chapter.go && <button onClick={() => visit(chapter.go!.place)}>{chapter.go.label}</button>}
          {chapter.sections.map((s) => <Part key={s.title} section={s} />)}
          {next && <button className="next" onClick={() => open(next.id)}>Next: {next.title}</button>}
        </>}
      </div>
      <footer>Headnod {version} · free software, GPL 3 or later</footer>
    </aside>
  )
}
