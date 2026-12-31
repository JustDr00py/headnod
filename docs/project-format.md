# Project format, version 1

A project is a folder:

- `project.json`: everything except audio. `format_version` is raised for incompatible changes, and the app
  refuses files newer than it understands.
- `samples/<hash>.wav`: 32-bit float stereo. The name is the SHA-256 of the sample rate (little-endian u32)
  followed by the interleaved little-endian f32 samples.

Time is in ticks: 960 per quarter note, 240 per step. A step is an ordinary note, so the sequencer and piano
roll edit the same data. Pitch is a MIDI note number, and samples play at recorded speed at 60. Gains are
linear, pan runs from -1 to 1, and velocity from 0 to 1.

A channel with `synth` settings plays the built-in synth instead of its sample. Files without that field still
load.

`song` holds lanes and clips. A clip plays its `pattern` from `start` for `length` ticks, repeating it to fill
the clip. Clips with the same pattern share its notes.

Files are written to a temporary name, synced, then renamed, so a crash leaves the old or the new version.
