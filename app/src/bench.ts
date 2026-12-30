import { invoke } from '@tauri-apps/api/core'

/** Scrolls a note roll for 8 seconds and reports frame times. No notes gives the display's own limit. */
export async function runBench(root: HTMLElement, count: number) {
  const canvas = document.createElement('canvas')
  root.append(canvas)
  const scale = devicePixelRatio
  canvas.width = innerWidth * scale
  canvas.height = innerHeight * scale
  canvas.style.cssText = 'width:100vw;height:100vh'
  const g = canvas.getContext('2d')!
  g.scale(scale, scale)
  const notes = Array.from({ length: count }, (_, i) => ({ x: (i * 37) % 6000, y: (i * 53) % 88, w: 10 + (i % 5) * 8 }))
  await invoke('play')

  const gaps: number[] = []
  let draw = 0
  let last = 0
  const begin = performance.now()
  const frame = (now: number) => {
    if (last) gaps.push(now - last)
    last = now
    const t = performance.now()
    const scroll = ((now - begin) * 0.6) % 4000
    if (count) {
    g.fillStyle = '#182026'
    g.fillRect(0, 0, innerWidth, innerHeight)
    g.fillStyle = '#f0e2c4'
    for (const n of notes) {
      const x = n.x - scroll
      if (x < innerWidth && x + n.w > 0) g.fillRect(x, n.y * 9, n.w, 8)
    }
    }
    draw = Math.max(draw, performance.now() - t)
    if (now - begin < 8000) return void requestAnimationFrame(frame)
    gaps.sort((a, b) => a - b)
    const at = (q: number) => gaps[Math.floor(gaps.length * q)]!.toFixed(1)
    void invoke('bench_done', {
      report: `${gaps.length} frames at ${canvas.width}x${canvas.height}, median ${at(0.5)} ms, 99% ${at(0.99)} ms, worst ${at(0.9999)} ms, slowest draw ${draw.toFixed(1)} ms`,
    })
  }
  requestAnimationFrame(frame)
}
