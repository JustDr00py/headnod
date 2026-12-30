import type { Synth } from './store'

export const PRESETS: Record<string, Synth> = {
  'Round bass': { wave: 'triangle', detune: 0, sub: 0.7, noise: 0, cutoff: 320, resonance: 0.15, sweep: 1.2, sweep_decay: 0.18, attack: 0.004, decay: 0.5, sustain: 0.7, release: 0.09 },
  'Growl bass': { wave: 'saw', detune: 7, sub: 0.6, noise: 0, cutoff: 180, resonance: 0.45, sweep: 2.6, sweep_decay: 0.3, attack: 0.003, decay: 0.4, sustain: 0.6, release: 0.1 },
  'Dusty keys': { wave: 'triangle', detune: 9, sub: 0.1, noise: 0.03, cutoff: 900, resonance: 0.1, sweep: 1.4, sweep_decay: 0.35, attack: 0.004, decay: 1.4, sustain: 0.25, release: 0.35 },
  'Smoky lead': { wave: 'square', detune: 5, sub: 0.15, noise: 0.02, cutoff: 1100, resonance: 0.25, sweep: 0.8, sweep_decay: 0.4, attack: 0.02, decay: 0.4, sustain: 0.75, release: 0.18 },
  Pluck: { wave: 'saw', detune: 6, sub: 0, noise: 0, cutoff: 350, resonance: 0.3, sweep: 3.4, sweep_decay: 0.16, attack: 0.001, decay: 0.45, sustain: 0, release: 0.25 },
  'Tape pad': { wave: 'saw', detune: 18, sub: 0.2, noise: 0.04, cutoff: 650, resonance: 0.1, sweep: 0.6, sweep_decay: 1.8, attack: 0.5, decay: 1.5, sustain: 0.8, release: 1.4 },
}
