import { type PointerEvent, useEffect, useRef, useState } from 'react'
import { useDropZone } from './drop'
import { PAD_KEYS } from './keys'
import { call, type Channel, togglePanel, update, useStore, type View, withFile } from './store'
import { channelColor } from './theme'
import { onTransport } from './transport'

export const PADS = 16
/** Pads from left to right and top to bottom, with the first one at the bottom left, as on a drum machine. */
const PLACES = [12, 13, 14, 15, 8, 9, 10, 11, 4, 5, 6, 7, 0, 1, 2, 3]
/** Rows of the beat sixteen at a time. The pieces of each chopped loop have pads of their own. */
export function padBanks(channels: Channel[]): { name: string; rows: Channel[] }[] {
  // The beat comes first, even without rows.
  const lists = [undefined, ...new Set(channels.flatMap((c) => c.group ?? []))].map((group) => channels.filter((c) => c.group === group))
  return lists.flatMap((rows) => Array.from({ length: Math.max(1, Math.ceil(rows.length / PADS)) }, (_, i) => rows.slice(i * PADS, (i + 1) * PADS)))
    .map((rows) => ({ name: rows.length ? `${rows[0]!.name} to ${rows.at(-1)!.name}` : 'The beat', rows }))
}
const release = (channel: number) => void call('pad', { channel, velocity: null })

/** Sixteen pads that play the rows of the beat, from the mouse, the computer keyboard or a MIDI controller. */
export function PadPanel({ channels, pads: { known, learning }, keyboards }: { channels: Channel[] } & Pick<View, 'pads' | 'keyboards'>) {
  const typing = useStore((s) => s.typing)
  const chosen = useStore((s) => s.bank)
  const [aim, setAim] = useState<number | null>(null)
  const zone = useRef<HTMLElement>(null)
  const banks = padBanks(channels)
  // Removing rows can take the last bank away.
  const bank = Math.min(chosen, banks.length - 1)
  const { rows } = banks[bank]!
  const ids = rows.map((c) => c.id)
  const same = ids.join()
  useEffect(() => {
    useStore.setState({ pads: ids })
    void update('show_pads', { rows: ids })
  }, [same])
  useEffect(() => () => {
    useStore.setState({ pads: null })
    void update('show_pads', { rows: null })
  }, [])
  useEffect(() => onTransport((t) => {
    for (const id of t.struck) zone.current?.querySelector(`[data-channel="${id}"] i`)?.animate([{ opacity: 0.75 }, { opacity: 0 }], { duration: 260, easing: 'ease-out' })
  }), [])

  const padAt = (x: number, y: number) => {
    const pad = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-pad]')
    return pad ? Number(pad.dataset.pad) : null
  }
  useDropZone(zone, {
    over: (x, y) => {
      const to = padAt(x, y)
      setAim(to)
      return to === null ? '' : rows[to] ? `Replace ${rows[to].name}` : 'Add to the beat'
    },
    leave: () => setAim(null),
    drop: async (paths, x, y) => {
      const to = padAt(x, y)
      if (to === null) return
      const channel = rows[to]
      // Several files replace one sound and add the rest.
      if (channel) await withFile(paths[0]!, () => update('replace_sound', { channel: channel.id, path: paths[0] }))
      for (const path of channel ? paths.slice(1) : paths) await withFile(path, () => update('add_file', { path }))
    },
  })
  const down = (e: PointerEvent<HTMLButtonElement>, channel: number) => {
    if (e.button !== 0) return
    e.currentTarget.setPointerCapture(e.pointerId)
    const box = e.currentTarget.getBoundingClientRect()
    void call('pad', { channel, velocity: Math.min(1, Math.max(0.3, 1.05 - (0.75 * (e.clientY - box.top)) / box.height)) })
  }
  return (
    <section ref={zone} className="pads" aria-label="Drum pads">
      <header>
        <strong>Pads</strong>
        {banks.length > 1 && <div className="tabs" role="group" aria-label="Pad bank">
          {banks.map(({ name }, i) => <button key={i} aria-pressed={i === bank} className={i === bank ? 'on' : ''} title={name} onClick={() => useStore.setState({ bank: i })}>{String.fromCharCode(65 + i)}</button>)}
        </div>}
        <button className="quiet" aria-label="Close pads" onClick={() => togglePanel('pads')}>×</button>
      </header>
      <div className="padGrid">
        {PLACES.map((i) => {
          const c = rows[i]
          const wanted = learning === i ? ' wanted' : ''
          const key = <kbd>{typing ? i + 1 : PAD_KEYS[i]!.at(-1)}</kbd>
          return c
            ? <button key={i} data-pad={i} data-channel={c.id} className={`pad${wanted}${c.muted ? ' muted' : ''}${aim === i ? ' target' : ''}`} style={{ '--tint': channelColor(c.id) }} title={`${c.name}. Hit it higher up to play louder.`}
                onPointerDown={(e) => down(e, c.id)} onPointerUp={() => release(c.id)} onPointerCancel={() => release(c.id)}
                onKeyDown={(e) => e.key === 'Enter' && !e.repeat && void call('pad', { channel: c.id, velocity: 0.8 })} onKeyUp={(e) => e.key === 'Enter' && release(c.id)}><i />{key}<span>{c.name}</span></button>
            : <div key={i} data-pad={i} className={`pad empty${wanted}${aim === i ? ' target' : ''}`}>{key}</div>
        })}
      </div>
      {learning === null ? <footer>
        <button onClick={() => update('learn_pads')}>{known ? 'Set up again' : 'Set up a controller'}</button>
        {known > 0 && <button className="quiet" title="Go back to the notes that most controllers send" onClick={() => update('forget_pads')}>Forget it</button>}
        <p className="hint">{known ? `Your controller's ${known} pads are set up.` : 'Hit higher up for louder.'}</p>
      </footer> : <footer>
        <p role="status">{keyboards.length ? <>Hit <b>pad {learning + 1}</b> on your controller. {learning ? '' : 'Start at the bottom left and go right, then up.'}</> : 'Plug in your controller first.'}</p>
        {learning > 0 && <button onClick={() => update('finish_pads', { keep: true })}>Done</button>}
        <button className="quiet" onClick={() => update('finish_pads', { keep: false })}>Cancel</button>
      </footer>}
    </section>
  )
}
