/** How a song is exported, and what is said about it afterwards. */
export type Format = 'wav' | 'flac' | 'mp3'
export interface Choice { format: Format; /** LUFS, or null for as it is mixed. */ loudness: number | null; soften: boolean; title: string; artist: string }
export interface Report {
  path: string; outside: string[]; files: number; seconds: number; peak: number
  loudness: number | null; /** How loud it was before, and the most dB that a peak was turned down by. */ matched: [was: number, softened: number] | null
}

export const LOUDNESS: { lufs: number | null; label: string; hint: string }[] = [
  { lufs: null, label: 'As mixed', hint: 'Exactly what you hear in Headnod.' },
  { lufs: -14, label: 'Streaming', hint: 'About what Spotify and YouTube play songs at. Keeps drums punchy.' },
  { lufs: -11, label: 'Loud', hint: 'Holds its own next to other songs on a phone or in a car.' },
  { lufs: -9, label: 'Very loud', hint: 'Like many rap releases. Drums lose some punch, and streaming services turn it down again.' },
]

export const loudnessText = (lufs: number) => `${lufs < 0 ? '−' : ''}${Math.abs(lufs).toFixed(Number.isInteger(lufs) ? 0 : 1)} LUFS`

/** A song is called like its project, unless that has no name yet. */
const titled = (project: string) => (project === 'Untitled' ? '' : project)

/** What was chosen last time. The title is only kept for the same project. */
export function remembered(stems: boolean, project: string): Choice {
  const usual: Choice = { format: 'wav', loudness: null, soften: true, title: titled(project), artist: '' }
  try {
    const { project: of, ...last } = { project: '', ...usual, ...JSON.parse(localStorage.getItem(stems ? 'exportTracks' : 'export') ?? '{}') }
    if (of !== project || !titled(project)) last.title = usual.title
    const known = ['wav', 'flac', ...(stems ? [] : ['mp3'])].includes(last.format) && LOUDNESS.some((l) => l.lufs === last.loudness)
    return known ? last : usual
  } catch {
    return usual
  }
}

export function remember(stems: boolean, project: string, choice: Choice) {
  localStorage.setItem(stems ? 'exportTracks' : 'export', JSON.stringify({ ...choice, project }))
}

export function reportText(r: Report, stems: boolean, choice: Choice): string {
  const time = `${Math.floor(r.seconds / 60)}:${String(Math.floor(r.seconds % 60)).padStart(2, '0')}`
  const db = (x: number) => `${x.toFixed(1).replace('-', '−')} dB`
  const said = [`Exported ${stems ? `${r.files} tracks` : time} to ${r.path}.`]
  if (r.loudness !== null) said.push(r.matched ? `Loudness ${loudnessText(Math.round(r.loudness * 10) / 10)}, was ${loudnessText(Math.round(r.matched[0] * 10) / 10)}.` : `Loudness ${loudnessText(Math.round(r.loudness * 10) / 10)}.`)
  said.push(`Peak ${db(20 * Math.log10(r.peak))}.`)
  if (r.matched && r.matched[1] >= 0.1) said.push(`The highest peaks were softened by ${db(r.matched[1])}.`)
  if (r.matched && choice.loudness !== null && r.loudness! < choice.loudness - 0.5) said.push('Its peaks left no room to make it louder.')
  if (r.peak > 1) said.push('The loudest parts were cut off. Add a limiter to Master, or turn it down, and export again.')
  if (r.outside.length) said.push(`Without ${r.outside.join(', ')}, which plays outside of Headnod. Record it into the song to include it.`)
  return said.join(' ')
}
