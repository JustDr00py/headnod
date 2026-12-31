# OpenStudio (working title)

An open-source beat-making studio for Linux, with a Rust audio engine. It has its own design, instruments
and sounds. The name will change before release, because another open-source project already uses it.

**Working now:** step sequencer, piano roll, synth, MIDI and computer-keyboard recording, a synthesized boom bap
kit, WAV browser, song arrangement with audio clips and automation, auto-routed mixer with eight effects and shared reverb and delay, WAV export of the
song or each track, undo, save and open. Unsaved work survives a crash, and every save keeps a version you can go back to.
Ctrl+K finds any action by name.
Audio recording into the song, with a count-in and automatic delay correction.
Loop recording that keeps every pass as a take, and choosing the best parts of each.
A crash loses at most the last moments of a recording in progress.
Hearing yourself while recording, plain or through any mixer track.
A choice of sound output and buffer size.
An AppImage, which runs on most Linux systems without installing anything.
**Next:** a Flatpak and the final name.

## Build and run

Install [Tauri's Linux prerequisites](https://v2.tauri.app/start/prerequisites/), Rust and Node, then:

    cd app && npm install && npm run build && cd ..
    cargo run --release -p openstudio --features tauri/custom-protocol -- --demo

## Package

    packaging/build-appimage.sh      # needs podman; writes dist/*.AppImage

It builds inside Ubuntu 22.04, so the result also runs on older systems. To test it, set `OPENSTUDIO_BIN` for
`smoke.py` to its path, and use the `WebKitWebDriver` from Ubuntu's `webkit2gtk-driver`, because the versions have to match.

## Checks

    cargo test                       # model, engine, projects
    (cd app && npm test)             # interface logic
    python3 -I app/e2e/smoke.py      # drives the built app (needs WebKitWebDriver and pactl)
    cargo run --release -p cli -- check-audio   # also builds what smoke.py needs
    target/release/openstudio --bench

Project files are described in [docs/project-format.md](docs/project-format.md). Licence: GPL-3.0-or-later.
