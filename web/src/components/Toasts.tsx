/** Toast surface (W1-e-3; sample `.toastWrap`/`.toast` DOM verbatim). */

import type { JSX } from 'react'
import type { ToastLine } from '../state/app-store.ts'

/** The toast wrap. */
export function Toasts(props: { readonly lines: readonly ToastLine[] }): JSX.Element {
  return (
    <div className="toastWrap" id="toastWrap" aria-live="polite">
      {props.lines.map((line) => (
        <div className="toast" key={`${String(line.id)}`}>{line.text}</div>
      ))}
    </div>
  )
}
