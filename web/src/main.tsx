/** Browser entry for the Fly Rafter web client. */
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './styles/tokens.css'
import './styles/dsh-base.css'
import './styles/dsh-elevation-font.css'
import './styles/dsh-scrollbar.css'
import './styles/dsh-corner-shape.css'
import './styles/dsh-focus.css'
import './styles/theme.css'
import './styles/plan-goal.css'
import './styles/schedule.css'
import './styles/terminal-jobs.css'
import { App } from './App'

const el = document.getElementById('root')
if (el === null) throw new Error('web app: missing #root')
createRoot(el).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
