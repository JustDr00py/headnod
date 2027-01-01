import { useState } from 'react'
import { type Choice, type Format, loudnessText, LOUDNESS, remembered, type Report, reportText } from './export'
import { Dialog } from './Safety'
import { call, useStore } from './store'

const FORMATS: { format: Format; label: string; hint: string }[] = [
  { format: 'wav', label: 'WAV', hint: 'Full quality, for mixing and for uploading to shops and streaming.' },
  { format: 'flac', label: 'FLAC', hint: 'Full quality in a smaller file.' },
  { format: 'mp3', label: 'MP3', hint: 'Small files that play anywhere, for sending to people. 320 kbit/s.' },
]

async function run(stems: boolean, choice: Choice) {
  useStore.setState({ info: 'Exporting… You can keep working.' })
  const r = await call<Report | null>('export', { stems, choice })
  useStore.setState({ info: r ? reportText(r, stems, choice) : null })
}

/** Asks how to export the song, or each of its tracks. */
export function ExportSong({ stems, onClose }: { stems: boolean; onClose: () => void }) {
  const [choice, setChoice] = useState<Choice>(() => remembered(stems))
  const change = (next: Partial<Choice>) => setChoice({ ...choice, ...next })
  const go = () => {
    localStorage.setItem(stems ? 'exportTracks' : 'export', JSON.stringify(choice))
    onClose()
    void run(stems, choice)
  }
  const level = LOUDNESS.find((l) => l.lufs === choice.loudness)
  return (
    <Dialog title={stems ? 'Export each track' : 'Export song'} className="export" onClose={onClose}>
      <fieldset>
        <legend>Format</legend>
        {FORMATS.filter((f) => !stems || f.format !== 'mp3').map((f) => (
          <label key={f.format}><input type="radio" name="format" checked={choice.format === f.format} onChange={() => change({ format: f.format })} /><span><b>{f.label}</b> <span className="hint">{f.hint}</span></span></label>
        ))}
      </fieldset>
      {stems ? <p className="hint">Every track gets a file of its own. Together they sound like the mix without the effects on Master, so their loudness stays as it is.</p> : <fieldset>
        <legend>Loudness</legend>
        <select aria-label="Loudness" value={choice.loudness ?? ''} onChange={(e) => change({ loudness: e.target.value ? Number(e.target.value) : null })}>
          {LOUDNESS.map((l) => <option key={l.label} value={l.lufs ?? ''}>{l.label}{l.lufs !== null && ` (${loudnessText(l.lufs)})`}</option>)}
        </select>
        <p className="hint">{level?.hint}</p>
        {choice.loudness !== null && <label title="Drum hits are short and high. Turning down only their tips makes room for the rest to be louder."><input type="checkbox" checked={choice.soften} onChange={(e) => change({ soften: e.target.checked })} /><span>Soften peaks to get there <span className="hint">Without this, the song stays quieter if its peaks need the room.</span></span></label>}
      </fieldset>}
      <footer>
        <button onClick={onClose}>Cancel</button>
        <button className="on" onClick={go}>Choose where to save…</button>
      </footer>
    </Dialog>
  )
}
