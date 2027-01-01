# Headnod

A free, open-source studio for making beats on Linux. Program drums, play melodies, record, arrange a whole song,
mix it and export it. It has its own design, instruments and sounds, and starts with a boom bap kit ready to play.

![The step sequencer with a boom bap beat, above the mixer](docs/pictures/beat.png)

> **This is version 0.9, for trying out.** It is checked by many automatic tests, but few people have used it with
> their own microphones, MIDI gear and plugins. Please [report what goes wrong](https://github.com/JustDr00py/headnod/issues).

## Install

Get a file from the [Releases page](https://github.com/JustDr00py/headnod/releases). It needs a 64-bit Intel or AMD computer.

**Flatpak**, which adds Headnod to your app menu. Your system needs [Flatpak](https://flatpak.org/setup/):

    flatpak install --user Headnod.flatpak

**AppImage**, which runs without installing anything, on systems from 2022 or later. Allow it to run in your file
manager's Properties, or with this, and open it:

    chmod +x Headnod_*.AppImage

The Flatpak only sees plugins that are in your home folder. Use the AppImage for plugins installed with your system.

## Your first beat

Headnod opens with an empty beat. **Make a beat step by step** takes you from the first kick to an exported song,
and **Hear a finished one** opens a demo song to take apart. Press F1 for the guide, and Ctrl+K to find anything by name.

## What it does

**Beats.** Steps with their own loudness, timing, rolls and swing. Up to six sounds layered on a row. Drum pads,
for the mouse, computer keys or a MIDI pad controller. A chopper that cuts loops into pieces.

**Melodies.** A piano roll with scales, chords and ghost notes, a built-in synth, and playing from a MIDI or
computer keyboard.

![The piano roll with a melody, and the synth's controls](docs/pictures/notes.png)

**Songs.** Patterns, audio and automation on lanes. Recording with a count-in, several takes, the best parts of
each, and another go at just one part.

![A song arranged from patterns](docs/pictures/song.png)

**Sounds.** A kit of recorded drums, and a library of free instruments to download when you want them. Your own WAV,
FLAC, OGG, MP3 and AIFF files, SFZ instruments and SoundFonts. Sounds can be trimmed, reversed, stretched and tuned.

**Mixing.** Each sound gets its own mixer track by itself. Eight effects, an EQ you can see among them, shared
reverb and delay, and automation for nearly any control.

![The EQ, with the sound of the song behind its curve](docs/pictures/eq.png)

**Plugins and gear.** CLAP and VST3 instruments and effects, each in a process of its own, so that one that crashes
doesn't take your song with it. Hardware synths over MIDI, tempo for drum machines, and knobs linked to controls.

**Export.** WAV, FLAC or MP3, with matched loudness if you want it. Each track as a WAV or FLAC file too.

**Safety.** Undo for every edit. Unsaved work survives a crash, and every save keeps a version you can go back to.

### What it doesn't do yet

- Run on Windows or macOS
- Open projects from other studios, or read and write MIDI files
- Run VST2 or LV2 plugins

## Your privacy

Headnod has no accounts and sends nothing about you anywhere. It only goes online when you download a sound pack.

## Taking part

Bug reports and ideas are welcome in the [issues](https://github.com/JustDr00py/headnod/issues). The version is at the
bottom of the guide (F1). [docs/building.md](docs/building.md) explains how to build, test and package Headnod, and
[docs/project-format.md](docs/project-format.md) describes its project files.

## Licence

Headnod is free software under the [GNU GPL, version 3 or later](LICENSE). Music you make with it is yours.

The recorded drums come from Karoryfer Samples, who gave them to the public domain: [details](assets/kit/README.md).
The library shows the maker and licence of each pack. Some ask you to name the maker when you share your music.
[THIRD-PARTY.txt](THIRD-PARTY.txt) lists the other software that Headnod is built with.

VST is a registered trademark of Steinberg Media Technologies GmbH.
