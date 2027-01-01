/** The walkthrough in the guide: what to do for a first beat, and how Headnod notices that it was done. */
import { create } from 'zustand'
import type { Section } from './guide'
import type { Note, Project, Tool, View } from './store'

/** What the steps look at. */
export interface Facts { view: Pick<View, 'project' | 'pattern' | 'path' | 'dirty'>; playing: boolean; exported: boolean }
export interface Step extends Section {
  done: (f: Facts) => boolean
  /** What to press for it, as a CSS selector. It gets an outline. */
  at?: string
  /** What it has the user choose below the squares. Clicking adds steps again afterwards. */
  tool?: Tool
  /** Squares to click. They get an outline. */
  squares?: { row: string; steps: number[] }
}

const row = (f: Facts, name: string): Note[] => {
  const { project, pattern } = f.view
  const channel = project.channels.find((c) => c.name === name)
  return (channel && project.patterns.find((p) => p.id === pattern)?.notes[channel.id]) ?? []
}
const BAR = 3840
const tab = (name: string) => `.tabs button:nth-child(${['Beat', 'Notes', 'Song'].indexOf(name) + 1})`

export const STEPS: Step[] = [
  {
    title: 'Put down the kick', at: `${tab('Beat')}[aria-selected=false]`,
    lines: ['Each row is a sound, and four squares are one beat. Click the three outlined squares in the **Kick** row.', 'A kick just before the middle of the bar gives boom bap its bounce.'],
    squares: { row: 'Kick', steps: [0, 7, 10] }, done: (f) => row(f, 'Kick').length >= 3,
  },
  {
    title: 'Add the snare', at: `${tab('Beat')}[aria-selected=false]`,
    lines: ['Click the two outlined squares in the **Snare** row. These are beats 2 and 4, where people clap.'],
    squares: { row: 'Snare', steps: [4, 12] }, done: (f) => row(f, 'Snare').length >= 2,
  },
  {
    title: 'Listen to it', at: '.play',
    lines: ['Press [[Space]] or the play button. The beat repeats, so you can leave it running and keep building.'],
    done: (f) => f.playing,
  },
  {
    title: 'Lay hi-hats over the top', at: `${tab('Beat')}[aria-selected=false]`,
    lines: ['Click every second square in the **Closed hat** row. It sounds stiff for now, which the next two steps fix.'],
    squares: { row: 'Closed hat', steps: [0, 2, 4, 6, 8, 10, 12, 14] }, done: (f) => row(f, 'Closed hat').length >= 8,
  },
  {
    title: 'Make some hits softer', at: '.stepTools .choice button:nth-child(2):not(.on)',
    lines: ['Press **Volume** below the squares. Then drag down on the outlined hi-hats until they are about half full.', 'Loud and soft hits in turn sound like a person playing.'],
    squares: { row: 'Closed hat', steps: [2, 6, 10, 14] }, done: (f) => row(f, 'Closed hat').filter((n) => n.velocity <= 0.6).length >= 4, tool: 'volume',
  },
  {
    title: 'Give it swing', at: '.deck .knob[aria-label=Swing]',
    lines: ['Drag the **Swing** knob at the top up to about 35%. It plays every second square a little late.', 'This is what makes heads nod.'],
    done: (f) => f.view.project.swing >= 0.15,
  },
  {
    title: 'Play a bassline', at: '.sequencer [aria-label="Edit Bass notes"]',
    lines: ['Press the small piano in the **Bass** row to open it in **Notes**.', 'Click to draw three or more notes. The lighter rows always fit together. Start on C, and use few notes, close to the kicks.'],
    done: (f) => row(f, 'Bass').length >= 3,
  },
  {
    title: 'Turn it into a song', at: `${tab('Song')}[aria-selected=false]`,
    lines: ['Go to **Song** and click on a lane to put your pattern there. Then drag the right edge of it until it is at least four bars long.', 'Later, make more patterns with the plus next to their names, and take turns between them.'],
    done: (f) => f.view.project.song.clips.reduce((all, c) => all + (c.pattern ? c.length : 0), 0) >= 4 * BAR,
  },
  {
    title: 'Save it', at: '.bar .project',
    lines: ['Press [[Ctrl S]] and give your beat a name. Headnod keeps a version every time you save.'],
    done: (f) => !!f.view.path && !f.view.dirty,
  },
  {
    title: 'Share it', at: '.bar .project',
    lines: ['Open the project menu at the top left and choose **Export song…**. Pick **MP3** to send it to someone.'],
    done: (f) => f.exported,
  },
]

/** How many steps are done. Steps are done in order, and stay done. */
export function advance(done: number, f: Facts): number {
  while (STEPS[done]?.done(f)) done++
  return done
}

export const isEmpty = (p: Project) => !p.song.clips.length && p.patterns.every((x) => Object.values(x.notes).every((n) => !n.length))

const read = (key: string) => globalThis.localStorage?.getItem(key) ?? null
/** `done` is null until it was started. `showing` is the step whose place has an outline. */
export const useWalk = create<{ done: number | null; exported: boolean; showing: Step | null; invited: boolean }>(() => {
  const done = Number.parseInt(read('walk') ?? '', 10)
  return { done: done >= 0 ? Math.min(done, STEPS.length) : null, exported: false, showing: null, invited: read('invited') !== null }
})

export function setDone(done: number | null) {
  if (done === null) localStorage.removeItem('walk')
  else localStorage.setItem('walk', String(done))
  useWalk.setState({ done })
}
/** Newcomers are only asked once. */
export function dismissInvitation() {
  localStorage.setItem('invited', 'yes')
  useWalk.setState({ invited: true })
}
