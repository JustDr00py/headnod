import { type RefObject, useEffect, useRef } from 'react'

/** Places that sounds can be dropped on. Positions are in page pixels. */
interface DropZone {
  /** Shows where a sound would land, and says what dropping it there does. Empty if nothing. */
  over: (x: number, y: number) => string
  leave: () => void
  drop: (paths: string[], x: number, y: number) => void
}

const zones = new Map<Element, DropZone>()
let current: DropZone | null = null

function zoneAt(x: number, y: number): DropZone | null {
  for (let e = document.elementFromPoint(x, y); e; e = e.parentElement) {
    const zone = zones.get(e)
    if (zone) return zone
  }
  return null
}

export function dragLeave() {
  current?.leave()
  current = null
}

export function dragOver(x: number, y: number): string {
  const zone = zoneAt(x, y)
  if (zone !== current) dragLeave()
  current = zone
  return zone?.over(x, y) ?? ''
}

/** False if nothing there takes sounds. */
export function dropSounds(paths: string[], x: number, y: number): boolean {
  const zone = zoneAt(x, y)
  dragLeave()
  zone?.drop(paths, x, y)
  return zone !== null
}

/** Lets sounds be dropped on an element. */
export function useDropZone(element: RefObject<HTMLElement | null>, zone: DropZone) {
  const latest = useRef(zone)
  latest.current = zone
  useEffect(() => {
    const target = element.current!
    const stable: DropZone = { over: (x, y) => latest.current.over(x, y), leave: () => latest.current.leave(), drop: (...a) => latest.current.drop(...a) }
    zones.set(target, stable)
    return () => {
      zones.delete(target)
      if (current === stable) current = null
    }
  }, [element])
}
