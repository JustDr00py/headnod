import 'react'

declare module 'react' {
  interface CSSProperties {
    /** The colour of the sound or pattern an element stands for. */
    '--tint'?: string
  }
}
