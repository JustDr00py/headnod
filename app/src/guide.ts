/** The user guide. In its text, **words** are names on the screen and [[keys]] are keys to press. */
export type Place = 'Beat' | 'Notes' | 'Song' | 'mixer' | 'browser' | 'library' | 'sound' | 'midi' | 'versions'
export interface Section { title: string; lines: string[] }
export interface Chapter { id: string; title: string; /** A button that opens what the chapter is about. */ go?: { place: Place; label: string }; sections: Section[] }

export const GUIDE: Chapter[] = [
  {
    id: 'start', title: 'Your first beat', go: { place: 'Beat', label: 'Go to Beat' }, sections: [
      { title: 'Make a loop', lines: [
        'In **Beat**, click squares to place sounds. Each row is one sound, and four squares are one beat.',
        'Press [[Space]] to play. The pattern repeats while you change it.',
        'For a classic boom bap feel, put the snare on 1.2 and 1.4, and the kick on 1.1 and around 1.3.',
        'Set the tempo at the top. Boom bap usually sits between 85 and 95 BPM.',
        'Turn up **Swing** to push every second step late. A little goes a long way.',
      ] },
      { title: 'Add a bassline', lines: [
        'Press **Synth** below the rows. A round bass opens in **Notes**.',
        'Click to draw notes, and drag their right edge to make them longer.',
      ] },
      { title: 'Turn it into a song', lines: [
        'Go to **Song** and click on a lane to place the pattern. Place it several times, or drag its right edge to repeat it.',
        'Make a second pattern with the plus next to the pattern names, and alternate them.',
        'Save with [[Ctrl S]]. To share your song, choose **Export song…** in the project menu at the top left.',
      ] },
      { title: 'See a finished one', lines: ['Choose **Open the demo** in the project menu to look inside a complete beat.'] },
    ],
  },
  {
    id: 'beat', title: 'Drums and patterns', go: { place: 'Beat', label: 'Go to Beat' }, sections: [
      { title: 'Steps', lines: [
        'Click a square to turn it on or off. Drag to paint several.',
        'Hold [[Shift]] and drag up or down on a step to set how hard it hits. Dragging with the right button does the same.',
        'Quieter hits between the main ones, called ghost notes, make a beat feel played.',
      ] },
      { title: 'Feel', lines: [
        'The buttons below the steps choose what dragging on a step changes: **Steps**, **Volume**, **Timing** or **Rolls**.',
        'With **Timing**, drag a hit left to play it early or right to play it late. Snares a little late and hi-hats a little early give a lazy, human groove.',
        'With **Rolls**, click a hit to repeat it quickly within its step.',
        'Click the name of a row to give it a swing of its own, next to the same buttons. Try more swing on the hi-hats than on the kick.',
      ] },
      { title: 'Rows', lines: [
        'The coloured dot mutes a row. The knob sets its level.',
        'Click a name to hear the sound. Your keyboard then plays that sound too.',
        'Double-click a name to change it. The row\'s mixer track takes the new name too, unless you gave the track one of its own.',
        'The small piano opens the row in **Notes**.',
      ] },
      { title: 'Drum pads', lines: [
        'Press **Pads** at the bottom. Each pad plays one row, starting at the bottom left. Hit a pad higher up to play it louder.',
        'The keys [[1]] to [[4]] and the three rows of letters below them play the pads too. While **Keyboard** is on, they play notes instead.',
        'A MIDI pad controller works when you plug it in. If its pads play the wrong rows, press **Set up a controller** and hit each pad once.',
        'Press the red button to record what you play into the pattern.',
      ] },
      { title: 'MIDI devices', lines: [
        'Keyboards, pads, knobs and synths work as soon as they are plugged in. Press **MIDI** at the bottom right to see them all, with what you last did on each.',
        'Turn off **Use its keys and knobs** for one that should not play along.',
        'With **Follows the tempo**, a drum machine, sequencer or arpeggiator starts, stops and keeps time with Headnod. Set it to external clock or MIDI sync. Not every device can do this.',
      ] },
      { title: 'Play your own synth', lines: [
        'Connect a synth by USB and switch it on. A button with its name appears below the sounds. Click it to add a row that plays the synth.',
        'Click the row to choose its **MIDI channel** and **Preset**. If you hear nothing, look for the MIDI channel in the settings of the synth.',
        'To use Headnod’s effects on it, pick an input at **Its sound comes from**. That is the synth itself if it sends sound by USB, or the input that you plugged its cable into.',
        'An export only has what is inside Headnod. To include the synth, go to **Song**, press the red button, and mute its row afterwards.',
      ] },
      { title: 'Edit a sound', lines: [
        'Click the name of a sound and press **Edit…** below the steps. An audio clip in **Song** has the same button.',
        'Drag the two lines to keep only a part. **Lasts** stretches a loop to a number of bars and **Pitch** tunes it, and neither changes the other. A sound that lasts a number of bars is stretched again when you change the tempo.',
        '**Drums and loops** keeps hits crisp. Choose **Voices and chords** for sounds without hits.',
        'The original is kept, so you can press **Edit…** again later to change or undo all of it.',
      ] },
      { title: 'Chop a loop', lines: [
        'Drop a loop on the beat, click its name, and press **Chop…** below the steps. An audio clip in **Song** has the same button.',
        'Choose whether to cut at the hits or into equal parts. Drag the lines until every piece starts right.',
        'Each piece gets a row and a pad. A new piece stops the one before it, and they share one mixer track.',
        '**Place in** puts the pieces in the pattern so that the loop plays as before. Then move the steps around to flip it. **Follow the tempo** stretches the pieces to fit your tempo, now and whenever it changes.',
      ] },
      { title: 'Patterns', lines: [
        'A pattern is one loop, 8 to 64 steps long. A song is made of patterns.',
        'Double-click a pattern to give it a name, such as Verse or Hook.',
        'To try a variation, choose **Duplicate pattern** in the menu next to the pattern names, and change the copy.',
      ] },
    ],
  },
  {
    id: 'sounds', title: 'Your own sounds', go: { place: 'browser', label: 'Show Sounds' }, sections: [
      { title: 'Find and add', lines: [
        'Open **Sounds** at the bottom left. **Library** has the sounds that come with Headnod and those you download. **Folders** shows your own files.',
        'Click a sound to hear it. Drag it below the rows to add it, or press its plus.',
        'You can also drag files in from your file manager. WAV, FLAC, OGG, MP3 and AIFF all work.',
      ] },
      { title: 'Replace', lines: ['Drag a sound onto the left half of a row to replace that sound. Its steps, level and effects stay.'] },
      { title: 'Layer', lines: [
        'Drag a sound onto the right half of a row to play both together, up to six at once. A tight snare over a clap is a good start.',
        'Below the rows, set the **Level**, **Tune** and **Start** of each layer. Line up the starts to keep the hit sharp.',
      ] },
      { title: 'Loops and samples', lines: [
        'In **Song**, drag a sound onto a lane. A loop close to your tempo is fitted to it.',
        'With the clip selected, choose **Fit to** a number of bars, or **Original speed**. Fitting changes the pitch too, as an old sampler does.',
        'Hold [[Ctrl]] and click a clip to cut it there. Move and repeat the pieces to chop a sample.',
      ] },
    ],
  },
  {
    id: 'instruments', title: 'Instruments', go: { place: 'library', label: 'Open the Sound Library' }, sections: [
      { title: 'The Sound Library', lines: [
        'Under **Sounds**, press **Get more…** to download free drums, basses, keys, strings and winds. Nothing is downloaded until you press **Install**.',
        'You can use all of them in your music. For those marked CC BY, name the maker when you share it.',
      ] },
      { title: 'SFZ and SoundFonts', lines: [
        'Headnod plays SFZ, SF2 and SF3 files. In **Folders**, a SoundFont opens like a folder with its instruments inside.',
        'A row that plays an instrument has a bar below the beat. **Steps play** sets which key the squares hit, and for a SoundFont, **Instrument** changes to another one.',
        'Use **Notes** to play melodies with it.',
        'To keep your own in the library, open **Get more…** and then **Yours**. **Add file…** takes a ZIP or TAR.GZ archive or a SoundFont, **Add folder…** a folder, and **Add link** a web address, such as a page on GitHub. You can also drop an archive or a folder on the window.',
        'Instruments that you use from **Folders** stay where they are on your disk. If you move or delete the file, projects cannot find it.',
      ] },
      { title: 'Plugins', lines: [
        'Headnod can use CLAP and VST3 plugins made by others, if they are made for Linux. Put CLAP files in a folder called .clap in your home folder and VST3 ones in .vst3, then press **Look again** under **Plugins** in **Sounds**.',
        'The plus adds an instrument to the beat, or an effect to the track you are working on. Effects are also in the **Effect** menu of the mixer.',
        'Press **Open window** to use the plugin\'s own controls and presets. What you change there is saved with the project, and **Undo** takes it back. Not every plugin has a window.',
        'Press **Settings** for the same settings as knobs. Right-click a knob there to automate it.',
        'Some plugins need time to work. Headnod then holds everything else back, so that the beat stays together. What you play live is heard later too. If that bothers you while recording, turn such a plugin off for a while: its settings say how much it adds.',
        'If a plugin comes in both kinds, use the CLAP one. A project keeps to the kind you chose.',
        'A plugin that crashes falls silent, and the rest plays on. Press **Open again** to restart it.',
      ] },
      { title: 'The synth', lines: [
        'Press **Synth** below the rows, then choose a **Preset** in **Notes**.',
        '**Cutoff** makes it darker or brighter. **Sweep** opens the filter at the start of each note. **Attack** and **Release** set how it fades in and out.',
        '**Sub** adds a deep tone below the note, which suits a bass.',
      ] },
    ],
  },
  {
    id: 'notes', title: 'Melodies and chords', go: { place: 'Notes', label: 'Go to Notes' }, sections: [
      { title: 'Draw', lines: [
        'Click to add a note, drag to move it, and drag its right edge to change its length. Click it with the right button to delete it.',
        'The bars at the bottom set how hard each note is played.',
        '**Snap** decides where notes land. Choose Triplet for a rolling feel, or Off to place them freely.',
      ] },
      { title: 'Stay in key', lines: [
        'Choose a **Key** and a **Scale**. The lighter rows belong to it.',
        '**Draw** can place whole chords with one click. Minor 7 and Minor 9 sound at home in boom bap.',
        '**Ghosts** shows the notes of your other sounds behind these.',
      ] },
      { title: 'Change many at once', lines: [
        'Hold [[Shift]] and drag a box to select. [[Ctrl A]] selects all.',
        'The arrow keys move the selection. With [[Shift]], up and down move it by an octave.',
        '**Quantize**, or [[Q]], moves notes onto the grid. **Repeat**, or [[Ctrl D]], copies them after themselves.',
      ] },
      { title: 'Play it yourself', lines: [
        'A MIDI keyboard works as soon as you plug it in. It plays the sound that you clicked last.',
        'To use the knobs and faders of a controller, right-click a control in Headnod, choose **Link a MIDI knob** and turn the one you want. It takes over once you turn it past where the control is, so that nothing jumps.',
        'Its sustain pedal, pitch wheel and mod wheel work too. The mod wheel adds vibrato. Notes are recorded as long as the pedal holds them, but wheel movements are not recorded.',
        'Without one, turn on **Keyboard** at the bottom. [[Z]] to [[M]] and [[Q]] to [[U]] play notes, and [[[]] and [[]]] change the octave.',
        'Press the red button, and what you play is added to the pattern. **Tidy timing** moves it onto the nearest step.',
      ] },
    ],
  },
  {
    id: 'song', title: 'Arranging', go: { place: 'Song', label: 'Go to Song' }, sections: [
      { title: 'Clips', lines: [
        'Choose a pattern, then click a lane to place it. Drag to move it, and click with the right button to remove it.',
        'Drag the right edge to repeat or shorten it. **Repeat clip**, or [[Ctrl D]], adds a copy straight after.',
        'Double-click a clip to open its pattern in **Beat**.',
        '**+ Lane** adds a lane. The dot next to a lane mutes it.',
      ] },
      { title: 'Copies that change together', lines: [
        'Clips of the same pattern share their notes. A number such as ⧉3 shows how many there are.',
        'To change only one, select it and press **Make unique**.',
      ] },
      { title: 'Move around', lines: [
        'Click the bar numbers to jump. Drag along them to loop that part.',
        '**Loop** turns looping on and off.',
      ] },
      { title: 'Make controls move', lines: [
        'Click a knob or fader in the mixer, an effect or the synth with the right button, and choose **Automate**. A clip with a line appears in the song.',
        'Click the line to add points and drag them. This is how to fade out, or open a filter before a drop.',
        'A small dot marks every control that a clip moves.',
      ] },
    ],
  },
  {
    id: 'mix', title: 'Mixing', go: { place: 'mixer', label: 'Show the mixer' }, sections: [
      { title: 'Tracks', lines: [
        'Every sound gets its own track in the **Mixer** by itself. There is nothing to connect.',
        'Start with the drums and bass, and bring in the rest around them. **M** mutes a track, and **S** plays it alone.',
        'Double-click a fader or knob to put it back, or a track\'s name to change it.',
      ] },
      { title: 'Effects', lines: [
        'Press **FX** on a track, then **Effect** to add one. Sound goes through them from left to right.',
        '**Lo-fi** and **Drive** add dust and grit. **Compressor** evens out the level. A **Limiter** on **Master** stops the loudest parts from being cut off.',
        'For one reverb or delay on many tracks, press **Shared**. Each track then has a knob for how much it sends there.',
      ] },
      { title: 'Let the kick through', lines: ['Add a **Compressor** to the bass and set **Duck from** to the kick. The bass dips whenever the kick hits.'] },
      { title: 'The EQ', lines: [
        'Add an **EQ** and open it. Double-click the graph to add a band, then drag it. Scroll over a band to make it wider or narrower.',
        '**Start from…** has settings for common jobs. **Hold to hear** plays only what a band works on.',
        '**Compare with** draws another track on top, to find where two sounds get in each other’s way.',
      ] },
    ],
  },
  {
    id: 'record', title: 'Recording', go: { place: 'Song', label: 'Go to Song' }, sections: [
      { title: 'Record a voice or an instrument', lines: [
        'In **Song**, choose a microphone next to **Record from**. Wear headphones, so that it does not pick up the beat.',
        'Watch the level. The loudest parts should stay out of the red.',
        'Click the bar number where you want to begin, and press the red button. **Count in** gives you one bar first.',
        'With one microphone on a two-input interface, choose its side instead of Stereo.',
      ] },
      { title: 'Hear yourself', lines: [
        '**Hear myself** plays the microphone back to you, plain or with the effects of a track. The recording itself stays clean.',
        'If you hear yourself late, choose a smaller **Buffer** in **Sound settings…**',
      ] },
      { title: 'Several takes', lines: [
        'Turn on **Loop** and record. Every pass is kept as a take.',
        'Press **Choose takes** and drag across the best part of each one.',
      ] },
      { title: 'Record knobs and faders', lines: [
        'In **Song**, set **Record from** to **Knobs and faders** and press the red button. Everything you move while the song plays is recorded, with the mouse or a controller: volumes, filters, effects, and the pitch and mod wheels of the selected sound.',
        'Press the red button again to stop. What you moved is now in the song as automation, where you can drag its points.',
        'Recording again replaces only the part from your first to your last movement. With **Loop** on, each pass is heard the next time around, so you can add one control at a time. **Undo** takes back one pass.',
      ] },
      { title: 'Fix one part', lines: [
        'Drag along the bar numbers over the part, select the clip, and press **Re-record part**.',
        'It plays from a bar before, records only that part, and stops by itself. The old version is kept as a take.',
        'A clip that is fitted to a number of bars has to be set to **Original speed** first.',
      ] },
    ],
  },
  {
    id: 'files', title: 'Saving and sharing', go: { place: 'versions', label: 'Show versions' }, sections: [
      { title: 'Save', lines: [
        '[[Ctrl S]] saves the project as a folder. The dot next to its name means that something is not saved yet.',
        'If the app or the computer stops, Headnod offers your unsaved work the next time you open it.',
      ] },
      { title: 'Go back', lines: [
        '[[Ctrl Z]] undoes, and [[Ctrl Shift Z]] redoes.',
        'Every save keeps a version. Open **Versions…** in the project menu to go back to one, or to name one so that it always stays.',
      ] },
      { title: 'Export', lines: [
        '**Export song…** makes one WAV, FLAC or MP3 file. If the song is empty, you get the current pattern four times.',
        '**Loudness** brings the song to how loud it should sound over its whole length, which LUFS measure. **Streaming** suits Spotify and YouTube. The message afterwards tells you how loud it was before.',
        'This is more than normalizing, which only looks at the single highest peak.',
        'FLAC and MP3 files can have a **Title** and an **Artist**, which players show. Leave them empty for a file without.',
        '**Export each track…** makes one file for each track, for mixing somewhere else.',
        'If Headnod says that the loudest parts were cut off, turn down **Master** or add a **Limiter** to it.',
      ] },
    ],
  },
  {
    id: 'help', title: 'When something is wrong', go: { place: 'sound', label: 'Open Sound settings' }, sections: [
      { title: 'There is no sound', lines: [
        'Check the **Output** in **Sound settings…** and press **Play to test**.',
        'Look for a muted row, track or lane, or a track that is playing alone with **S**.',
        'In **Beat** and **Notes** you hear the pattern. In **Song** you hear the song, which is silent until you place clips.',
      ] },
      { title: 'It crackles', lines: ['Choose a larger **Buffer** in **Sound settings…** A warning sign at the top counts how often sound was late.'] },
      { title: 'My playing sounds late', lines: ['Choose a smaller **Buffer** in **Sound settings…** Bluetooth headphones are always late, so use a cable.'] },
      { title: 'Sounds are missing', lines: ['The project uses an instrument that was moved, deleted or never installed on this computer. Put the file back, or install it from the Sound Library.', 'Plugins are not saved with a project either, so every computer needs its own copy.'] },
      { title: 'I cannot find something', lines: ['Press [[Ctrl K]] and type what you want to do, such as “mute snare”, “tempo 92” or “add reverb”.'] },
    ],
  },
  {
    id: 'keys', title: 'Keys', sections: [
      { title: 'Everywhere', lines: [
        '[[Space]] Play or stop', '[[Ctrl K]] Find any action', '[[F1]] Open or close this guide', '[[Ctrl Z]] Undo', '[[Ctrl Shift Z]] Redo',
        '[[Ctrl S]] Save', '[[Ctrl Shift S]] Save as', '[[Ctrl O]] Open', '[[Ctrl N]] New project',
      ] },
      { title: 'In Notes', lines: [
        '[[Ctrl A]] Select all', '[[Ctrl D]] Repeat', '[[Q]] Move onto the grid', '[[Delete]] Delete', '[[←]] [[→]] Move in time', '[[↑]] [[↓]] Move by a semitone',
        '[[Shift ↑]] [[Shift ↓]] Move by an octave', '[[Escape]] Select nothing, then close',
      ] },
      { title: 'In Song', lines: ['[[Ctrl D]] Repeat the clip', '[[Delete]] Remove the clip'] },
      { title: 'On knobs', lines: ['Drag up or down to turn. Hold [[Shift]] for fine changes. Double-click to reset.'] },
    ],
  },
]

