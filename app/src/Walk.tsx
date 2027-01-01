import { useEffect, useRef, useState } from 'react'
import { Line } from './GuideLine'
import type { Place } from './guide'
import { togglePanel, update, useStore } from './store'
import { onTransport } from './transport'
import { advance, dismissInvitation, isEmpty, setDone, STEPS, useWalk } from './walk'

/** Opens the demo in Song, where playing starts at its beginning. The user may rather keep what is open. */
export async function openDemo() {
  const before = useStore.getState().view?.project.patterns
  await update('new_project', { demo: true })
  const now = useStore.getState().view?.project
  if (now?.song.clips.length && now.patterns !== before && now.name === 'Boom bap demo') await update('set_song', { song: true })
}

/** Starts with an empty beat. Nothing starts if the user would rather keep what is open. */
async function begin(visit: (place: Place) => void) {
  const project = () => useStore.getState().view!.project
  if (!isEmpty(project())) await update('new_project', { demo: false })
  if (!isEmpty(project())) return
  useWalk.setState({ exported: false })
  useStore.setState({ tool: 'steps' })
  setDone(0)
  visit('Beat')
}

export function Walk({ visit, next }: { visit: (place: Place) => void; next?: { title: string; open: () => void } | undefined }) {
  const view = useStore((s) => s.view)!
  const { done, exported } = useWalk()
  const [playing, setPlaying] = useState(false)
  const current = done === null ? null : STEPS[done] ?? null
  const here = useRef<HTMLLIElement>(null)
  useEffect(() => onTransport((t) => setPlaying(t.playing)), [])
  useEffect(() => {
    if (done === null) return
    const now = advance(done, { view, playing, exported })
    if (now === done) return
    const { tool } = useStore.getState()
    if (STEPS.slice(done, now).some((s) => s.tool === tool)) useStore.setState({ tool: 'steps' })
    setDone(now)
  }, [view, playing, exported, done])
  useEffect(() => {
    useWalk.setState({ showing: current })
    here.current?.scrollIntoView({ block: 'nearest' })
    // As a style sheet, because what it points at may only appear later.
    const sheet = new CSSStyleSheet()
    if (current?.at) sheet.replaceSync(`${current.at} { outline: 2px solid var(--cream); outline-offset: 2px; }`)
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet]
    return () => {
      document.adoptedStyleSheets = document.adoptedStyleSheets.filter((s) => s !== sheet)
      useWalk.setState({ showing: null })
    }
  }, [current])

  if (done === null) return (
    <section className="walk">
      <p>Make a boom bap beat from nothing, in {STEPS.length} small steps. Headnod shows you where to click and ticks off what you have done. It takes about ten minutes.</p>
      <button className="on" onClick={() => void begin(visit)}>Start</button>
      <p>Or hear where this can go first:</p>
      <button onClick={() => void openDemo()}>Open the demo</button>
    </section>
  )
  return (
    <section className="walk">
      <p role="status">{current ? `Step ${done + 1} of ${STEPS.length}` : 'That is a whole song, from nothing. Well done.'}</p>
      <ol>
        {STEPS.map((s, i) => (
          <li key={s.title} ref={i === done ? here : undefined} className={i < done ? 'done' : i === done ? 'now' : ''} aria-current={i === done ? 'step' : undefined}>
            <h3><span aria-label={i < done ? 'Done' : undefined}>{i < done ? '✓' : i + 1}</span>{s.title}</h3>
            {i === done && <>
              <ul>{s.lines.map((l) => <Line key={l} text={l} />)}</ul>
              <button className="quiet" onClick={() => setDone(done + 1)}>Skip this step</button>
            </>}
          </li>
        ))}
      </ol>
      {!current && <p>To see how a longer song is put together, open the demo and look at it in <b>Song</b>.</p>}
      {!current && <button onClick={() => void openDemo()}>Open the demo</button>}
      {!current && next && <button className="next" onClick={next.open}>Next: {next.title}</button>}
      <button className="quiet" onClick={() => setDone(null)}>Start over</button>
    </section>
  )
}

/** Asks newcomers whether they want to be shown around. */
export function Invitation() {
  const empty = useStore((s) => !!s.view && isEmpty(s.view.project))
  const guide = useStore((s) => s.panels.guide)
  const { invited, done } = useWalk()
  if (!empty || guide || invited || done !== null) return null
  return (
    <div className="invitation" role="note">
      <span>New here?</span>
      <button onClick={() => {
        dismissInvitation()
        localStorage.setItem('chapter', 'start')
        togglePanel('guide')
      }}>Make a beat step by step</button>
      <button onClick={() => {
        dismissInvitation()
        void openDemo()
      }}>Hear a finished one</button>
      <button className="quiet" aria-label="Hide this" title="Hide this" onClick={dismissInvitation}>×</button>
    </div>
  )
}
