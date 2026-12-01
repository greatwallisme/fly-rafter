/** The right dock (LEDGER I: the dsh `ui-sidebar-right` column).
 *
 * dsh attaches a right column to the conversation: a tab strip with dockkit
 * chrome (Split / Fullscreen / Collapse), and panes such as Workspace files /
 * terminal / browser / document preview. Phase 4 lands the minimum shell needed
 * to host the terminal that used to occupy the conversation's center tab: one
 * `terminal` pane plus the close control. The rest of the dock suite
 * (files/browser/documentpreview tabs, real split, fullscreen, drag) is Phase 5
 * (LEDGER I2/I5-I9) — this shell renders only the pane it can drive, so it
 * never advertises an empty tab.
 */

import type { JSX } from 'react'
import { TerminalPage } from '../TerminalPage.tsx'
import type { RpcCaller } from '../../transport/rpc.ts'
import type { TerminalStreams } from '../../api/terminal.ts'

/** Props for the right dock. */
export interface RightDockProps {
  readonly rpc: RpcCaller
  readonly streams: TerminalStreams | undefined
  readonly sessionId: string | undefined
  /** Collapses the dock back to its closed state (the strip Close raises this;
   * the header `···` toggle also drives the open flag). */
  readonly onClose: () => void
}

/** The right-dock chrome + the terminal pane. */
export function RightDock(props: RightDockProps): JSX.Element {
  return (
    <div className="rdRoot" id="rightDock" data-testid="right-dock">
      <div className="rdStrip" role="tablist" aria-label="右侧栏">
        <button
          type="button"
          className="rdTab rdTabActive"
          role="tab"
          aria-selected
          data-dock-tab="terminal"
        >
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="m3 5 3 3-3 3M8 11.5h5" strokeLinecap="round" strokeLinejoin="round" /></svg>
          <span className="rdTabTitle">终端</span>
        </button>
        <span className="rdStripFill" />
        <div className="rdStripChrome">
          <button
            type="button"
            className="rdIconBtn"
            aria-label="收起右侧栏"
            title="收起右侧栏"
            onClick={props.onClose}
          >
            <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><rect x="1.5" y="2.5" width="13" height="11" rx="2" /><path d="M10 2.5v11" /></svg>
          </button>
        </div>
      </div>
      <div className="rdBody">
        <TerminalPage rpc={props.rpc} streams={props.streams} sessionId={props.sessionId} />
      </div>
    </div>
  )
}
