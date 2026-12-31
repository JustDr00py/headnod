import { useEffect, useState } from 'react'
import { pitchName } from './roll'
import { call, edit, type Instrument, isSoundFont, LIBRARY, update, useStore, withFile } from './store'

interface Info { keys: [number, string | null][]; skipped: string[]; /** Instruments in the same SoundFont, by path. */ others: [string, string][] }

/** What an instrument's steps play, and what its file asks for that is left out. */
export function InstrumentPanel({ channel, instrument }: { channel: number; instrument: Instrument }) {
  const [info, setInfo] = useState<Info | null>(null)
  // Installing it makes it known.
  const missing = useStore((s) => s.view?.missing.length)
  useEffect(() => {
    let current = true
    void call<Info | null>('instrument_info', { path: instrument.path }).then((i) => current && setInfo(i ?? null))
    return () => {
      current = false
    }
  }, [instrument.path, missing])
  const choose = async (key: number) => {
    await edit({ type: 'setInstrument', channel, instrument: { ...instrument, key } })
    void call('preview_channel', { channel, pitch: key })
  }
  const swap = async (path: string, name: string) => {
    await withFile(path, () => update('replace_sound', { channel, path }), name)
    void call('preview_channel', { channel, pitch: useStore.getState().view?.project.channels.find((c) => c.id === channel)?.instrument?.key ?? instrument.key })
  }
  const folder = instrument.path.slice(0, instrument.path.lastIndexOf('/'))
  return (
    <div className="instrument" role="group" aria-label={`${instrument.name} instrument`}>
      {info && info.others.length > 1
        ? <label>Instrument
          <select value={instrument.path} title={folder} onChange={(e) => void swap(e.target.value, e.target.selectedOptions[0]!.text)}>
            {info.others.map(([path, name]) => <option key={path} value={path}>{name}</option>)}
          </select>
        </label>
        : <strong title={instrument.path}>{instrument.name}</strong>}
      {info ? <>
        <label>Steps play
          <select value={instrument.key} onChange={(e) => void choose(Number(e.target.value))}>
            {!info.keys.some(([k]) => k === instrument.key) && <option value={instrument.key}>{pitchName(instrument.key)} (silent)</option>}
            {info.keys.map(([k, name]) => <option key={k} value={k}>{pitchName(k)}{name && ` · ${name}`}</option>)}
          </select>
        </label>
        <span className="hint">{info.skipped.length ? `Left out: ${info.skipped.join(', ')}.` : 'Use Notes to play its other keys.'}</span>
      </> : instrument.path.startsWith(LIBRARY) ? <>
        <span className="hint">This is not installed on this computer.</span>
        <button onClick={() => useStore.setState({ library: true })}>Open the Sound Library</button>
      </> : <span className="hint">Its files are missing from {isSoundFont(folder) ? folder : instrument.path}</span>}
    </div>
  )
}
