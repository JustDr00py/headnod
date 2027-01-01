import { pieces } from './guide'

export const Line = ({ text }: { text: string }) => <li>{pieces(text).map((p, i) => (
  p.kind === 'key' ? <kbd key={i}>{p.text}</kbd> : p.kind === 'name' ? <b key={i}>{p.text}</b> : p.text
))}</li>
