# Headnod

An open-source beat-making studio for Linux, with a Rust audio engine. It has its own design, instruments
and sounds.

**Working now:** step sequencer, piano roll, synth, MIDI and computer-keyboard recording, a synthesized boom bap
kit, WAV browser, song arrangement with audio clips and automation, auto-routed mixer with eight effects, a visual eight-band EQ among them, and shared reverb and delay, WAV, FLAC and MP3 export
of the song or each track, loudness matching, undo, save and open. Unsaved work survives a crash, and every save keeps a version you can go back to.
Ctrl+K finds any action by name.
A walkthrough in the guide shows newcomers how to make a first beat, and a demo song shows where it can go.
Audio recording into the song, with a count-in and automatic delay correction.
Loop recording that keeps every pass as a take, and choosing the best parts of each.
Re-recording just part of a take, with a bar of lead-in, keeping the old version too.
A crash loses at most the last moments of a recording in progress.
Hearing yourself while recording, plain or through any mixer track.
A choice of sound output and buffer size.
Dropping WAV files on the beat, from the browser or a file manager, to replace, layer or add sounds.
A built-in kit of recorded drums, free to use in anything.
A Sound Library of free drums, basses, keys, strings and winds, downloaded only when you ask, checked, and easy to remove.
Your own instruments and sample packs in the library too, from an archive, a folder or a link.
CLAP and VST3 plugins, as instruments and effects, each in a process of its own so that a crash cannot take the song with it. Their own windows open too, and what you change there is saved and can be undone. When a plugin needs time to work, everything else waits for it.
Rows that play a hardware synth over MIDI, in time with the rest. Sustain pedal, pitch wheel and mod wheel.
Each row can have its own swing, and single hits can play early, late or as a roll. Sounds can be trimmed, reversed, faded, and stretched or tuned without one changing the other.
**MIDI devices** shows everything that is connected, and can send the tempo to drum machines and sequencers.
Knobs and faders of a MIDI controller can be linked to nearly any control.
What you move while the song plays can be recorded as automation, wheels included.
Drum pads for the rows of a beat, played by mouse, computer keys or a MIDI pad controller, whichever notes it sends.
A chopper that cuts a loop at its hits or into equal parts, with a row and a pad for each piece.
SFZ instruments and SoundFonts (SF2 and SF3), and FLAC, OGG, MP3 and AIFF files as well as WAV.
Layers: up to six sounds on one row, each with its own level, tuning and start time.
An AppImage, which runs on most Linux systems without installing anything.
A Flatpak, with sound, recording and MIDI keyboards working inside its sandbox.
A guide inside the app, beside the editors, that can be searched. Press F1.
Mixing on several processor cores when a song is big enough to need it, with exactly the same sound as on one.

## Build and run

Install [Tauri's Linux prerequisites](https://v2.tauri.app/start/prerequisites/), Rust and Node, then:

    cd app && npm install && npm run build && cd ..
    cargo run --release -p headnod --features tauri/custom-protocol -- --demo

## Package

    packaging/build-appimage.sh      # needs podman; writes dist/*.AppImage

It builds inside Ubuntu 22.04, so the result also runs on older systems. To test it, set `HEADNOD_BIN` for
`smoke.py` to its path, and use the `WebKitWebDriver` from Ubuntu's `webkit2gtk-driver`, because the versions have to match.

    packaging/build-flatpak.sh       # needs the tools listed in it; writes dist/Headnod.flatpak
    flatpak install --user dist/Headnod.flatpak

To test it, point `HEADNOD_BIN` to a script that runs
`flatpak run --die-with-parent --share=network --filesystem=/tmp io.github.justdr00py.Headnod "$@"`.
Before it can go on Flathub, the repository has to be public and the `.metainfo.xml` file needs screenshots.

## Checks

    cargo test                       # model, engine, projects
    (cd app && npm test)             # interface logic
    python3 -I app/e2e/smoke.py      # drives the built app (needs WebKitWebDriver and pactl)
    cargo run --release -p cli -- check-audio   # also builds what smoke.py needs
    cargo run --release -p cli -- check-load    # plays a big song silently and counts dropouts
    target/release/headnod --bench

Project files are described in [docs/project-format.md](docs/project-format.md). Licence: GPL-3.0-or-later.

VST is a registered trademark of Steinberg Media Technologies GmbH.
