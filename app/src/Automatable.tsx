import type { ReactNode } from 'react'
import { sameTarget } from './controls'
import { type Target, useStore } from './store'

/** Adds a right-click menu to a control, to automate it or link a knob. Marks it once a clip or a knob moves it. */
export function Automatable({ target, children }: { target: Target; children: ReactNode }) {
  const on = useStore((s) => !!s.view?.project.song.clips.some((c) => c.automation && sameTarget(c.automation.target, target)))
  const linked = useStore((s) => !!s.view?.project.knobs?.some((k) => sameTarget(k.target, target)))
  return (
    <div className={on ? 'automatable on' : 'automatable'} onContextMenu={(e) => {
      e.preventDefault()
      useStore.setState({ automate: { target, x: e.clientX, y: e.clientY } })
    }}>
      {children}
      {linked && <i className="linked" title="A knob on your controller moves this" />}
      {on && <i title="A clip in the song moves this control" />}
    </div>
  )
}
