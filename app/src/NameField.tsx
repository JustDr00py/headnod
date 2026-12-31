import { type CSSProperties, useEffect, useRef } from 'react'
import { type Command, edit, type Named, useStore } from './store'

const MOST = 40

const renamed = (kind: Named, id: number, name: string): Command =>
  kind === 'pattern' ? { type: 'renamePattern', pattern: id, name } : kind === 'channel' ? { type: 'renameChannel', channel: id, name } : { type: 'renameTrack', track: id, name }

/** Takes the place of a name while it is typed. */
export function NameField({ kind, id, name, style }: { kind: Named; id: number; name: string; style?: CSSProperties }) {
  // Sounds are named after their files, which can be longer than what may be typed.
  const shown = name.slice(0, MOST)
  const field = useRef<HTMLInputElement>(null)
  useEffect(() => {
    // The page takes no focus in the moment that the action search closes, so this waits for the next picture.
    const next = requestAnimationFrame(() => field.current?.focus())
    return () => cancelAnimationFrame(next)
  }, [])
  const done = (typed?: string) => {
    // Taking the field away also blurs it, which must not count twice.
    if (useStore.getState().renaming !== `${kind}${id}`) return
    useStore.setState({ renaming: null })
    const wanted = typed?.trim()
    if (wanted && wanted !== shown.trim()) void edit(renamed(kind, id, wanted))
  }
  return (
    <input ref={field} className="naming" aria-label={`${{ pattern: 'Pattern', channel: 'Row', track: 'Track' }[kind]} name`} maxLength={MOST} defaultValue={shown} style={style}
      onFocus={(e) => e.target.select()} onBlur={(e) => done(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === 'Enter') done(e.currentTarget.value)
        else if (e.key === 'Escape') done()
        else return
        e.stopPropagation()
      }} />
  )
}
