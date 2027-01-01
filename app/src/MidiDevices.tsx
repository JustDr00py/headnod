import { useEffect, useState } from 'react'
import { addExternal, synthName } from './ExternalPanel'
import { pitchName } from './roll'
import { Dialog } from './Safety'
import { call, update } from './store'

type Done = { note: { channel: number; pitch: number } } | { control: { channel: number; number: number; value: number } } | { bend: { value: number } }
interface Device { name: string; sends: boolean; plays: boolean; on: boolean; clock: boolean; last: [number, Done] | null }

function said(d: Done): string {
  if ('note' in d) return `${pitchName(d.note.pitch)} on channel ${d.note.channel + 1}`
  if ('bend' in d) return 'Pitch wheel'
  const { number, channel, value } = d.control
  const name = number === 1 ? 'Mod wheel' : number === 64 ? 'Pedal' : `Knob ${number}`
  return `${name} at ${Math.round(value * 127)} on channel ${channel + 1}`
}

/** Shows every connected MIDI device, what arrives from it, and what it is used for. */
export function MidiDevices({ onClose }: { onClose: () => void }) {
  const [devices, setDevices] = useState<Device[] | null>(null)
  useEffect(() => {
    const look = async () => setDevices((await call<Device[]>('midi_devices')) ?? [])
    void look()
    const timer = setInterval(look, 200)
    return () => clearInterval(timer)
  }, [])
  const set = (d: Device, next: Partial<Device>) => {
    setDevices((all) => all?.map((o) => (o.name === d.name ? { ...o, ...next } : o)) ?? null)
    const { name, on, clock } = { ...d, ...next }
    void update('set_midi_device', { name, on, clock })
  }
  return (
    <Dialog title="MIDI devices" onClose={onClose}>
      {devices?.length === 0 && <p>Nothing is connected. Plug in a keyboard, pads, knobs or a synth by USB and switch it on. It appears here within a few seconds. Pair a Bluetooth one in your system settings first.</p>}
      {!!devices?.length && <ul className="devices">
        {devices.map((d) => (
          <li key={d.name} aria-label={synthName(d.name)}>
            <div className="about"><b>{synthName(d.name)}</b>
              {d.sends && <span className="last"><i key={d.last?.[0] ?? 0} className={d.last ? 'lit' : ''} />{d.last ? said(d.last[1]) : 'Press a key or turn a knob to test it'}</span>}
            </div>
            {d.sends && <label title="Turn this off if it plays along when it should not"><input type="checkbox" checked={d.on} onChange={(e) => set(d, { on: e.target.checked })} />Use its keys and knobs</label>}
            {d.plays && <label title="Keeps its arpeggiator, sequencer or drum machine in time, and starts and stops it. It may have to be set to external clock or MIDI sync."><input type="checkbox" checked={d.clock} onChange={(e) => set(d, { clock: e.target.checked })} />Follows the tempo</label>}
            {d.plays && <button onClick={async () => { await addExternal(d.name); onClose() }}>Add to the beat</button>}
          </li>
        ))}
      </ul>}
      {!!devices?.length && <p>To move a control with a knob, right-click the control and choose <b>Link a MIDI knob</b>.</p>}
      <footer><button className="on" onClick={onClose}>Done</button></footer>
    </Dialog>
  )
}
