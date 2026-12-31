/** Colours used on canvases. The same values are set as CSS variables in style.css. */
export const INK = {
  base: '#12171b', well: '#171d22', panel: '#1c242a', raised: '#26313a', line: '#2f3c46',
  strong: '#4a5c68', cream: '#f3e8d0', soft: '#93a1a8', coral: '#ff7452', mint: '#7fd1a8',
}

const COLORS = ['#f2b872', '#7fd1a8', '#f08c78', '#86b9e8', '#c79ae0', '#d3cc74', '#6fcdd0', '#e89ac0']
export const patternColor = (id: number) => COLORS[id % COLORS.length]!
/** Channel ids go up in twos, because each channel is created with its mixer track. */
export const channelColor = (id: number) => COLORS[(id >> 1) % COLORS.length]!
