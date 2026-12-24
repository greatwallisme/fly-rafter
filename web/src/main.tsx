/** Browser entry for the Fly Rafter web client.
 *
 * Stylesheet order is fixed (`tokens`, `theme`, then the component sheets in
 * the order below); six cross-sheet selector collisions resolve by that
 * order, so a sheet must never be re-ordered. The `dsh-*` token sheets ride
 * between `theme` and the component sheets; the slice sheets
 * (`plan-goal`/`schedule`/`terminal-jobs`/`subagent`) come after them, and
 * the fr-owned `brand.css` (2px radius/scrollbar overrides + brand mask)
 * comes last so its token overrides win deterministically.
 */
import { validationError } from './api/errors.ts'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import './styles/tokens.css'
import './styles/theme.css'
import './styles/dsh-base.css'
import './styles/dsh-elevation-font.css'
import './styles/dsh-scrollbar.css'
import './styles/dsh-corner-shape.css'
import './styles/dsh-focus.css'
import './styles/layout.css'
import './styles/sidebar.css'
import './styles/conversation.css'
import './styles/chat.css'
import './styles/composer.css'
import './styles/tool.css'
import './styles/blocks.css'
import './styles/logview.css'
import './styles/modals.css'
import './styles/roster.css'
import './styles/plan-goal.css'
import './styles/schedule.css'
import './styles/terminal-jobs.css'
import './styles/subagent.css'
import './styles/feedback.css'
import './styles/composer-slash.css'
import './styles/menu.css'
import './styles/session-actions.css'
import './styles/settings.css'
import './styles/shell.css'
import './styles/brand.css'
import { App } from './App'
import { bootAppearance } from './components/theme.ts'

// Paint the stored appearance before the shell mounts, so the first frame is
// not a flash of the wrong palette (the dsh boot-theme body script's fr form;
// fr keeps the preference in localStorage — see components/theme.ts).
bootAppearance()

const el = document.getElementById('root')
if (el === null) throw validationError('web app: missing #root')
createRoot(el).render(
  <StrictMode>
    <App />
  </StrictMode>,
)
