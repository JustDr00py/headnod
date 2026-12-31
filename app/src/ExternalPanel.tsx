import { useEffect, useState } from 'react'
import { call, type Channel, type DeviceInfo, edit, type External, update, useStore } from './store'

/** What to call a synthesizer. The system often says the same thing twice, as in "FM-1:FM-1 MIDI 1". */
export function synthName(port: string): string {
  const [device, ...rest] = port.replace(/ \d+:\d+$/, '').split(':')
  const own = rest.join(':')
  return own && !own.startsWith(device!) ? `${device} ${own}` : device!
}

/** Adds a row that plays a synthesizer connected to the computer. */
export const addExternal = (port: string) => edit({ type: 'addExternal', name: synthName(port), external: { port, channel: 0, preset: null } })

/** How a row plays a synthesizer outside the computer, and where its sound comes back in. */
export function ExternalPanel({ channel, external }: { channel: Channel; external: External }) {
  const synths = useStore((s) => s.view?.synths ?? [])
  const input = useStore((s) => s.view?.input ?? null)
  const hear = useStore((s) => s.view?.hear ?? null)
  const taking = useStore((s) => s.view?.taking != null)
  const [inputs, setInputs] = useState<DeviceInfo[]>([])
  const list = async () => setInputs((await call<DeviceInfo[]>('inputs')) ?? [])
  useEffect(() => void list(), [])
  const connected = synths.includes(external.port)
  const set = async (next: Partial<External>) => {
    await edit({ type: 'setExternal', channel: channel.id, external: { ...external, ...next } })
    if (useStore.getState().view?.synths.includes(next.port ?? external.port)) void call('preview_channel', { channel: channel.id, pitch: 60 })
  }
  // Heard through this row's track only.
  const heard = input !== null && hear !== null && hear === channel.track ? input : 'off'
  const listen = async (id: string) => {
    if (id === 'off') return update('set_hear', { track: null })
    await update('set_input', { id })
    await call('set_side', { side: 'both' })
    await update('set_hear', { track: channel.track })
  }
  return (
    <div className="instrument external" role="group" aria-label={`${channel.name} connection`}>
      <label>Plays
        <select value={external.port} onChange={(e) => void set({ port: e.target.value })}>
          {!connected && <option value={external.port}>{synthName(external.port)} (not connected)</option>}
          {synths.map((s) => <option key={s} value={s}>{synthName(s)}</option>)}
        </select>
      </label>
      <label title="The MIDI channel that it listens to. If you hear nothing, look for this in its settings.">MIDI channel
        <select value={external.channel} onChange={(e) => void set({ channel: Number(e.target.value) })}>
          {Array.from({ length: 16 }, (_, i) => <option key={i} value={i}>{i + 1}</option>)}
        </select>
      </label>
      <label title="Chooses a sound on it, also when you open this project again.">Preset
        <select value={external.preset ?? ''} onChange={(e) => void set({ preset: e.target.value === '' ? null : Number(e.target.value) })}>
          <option value="">Chosen on the synth</option>
          {Array.from({ length: 128 }, (_, i) => <option key={i} value={i}>{i + 1}</option>)}
        </select>
      </label>
      <label title="Brings its sound into this row's mixer track, where you can add effects and record it.">Its sound comes from
        <select value={heard} disabled={taking} onPointerDown={list} onChange={(e) => void listen(e.target.value)}>
          <option value="off">Its own speaker</option>
          <option value="">Default input</option>
          {inputs.filter((i) => !i.id.endsWith('.monitor')).map((i) => <option key={i.id} value={i.id}>{i.name}</option>)}
        </select>
      </label>
      <span className="hint">{!connected ? 'Connect it by USB and switch it on.'
        : heard === 'off' ? 'Exports leave it out until you record its sound into the song.'
        : 'To record it, go to Song and press the red button. Then mute this row.'}</span>
    </div>
  )
}
