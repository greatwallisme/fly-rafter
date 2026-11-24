/** Application shell; the core-face components arrive with W1-e-3. */
import type { JSX } from 'react'

export function App(): JSX.Element {
  return (
    <div className="fr-app-frame">
      <main className="fr-app-main">
        <p className="fr-app-note">Fly Rafter web entry: transport lands in W1-e-2.</p>
      </main>
    </div>
  )
}
