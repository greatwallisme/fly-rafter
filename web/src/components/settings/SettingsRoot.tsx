/** The floating settings overlay (LEDGER C1/C2; the dsh `SettingsRoot` modal
 * in `dom/07-settings-general.body.html`).
 *
 * dsh opens Settings as a centered portalled dialog over the conversation
 * column: a title with `Open configuration file` + `×`, and a left navigation
 * (General / Models / Built-in plugins / Agent presets) beside the active
 * section. This build renders the same modal shape — it is opened from the
 * sidebar-foot `More → Settings`, closes on Escape / mask click / `×`, and
 * navigates the four sections. The section set is this module's registry
 * projection (one entry per fr assembly row the page edits); the page still
 * lists any row the deployment does not serve with its unavailable line rather
 * than hiding it.
 */

import { useEffect, useRef, useState, type JSX, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { elevateModalRoot } from '../menu/elevate-modal.ts'
import { useModalLayer } from '../menu/useModalLayer.ts'

/** One registered section. */
export interface SettingsSectionRow {
  readonly id: string
  readonly order: number
  readonly label: string
  /** The fr namespace this section edits; absent for the local-preference and
   * plugins sections (which own no settings namespace). */
  readonly ns?: string
  /** Rendered content; called only when the section is current. */
  readonly render: () => ReactNode
}

/** The overlay's presentation inputs. */
export interface SettingsOverlayProps {
  readonly rows: readonly SettingsSectionRow[]
  readonly open: boolean
  readonly activeId: string | undefined
  readonly onSelect: (id: string) => void
  readonly onClose: () => void
  /** Header actions (owner-only document opener, and similar). */
  readonly actions?: ReactNode
}

/** Render the settings modal in a body portal. */
export function SettingsOverlay(props: SettingsOverlayProps): JSX.Element | null {
  const rows = [...props.rows].sort((left, right) => left.order - right.order)
  // Entries can unmount underneath the requested id, so the render-time
  // projection falls back to the first row when the id is gone.
  const active = rows.find(row => row.id === props.activeId)?.id ?? rows[0]?.id
  const current = rows.find(row => row.id === active)
  const dialog = useRef<HTMLDivElement>(null)
  const backdrop = useRef<HTMLDivElement>(null)
  useModalLayer(dialog, props.open, props.onClose)
  useEffect(() => elevateModalRoot(backdrop.current, props.open), [props.open])

  if (!props.open) return null
  return createPortal(
    <div ref={backdrop} data-fr-modal-root className="settingsOverlayMask" onPointerDown={(event) => {
      // Mask click closes; a press inside the dialog never bubbles here
      // (the panel stops its own pointerdown).
      if (event.target === event.currentTarget) props.onClose()
    }}>
      <div
        ref={dialog}
        tabIndex={-1}
        className="settingsOverlayPanel"
        role="dialog"
        aria-modal="true"
        aria-label="设置"
        data-shortcut-modal="settings"
        data-testid="settings-overlay"
        onPointerDown={(event) => { event.stopPropagation() }}
      >
        <div className="settingsOverlayHead">
          <h1 className="settingsOverlayTitle">设置</h1>
          <div className="settingsOverlayHeadActions">
            {props.actions}
            <button type="button" className="settingsOverlayClose" aria-label="关闭设置" onClick={props.onClose}>
              <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m4 4 8 8M12 4l-8 8" strokeLinecap="round" /></svg>
            </button>
          </div>
        </div>
        <div className="settingsOverlayBody">
          <nav className="settingsOverlayNav" role="tablist" aria-label="设置分区" aria-orientation="vertical">
            {rows.map(row => {
              const selected = row.id === active
              return (
                <button
                  key={row.id}
                  type="button"
                  role="tab"
                  id={`settings-tab-${row.id}`}
                  aria-selected={selected}
                  aria-controls={`settings-panel-${row.id}`}
                  data-active={selected ? 'true' : undefined}
                  className={selected ? 'settingsNavItem settingsNavItemActive' : 'settingsNavItem'}
                  onClick={() => {
                    props.onSelect(row.id)
                  }}
                >
                  {row.label}
                </button>
              )
            })}
          </nav>
          <div
            className="settingsOverlayContent"
            role="tabpanel"
            id={current === undefined ? undefined : `settings-panel-${current.id}`}
            aria-labelledby={current === undefined ? undefined : `settings-tab-${current.id}`}
          >
            {current === undefined ? <p className="settingsEmpty">没有可编辑的设置节</p> : current.render()}
          </div>
        </div>
      </div>
    </div>,
    document.body,
  )
}

/** Whether the page runs as the owner (the document opener is owner-only; the
 * dsh shell gates it on `ctx.remote.$host.isLoopback`). */
export function isOwnerPage(): boolean {
  const snapshot = (globalThis as { __FR_REMOTE_ACCESS__?: { readonly owner?: boolean } }).__FR_REMOTE_ACCESS__
  return snapshot?.owner === true
}

/** The section registry order: sections are ordered as the overlay presents
 * them. The list is data (fr row ids), not behavior, so a section whose row the
 * deployment does not compose is simply absent from the describe answer and
 * renders its unavailable line. */
export const SECTION_ORDER = {
  web: 10,
  models: 20,
  agentPreset: 25,
  approval: 30,
  sandbox: 35,
  compaction: 40,
  agentLoop: 50,
  shell: 60,
  subagent: 70,
  webTools: 80,
  mcp: 85,
  appearance: 90,
  shortcuts: 100,
  plugins: 110,
} as const

/** Route one settings-nav selection: the Plugins entry is a jump to the
 * Plugins main panel (close the settings overlay and open that panel); every
 * other id stays inside the overlay. Extracted so the navigation contract is
 * testable without a DOM. */
export function selectSettingsSection(
  id: string,
  select: (id: string) => void,
  close: () => void,
  openPlugins: () => void,
): void {
  if (id === 'plugins') {
    close()
    openPlugins()
    return
  }
  select(id)
}

/** The overlay's shell state (open flag, active section). */
export function useSettingsShell(initial: string | undefined): {
  readonly open: boolean
  readonly activeId: string | undefined
  readonly openPanel: (id?: string) => void
  readonly close: () => void
  readonly select: (id: string) => void
} {
  const [open, setOpen] = useState(false)
  const [activeId, setActiveId] = useState<string | undefined>(initial)
  return {
    open,
    activeId,
    openPanel: (id) => {
      if (id !== undefined) setActiveId(id)
      setOpen(true)
    },
    close: () => {
      setOpen(false)
    },
    select: setActiveId,
  }
}
