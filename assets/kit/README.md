# Built-in kit

Recorded drums, 48 kHz, 16-bit stereo. All of them come from recordings that Karoryfer Samples released under
CC0 1.0 (public domain), and these versions are CC0 1.0 too.

| Sound | Source | What was done |
|---|---|---|
| Kick, Snare, Low tom, High tom | [Gogodze Phu II](https://github.com/sfzinstruments/karoryfer.gogodze-phu-vol-ii), commit 69a0274 | One hit, trimmed, low rumble removed, gentle saturation. The kick has more bass |
| Soft snare, Rim, Open hat | The same | One hit, trimmed, low rumble removed |
| Closed hat | The same | One hit, trimmed, low rumble removed, gentle saturation |
| Clap | [Body percussion](https://github.com/sfzinstruments/body_percussion), commit 4ac9d89 | Four claps a few milliseconds apart, gentle saturation |
| Snap | The same | One snap, trimmed, gentle saturation |

The shaker, bass, keys and vinyl in the starter kit are synthesized in `crates/dsp/src/kit.rs`.
