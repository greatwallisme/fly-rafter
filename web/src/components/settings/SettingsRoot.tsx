/** The settings page shell (W6-d; the sample's `viewArea#viewSettings` +
 * `pmPage` shape, with the section nav rendered as the page's tab row).
 *
 * Component truth for this slice is `doc/appendix-web-sample/index.html:218-300`
 * (a centered, scrolling `pmPage` with a `pageHead` and one card column per
 * section) — NOT a modal overlay. dsh's `SettingsRoot` is a portalled dialog
 * because dsh opens settings from a sidebar-foot trigger; fr's sidebar emits a
 * center-view change (`data-panel="settings"`), so the page renders in the
 * conversation column exactly as the sample draws it. The section list is this
 * module's registry projection: one entry per fr assembly row the page edits
 * (2026-11-27 user decision: build sections from fr row ids, not dsh entry ids).
 */

import { useEffect, useState, type JSX, type ReactNode } from 'react'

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

/** The shell's presentation inputs. */
export interface SettingsRootProps {
  readonly rows: readonly SettingsSectionRow[]
  readonly open: boolean
  readonly activeId: string | undefined
  readonly onSelect: (id: string) => void
  readonly onClose: () => void
  /** Header actions (owner-only document opener, and similar). */
  readonly actions?: ReactNode
}

/** Render the settings page inside the conversation column. */
export function SettingsRoot(props: SettingsRootProps): JSX.Element | null {
  const rows = [...props.rows].sort((left, right) => left.order - right.order)
  // Entries can unmount underneath the requested id, so the render-time
  // projection falls back to the first row when the id is gone.
  const active = rows.find(row => row.id === props.activeId)?.id ?? rows[0]?.id
  const current = rows.find(row => row.id === active)

  useEffect(() => {
    if (!props.open) return
    const onKeyDown = (event: KeyboardEvent): void => {
      // Escape leaves the page, the same gesture the terminal view uses (the
      // sample has no modal to dismiss).
      if (event.key === 'Escape' && event.target instanceof HTMLElement
        && event.target.closest('input, textarea') === null) {
        props.onClose()
      }
    }
    document.addEventListener('keydown', onKeyDown)
    return () => {
      document.removeEventListener('keydown', onKeyDown)
    }
  }, [props.open, props.onClose])

  if (!props.open) return null
  return (
    <div className="viewArea settingsView" id="viewSettings">
      <div className="pmPage">
        <div className="pageHead">
          <div className="pageHeading">
            <h1 className="pageTitle">设置</h1>
            <p className="pageIntro">外观、模型与审批行为在此配置</p>
          </div>
          {props.actions}
        </div>
        <div className="settingsTabs" role="tablist" aria-label="设置分区">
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
                className={selected ? 'settingsTab settingsTabActive' : 'settingsTab'}
                onClick={() => {
                  props.onSelect(row.id)
                }}
              >
                {row.label}
              </button>
            )
          })}
        </div>
        <div
          className="settingsPanelBody"
          role="tabpanel"
          id={current === undefined ? undefined : `settings-panel-${current.id}`}
          aria-labelledby={current === undefined ? undefined : `settings-tab-${current.id}`}
        >
          {current === undefined ? <p className="settingsEmpty">没有可编辑的设置节</p> : current.render()}
        </div>
      </div>
    </div>
  )
}

/** Whether the page runs as the owner (the document opener is owner-only; the
 * dsh shell gates it on `ctx.remote.$host.isLoopback`). */
export function isOwnerPage(): boolean {
  const snapshot = (globalThis as { __FR_REMOTE_ACCESS__?: { readonly owner?: boolean } }).__FR_REMOTE_ACCESS__
  return snapshot?.owner === true
}

/** The section registry order: sections are ordered as the page presents them.
 * The list is data (fr row ids), not behavior, so a section whose row the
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
  appearance: 90,
  plugins: 100,
} as const

/** The state the settings page keeps (open flag, active section). */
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
