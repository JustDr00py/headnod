# Project format, version 5

A project is a folder:

- `project.json`: everything except audio. `format_version` is raised for incompatible changes, and the app
  refuses files newer than it understands.
- `samples/<hash>.wav`: 32-bit float stereo. The name is the SHA-256 of the sample rate (little-endian u32)
  followed by the interleaved little-endian f32 samples.
- `plugins/<hash>.state`: what a plugin saved, in its own format. The name is the SHA-256 of the file.

Time is in ticks: 960 per quarter note, 240 per step. A step is an ordinary note, so the sequencer and piano
roll edit the same data. Pitch is a MIDI note number, and samples play at recorded speed at 60. Gains are
linear, pan runs from -1 to 1, and velocity from 0 to 1.

A channel with `synth` settings plays the built-in synth instead of its sample. Files without that field still
load.

A channel or effect with a `plugin` uses a CLAP or VST3 plugin, found by its `id`. That of a VST3 plugin is
`vst3:` and its class id in hexadecimal. Once the user changed something in the
plugin's own window, `state` is the hash of what it saved then. `values` are settings that were changed after that,
by the plugin's numbers for them.

A channel with an `instrument` plays an SFZ file or part of a SoundFont, found by its `path` on disk, instead of a sample or synth.
For one of the instruments in a SoundFont, the path goes on with its bank and program, as in `/sounds/Set.sf2/000-012`.
Instruments can be very large, so they are not copied into the project.
A `path` that starts with `library:/` is inside the Sound Library, wherever that is on this computer. `key` is the pitch that new steps use.

A note may have `nudge`, the ticks that it plays late (or early if negative, up to 120), and `roll`, the number of hits that its
length is divided into. A channel may have its own `swing`.

A sound that was edited has `made`: the hash of the original in `from`, whose audio is kept as well, and the `edit`
that turned it into this one. With `ticks`, it is stretched again to last that long whenever the tempo changes.

`knobs` links knobs of a MIDI controller, by MIDI channel and controller number, to controls. The `target` is as in
automation.

A channel with `external` plays a synthesizer connected by MIDI: `port` is what the system calls it, and `channel` and
`preset` count from 0.

Channels with the same `group` stop each other, as the pieces of a chopped loop do. The pieces are samples of their own.

A channel can play several samples on every note: its own `sample`, played by `shape`, and `layers`, each with a
`sample` and a `shape`. A shape has a `gain`, a `tune` in semitones, a `delay` in seconds, and `muted`. A negative
delay skips that much of the sample's start. Audio clips ignore all of this.

`song` holds lanes and clips. A clip lasts `length` ticks from `start` and has one of:

- `pattern`: the pattern it plays, repeated to fill the clip. Clips with the same pattern share its notes.
- `audio`: the `channel` whose sample it plays, the sample's length in `seconds`, and the `offset` in seconds
  where it starts. `fit` is the number of ticks the whole sample is sped up or slowed down to last, repeating to
  fill the clip; without it the sample plays once at recorded speed. Such channels have `timeline` set.
  A loop recording has `takes`: `count` takes of `seconds` each, one after another in the sample, and `parts`,
  each using one `take` (counted from 0) `from` a time in seconds until the next part. `offset` is then a time
  within a take. A part that was recorded again is a clip of its own with the old version as its first take.
- `automation`: a `target` control and `points`. A point has a `tick` from the start of the clip and a `value`
  from 0 to 1 across the control's range, by ratio for times and frequencies. Values move in straight lines
  between points, and the control keeps the last one after the clip. The targets `bend` and `wheel` are the pitch
  and mod wheel of a channel, which are in the middle and at 0 where nothing moves them.

Each mixer track, and `mixer` itself for the whole mix, has `effects` that run in order before its volume. An
effect has a `kind`, whether it is `on`, and `values` by name; the names, ranges and defaults are in
`crates/model/src/effect.rs`. A compressor's `key` is the track it follows instead of its own.

An EQ has eight bands, whose settings end in the band's number: `on`, `type`, `freq`, `gain`, `q` and `slope`.
In version 1 it had three, named `low`, `mid` and `high`, with a `_freq` each. They become bands 1 to 3 when
opened, together with their automation, and sound the same.

A track marked `shared` has no sound of its own. Other tracks feed it through their `sends`: the shared track's
id, and how much goes there from 0 to 1, taken after the feeding track's volume and pan. Shared tracks cannot
feed each other.

`versions/<id>.json` holds an earlier save: its `time` in milliseconds since 1970, an optional `name`, and the
whole `project`. Versions share the audio in `samples/`, so the app never deletes anything there. It keeps the
newest 30 unnamed versions, then the last of each day, and never removes named ones.

Files are written to a temporary name, synced, then renamed, so a crash leaves the old or the new version.