export interface Piece { kind: 'text' | 'name' | 'key'; text: string }

/** Splits a line into plain text, names and keys. */
export function pieces(line: string): Piece[] {
  const out: Piece[] = []
  let at = 0
  // A bracket may be the key itself, so a key ends at the last pair of brackets.
  for (const m of line.matchAll(/\*\*(.+?)\*\*|\[\[(.+?)\]\](?!\])/g)) {
    if (m.index > at) out.push({ kind: 'text', text: line.slice(at, m.index) })
    out.push(m[1] ? { kind: 'name', text: m[1] } : { kind: 'key', text: m[2]! })
    at = m.index + m[0].length
  }
  if (at < line.length) out.push({ kind: 'text', text: line.slice(at) })
  return out
}

/** A line as it is read. */
export const plain = (line: string) => pieces(line).map((p) => p.text).join('')

/** The sections that contain every typed word, those with a word in their title first. */
export function lookUp(query: string): { chapter: Chapter; section: Section }[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean)
  if (!words.length) return []
  const found: { chapter: Chapter; section: Section; titled: boolean }[] = []
  for (const chapter of GUIDE) for (const section of chapter.sections) {
    const title = `${chapter.title} ${section.title}`.toLowerCase()
    const all = `${title} ${section.lines.map(plain).join(' ').toLowerCase()}`
    if (words.every((w) => all.includes(w))) found.push({ chapter, section, titled: words.some((w) => title.includes(w)) })
  }
  return found.sort((a, b) => Number(b.titled) - Number(a.titled))
}
