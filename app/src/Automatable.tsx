import type { ReactNode } from 'react'
import { sameTarget } from './controls'
import { type Target, useStore } from './store'

/** Adds a right-click "Automate" menu to a control, and marks it once a clip in the song moves it. */
export function Automatable({ target, children }: { target: Target; children: ReactNode }) {
  const on = useStore((s) => !!s.view?.project.song.clips.some((c) => c.automation && sameTarget(c.automation.target, target)))
  return (
    <div className={on ? 'automatable on' : 'automatable'} onContextMenu={(e) => {
      e.preventDefault()
      useStore.setState({ automate: { target, x: e.clientX, y: e.clientY } })
    }}>
      {children}
      {on && <i title="A clip in the song moves this control" />}
    </div>
  )
}
