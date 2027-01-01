# Building Headnod

Install [Tauri's Linux prerequisites](https://v2.tauri.app/start/prerequisites/), the development files of ALSA and
D-Bus (`libasound2-dev libdbus-1-dev`, or `alsa-lib-devel dbus-devel`), Rust and Node, then:

    cd app && npm ci && npm run build && cd ..
    cargo run --release -p headnod --features tauri/custom-protocol -- --demo

## Where things are

| Folder | What is in it |
|---|---|
| `crates/model` | The project, and every edit as a command that can be undone |
| `crates/dsp` | Synth, samples and effects |
| `crates/engine` | Playback, recording, MIDI and mixing. Its audio callback never allocates, waits or frees |
| `crates/plugins` | CLAP and VST3 plugins, each in a process of its own |
| `crates/project` | Saving, versions, crash recovery and exported files |
| `crates/library` | Sound packs |
| `crates/cli` | Rendering and measuring without a window |
| `app/src-tauri` | The desktop app. It owns the project, and sends the interface a view of it |
| `app/src` | The interface |

## Checks

    cargo test --workspace           # everything in Rust
    (cd app && npm test)             # interface logic
    python3 -I app/e2e/smoke.py      # drives the built app (needs WebKitWebDriver and pactl)
    cargo run --release -p cli -- check-audio   # also builds what smoke.py needs
    cargo run --release -p cli -- check-load    # plays a big song silently and counts dropouts
    target/release/headnod --bench

`smoke.py` also needs the example plugins and MIDI devices:

    cargo build --release -p plugins --examples
    cargo build --release -p engine --examples

## Packages

    packaging/build-appimage.sh      # needs podman; writes dist/*.AppImage

It builds inside Ubuntu 22.04, so the result also runs on older systems. To test it, set `HEADNOD_BIN` for
`smoke.py` to its path, and use the `WebKitWebDriver` from Ubuntu's `webkit2gtk-driver`, because the versions have to match.

    packaging/build-flatpak.sh       # needs the tools listed in it; writes dist/Headnod.flatpak
    flatpak install --user dist/Headnod.flatpak

To test it, point `HEADNOD_BIN` to a script that runs
`flatpak run --die-with-parent --share=network --filesystem=/tmp io.github.justdr00py.Headnod "$@"`.

## A new version

1. Change `version` in `Cargo.toml`, which everything else reads, and run `cargo update --workspace`.
2. Add a `<release>` to the `.metainfo.xml` file in `packaging/flatpak`.
3. After any change to dependencies, run `python3 packaging/licences.py`. The automatic checks notice if it was forgotten.
