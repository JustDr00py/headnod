import { useEffect, useState } from 'react'
import { pitchName } from './roll'
import { call, edit, type Instrument } from './store'

interface Info { keys: [number, string | null][]; skipped: string[] }

/** What an instrument's steps play, and what its file asks for that is left out. */
export function InstrumentPanel({ channel, instrument }: { channel: number; instrument: Instrument }) {
  const [info, setInfo] = useState<Info | null>(null)
  useEffect(() => {
    let current = true
    void call<Info | null>('instrument_info', { path: instrument.path }).then((i) => current && setInfo(i ?? null))
    return () => {
      current = false
    }
  }, [instrument.path])
  const choose = async (key: number) => {
    await edit({ type: 'setInstrument', channel, instrument: { ...instrument, key } })
    void call('preview_channel', { channel, pitch: key })
  }
  return (
    <div className="instrument" role="group" aria-label={`${instrument.name} instrument`}>
      <strong title={instrument.path}>{instrument.name}</strong>
      {info ? <>
        <label>Steps play
          <select value={instrument.key} onChange={(e) => void choose(Number(e.target.value))}>
            {!info.keys.some(([k]) => k === instrument.key) && <option value={instrument.key}>{pitchName(instrument.key)} (silent)</option>}
            {info.keys.map(([k, name]) => <option key={k} value={k}>{pitchName(k)}{name && ` · ${name}`}</option>)}
          </select>
        </label>
        <span className="hint">{info.skipped.length ? `Left out: ${info.skipped.join(', ')}.` : 'Use Notes to play its other keys.'}</span>
      </> : <span className="hint">Its files are missing from {instrument.path}</span>}
    </div>
  )
}
