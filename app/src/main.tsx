import { createRoot } from 'react-dom/client'
import { App } from './App'
import { runBench } from './bench'
import './style.css'

const root = document.getElementById('root')!
if (location.hash.startsWith('#bench')) void runBench(root, location.hash === '#bench-empty' ? 0 : 5000)
else createRoot(root).render(<App />)
