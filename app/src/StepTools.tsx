import { type Channel, edit, type Tool, useStore } from './store'
import { channelColor } from './theme'
import { Knob } from './ui'

const TOOLS: { tool: Tool; label: string; hint: string }[] = [
  { tool: 'steps', label: 'Steps', hint: 'Click or drag to paint steps · right-drag or Shift-drag up and down to set how hard one hits' },
  { tool: 'volume', label: 'Volume', hint: 'Drag up or down on a step to set how hard it hits' },
  { tool: 'timing', label: 'Timing', hint: 'Drag a step left for early or right for late · double-click to put it back' },
  { tool: 'rolls', label: 'Rolls', hint: 'Click a step to hit it 2, 3, 4, 6 or 8 times · right-click to go back' },
]

/** Chooses what dragging on a step does, and how much the chosen row swings. */
export function StepTools({ channel, swing }: { channel: Channel | undefined; /** The song's. */ swing: number }) {
  const tool = useStore((s) => s.tool)
  return (
    <div className="stepTools">
      <div className="choice" role="group" aria-label="What dragging on a step changes">
        {TOOLS.map((t) => <button key={t.tool} className={t.tool === tool ? 'on' : ''} aria-pressed={t.tool === tool} title={t.hint} onClick={() => useStore.setState({ tool: t.tool })}>{t.label}</button>)}
      </div>
      <span className="hint">{TOOLS.find((t) => t.tool === tool)!.hint}</span>
      {channel && <div className="ownSwing">
        <Knob small label={`${channel.name} swing`} value={channel.swing ?? swing} min={0} max={1} reset={swing} show={(v) => `${Math.round(v * 100)}%`} color={channelColor(channel.id)}
          onChange={(v) => edit({ type: 'setChannelSwing', channel: channel.id, swing: v }, true)} />
        <span>{channel.name} swing {Math.round((channel.swing ?? swing) * 100)}%</span>
        {channel.swing === undefined ? <span className="hint">as the song</span>
          : <button className="quiet" title="Use the swing at the top again" onClick={() => edit({ type: 'setChannelSwing', channel: channel.id, swing: null })}>Follow the song</button>}
      </div>}
    </div>
  )
}
