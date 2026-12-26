/** The conversation hero empty state (LEDGER D1/D2; the dsh `dom/08-
 * conversation-empty.html` hero: centered logo + title + `Preview` badge, a
 * `Choose workspace` / `Standard mode` row, and the dashed composer above).
 *
 * dsh shows this hero above the composer while a session has no turns. The
 * composer itself (with its base controls) sits inside the hero stack here.
 * The workspace chip is the dsh `WorkspaceChip` selector (WEB-05/10: always
 * a menu button; picking a workspace creates the session in it — the dsh
 * `connectBlank` create arm), and the mode seat is the agent-preset seat
 * (D64: the dsh `conversation.hero.agentPreset` > `ZfgWmq_seat` — one menu
 * button on the hero row, never a permanent sidebar list). Nothing here
 * invents a turn or a task.
 */

import { useEffect, useState, type JSX } from 'react'
import { workspaceBaseline, type WorkspaceBaseline, type WorkspaceView } from '../api/workspace.ts'
import type { RpcCaller } from '../transport/rpc.ts'
import { workspaceTitleOf } from './presentation.ts'
import { BrandMark } from './BrandMark.tsx'
import { Menu, MenuItemButton } from './menu/Menu.tsx'

/** One preset roster entry the seat menu renders. */
export interface HeroPresetOption {
  readonly id: string
  readonly name?: string
  readonly description?: string
  /** The preset a session naming none composes (the roster's isDefault). */
  readonly isDefault?: boolean
}

/** Props for the hero workspace row. */
export interface HeroShellProps {
  /** The selected session's id (absent = the landing no-session state). */
  readonly sessionId: string | undefined
  /** The session's workspace cwd (the chip label's loading bridge). */
  readonly cwd: string | undefined
  /** The permission-mode label (the same value the header shows; also the
   * no-roster fallback chip's label). */
  readonly modeLabel: string
  /** The agent-preset roster (D64): present mounts the `Standard mode ▾`
   * seat; a refusal keeps the plain label (capability honesty). */
  readonly presetOptions?: readonly HeroPresetOption[]
  /** The staged new-session preset composition (the seat parks on it). */
  readonly stagedPreset?: string
  /** Picks a preset for the staged new session (the seat menu's write). */
  readonly onPickPreset?: (presetId: string) => void
  /** The workspace picker's open flag (AppView owns it so the inert
   * composer card can raise the same menu — WEB-10). */
  readonly pickerOpen: boolean
  /** Opens/closes the workspace picker menu. */
  readonly onPickerOpenChange: (open: boolean) => void
  /** Adopts a picked workspace: creates the session in it. Raises on a
   * refusal; the seat reverts its pending echo (the dsh pick handler). */
  readonly onPickWorkspace: (workspaceId: string) => Promise<void>
  /** The `/api` caller (the roster read). */
  readonly rpc: RpcCaller
}

/** The hero workspace chip's label (the dsh ConversationContent resolution,
 * top-down): a just-picked workspace, the session's owning workspace, the
 * cwd basename bridging a still-loading roster, else the placeholder — a
 * session owning no listed workspace never resurrects the deleted folder's
 * name via cwd. */
export function heroWorkspaceChipTitleOf(params: {
  readonly hasSession: boolean
  readonly pendingTitle: string | undefined
  readonly sessionWorkspaceTitle: string | undefined
  readonly rosterReady: boolean
  readonly cwd: string | undefined
}): string | undefined {
  if (params.pendingTitle !== undefined) return params.pendingTitle
  if (!params.hasSession) return undefined
  if (params.sessionWorkspaceTitle !== undefined) return params.sessionWorkspaceTitle
  // A loaded roster without the owner answers the placeholder (never the
  // deleted folder's name via cwd); only a still-loading roster bridges.
  if (params.rosterReady || params.cwd === undefined || params.cwd === '') return undefined
  const base = workspaceTitleOf(params.cwd)
  return base !== '' ? base : undefined
}

/** The roster entry's chip label (the dsh `workspaceDisplayTitle`): an empty
 * title composes the default-workspace name. */
function workspaceDisplayTitle(title: string): string {
  return title === '' ? '默认工作区' : title
}

/** A small brand mark (the hero headline glyph). */
function HeroMark(): JSX.Element {
  return (
    <span className="heroMark" aria-hidden="true">
      <BrandMark size={26} />
    </span>
  )
}

/** The agent-preset seat (D64): the dsh `ZfgWmq_seat` shape — one menu
 * button on the hero workspace row; the menu rows carry the preset's name
 * and description, the parked row keeps the check. Without a roster entry
 * for the staged value the seat shows the hero's mode label (the same
 * honest fallback the header shows) — never an invented preset. */
function AgentPresetSeat(props: {
  readonly options: readonly HeroPresetOption[]
  readonly staged: string | undefined
  readonly modeLabel: string
  readonly onPick: ((presetId: string) => void) | undefined
}): JSX.Element {
  const [open, setOpen] = useState(false)
  const labelOf = (preset: HeroPresetOption): string => preset.name ?? preset.id
  // The parked preset: the staged pick, else the roster default the host
  // will actually compose (isDefault), else the first row (the dsh
  // seat-store's `current = staged ?? presets.find(isDefault)?.id ?? presets[0]?.id`).
  const parkedId = props.staged
    ?? props.options.find((preset) => preset.isDefault === true)?.id
    ?? props.options[0]?.id
  const parked = props.options.find((preset) => preset.id === parkedId)
  return (
    <Menu
      open={open}
      autoFocus
      align="start"
      // Portal mode: the non-portal card rides `.msSurface`'s
      // `position: relative`, which outranks `.menuList`'s absolute
      // positioning and stretches the hero row (the shared primitive's
      // other consumers are all portal menus).
      portal
      onClose={() => { setOpen(false) }}
      selectedId={parkedId}
      anchor={(
        <button
          type="button"
          className="heroOptionChip heroPresetSeat"
          data-hero-mode=""
          aria-haspopup="menu"
          aria-expanded={open}
          title="为新任务选择 agent preset"
          onClick={() => { setOpen((value) => !value) }}
        >
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M8 1.8 13 4.3v3.4c0 3-2.1 5.3-5 6.5-2.9-1.2-5-3.5-5-6.5V4.3L8 1.8Z" strokeLinejoin="round" /></svg>
          <span>{parked === undefined ? props.modeLabel : labelOf(parked)}</span>
          <svg className="heroPresetChevron" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m3 4.5 3 3 3-3" strokeLinecap="round" strokeLinejoin="round" /></svg>
        </button>
      )}
    >
      {props.options.map((preset) => (
        <MenuItemButton
          key={preset.id}
          separatorBefore={false}
          onSelect={() => {
            setOpen(false)
            props.onPick?.(preset.id)
          }}
        >
          <span className="heroPresetItemHead">
            <span className="heroPresetItemName">{labelOf(preset)}</span>
            {preset.id === parkedId
              ? (
                  <svg className="heroPresetCheck" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true"><path d="m3.5 8.5 3 3 6-7" strokeLinecap="round" strokeLinejoin="round" /></svg>
                )
              : null}
          </span>
          {preset.description !== undefined
            ? <span className="heroPresetItemDesc">{preset.description}</span>
            : null}
        </MenuItemButton>
      ))}
    </Menu>
  )
}

/** The hero chrome (dsh `HeroShell`): the centered fish + title + `Preview`
 * badge. The workspace row and the composer card are separate stack children
 * App composes below it (D35/D41: one 8px-rhythm stack, never anchored boxes). */
export function HeroShell(): JSX.Element {
  return (
    <div className="heroShellRoot" data-hero="">
      <div className="headline">
        <HeroMark />
        <span className="titleGroup">
          <span className="heroTitle">Into the Unknown</span>
          <span className="previewBadge">Preview</span>
        </span>
      </div>
    </div>
  )
}

/** The hero workspace seat (WEB-05/10; the dsh `WorkspaceChip` + pick menu):
 * always a menu button — the roster lists every workspace, the check marks
 * the pending/session's one, and a pick creates the session in that
 * workspace (the dsh `connectBlank` create arm) with the pending echo
 * reverting on a refusal. The label reads the real roster: a fresh baseline
 * per selected session, the cwd basename only bridging a still-loading
 * list. A refused roster leaves the chip on its placeholder (capability
 * honesty), never a fabricated roster. */
function WorkspaceChipSeat(props: {
  readonly sessionId: string | undefined
  readonly cwd: string | undefined
  readonly rpc: RpcCaller
  readonly pickerOpen: boolean
  readonly onPickerOpenChange: (open: boolean) => void
  readonly onPickWorkspace: (workspaceId: string) => Promise<void>
}): JSX.Element {
  const [baseline, setBaseline] = useState<WorkspaceBaseline | undefined>(undefined)
  const [rosterFailed, setRosterFailed] = useState(false)
  const [rosterRetry, setRosterRetry] = useState(0)
  const [pending, setPending] = useState<string | undefined>(undefined)
  useEffect(() => {
    let cancelled = false
    void workspaceBaseline(props.rpc).then(
      (value) => { if (!cancelled) { setBaseline(value); setRosterFailed(false) } },
      () => { if (!cancelled) { setBaseline(undefined); setRosterFailed(true) } },
    )
    return () => { cancelled = true }
  }, [props.rpc, props.sessionId, rosterRetry])

  const items = baseline?.items ?? []
  const sessionWorkspace = items.find((workspace) =>
    props.sessionId !== undefined && workspace.sessionIds.includes(props.sessionId))
  const pendingWorkspace = pending === undefined
    ? undefined
    : items.find((workspace) => workspace.workspaceId === pending)
  // Clear the pending pick once the session lands in it, or when the picked
  // workspace disappears from a loaded roster (the dsh settle effect).
  useEffect(() => {
    if (pending === undefined) return
    if (sessionWorkspace?.workspaceId === pending
      || (baseline !== undefined && pendingWorkspace === undefined)) {
      setPending(undefined)
    }
  }, [pending, sessionWorkspace?.workspaceId, baseline, pendingWorkspace])

  const pendingTitle = pendingWorkspace === undefined ? undefined : workspaceDisplayTitle(pendingWorkspace.title)
  const chipTitle = heroWorkspaceChipTitleOf({
    hasSession: props.sessionId !== undefined,
    pendingTitle,
    sessionWorkspaceTitle: sessionWorkspace === undefined ? undefined : workspaceDisplayTitle(sessionWorkspace.title),
    // A refused roster is not a loaded one: the cwd basename keeps bridging
    // (the dsh pending-roster arm) instead of the placeholder erasing a
    // bound session's workspace name.
    rosterReady: baseline !== undefined,
    cwd: props.cwd,
  })
  const selectedId = pending ?? sessionWorkspace?.workspaceId

  const pick = (workspaceId: string): void => {
    props.onPickerOpenChange(false)
    setPending(workspaceId)
    void props.onPickWorkspace(workspaceId).catch(() => {
      setPending((current) => current === workspaceId ? undefined : current)
    })
  }

  // A refused roster read recovers on the next anchor press: the retry
  // re-runs the read (the effect's tick), and the menu opens once the
  // roster carries rows.
  const togglePicker = (): void => {
    if (rosterFailed) setRosterRetry((tick) => tick + 1)
    props.onPickerOpenChange(!props.pickerOpen)
  }

  return (
    <Menu
      // An empty roster (a refused baseline or a genuinely empty one) must
      // not raise an empty popover claiming a choice that does not exist
      // (the dsh WorkspacePickFlow `menuIsEmpty` arm): the anchor gesture
      // shows nothing until the roster carries a row.
      open={props.pickerOpen && items.length > 0}
      autoFocus
      align="start"
      portal
      onClose={() => { props.onPickerOpenChange(false) }}
      selectedId={selectedId}
      items={items.map((workspace: WorkspaceView) => ({
        id: workspace.workspaceId,
        label: workspaceDisplayTitle(workspace.title),
        icon: (
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4.5A1.5 1.5 0 0 1 4 3h2.6l1.2 1.5H12A1.5 1.5 0 0 1 13.5 6v5A1.5 1.5 0 0 1 12 12.5H4A1.5 1.5 0 0 1 2.5 11v-6.5Z" strokeLinejoin="round" /></svg>
        ),
      }))}
      onSelect={pick}
      anchor={(
        <button
          type="button"
          className="heroOptionChip heroWorkspaceChip"
          data-hero-workspace={chipTitle ?? ''}
          aria-label="选择工作区"
          aria-haspopup="menu"
          aria-expanded={props.pickerOpen && items.length > 0}
          title="选择工作区"
          onClick={togglePicker}
        >
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4.5A1.5 1.5 0 0 1 4 3h2.6l1.2 1.5H12A1.5 1.5 0 0 1 13.5 6v5A1.5 1.5 0 0 1 12 12.5H4A1.5 1.5 0 0 1 2.5 11v-6.5Z" strokeLinejoin="round" /></svg>
          <span>{chipTitle ?? '选择工作区'}</span>
          <svg className="heroPresetChevron" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m3 4.5 3 3 3-3" strokeLinecap="round" strokeLinejoin="round" /></svg>
        </button>
      )}
    />
  )
}

/** The hero workspace row (dsh `heroWorkspaceRow`): the workspace chip and the
 * agent-preset seat sharing one row above the composer card. */
export function HeroWorkspaceRow(props: HeroShellProps): JSX.Element {
  const seat = props.presetOptions !== undefined && props.presetOptions.length > 0
    ? (
        <AgentPresetSeat
          options={props.presetOptions}
          staged={props.stagedPreset}
          modeLabel={props.modeLabel}
          onPick={props.onPickPreset}
        />
      )
    : (
        <span className="heroOptionChip" data-hero-mode="">
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M8 1.8 13 4.3v3.4c0 3-2.1 5.3-5 6.5-2.9-1.2-5-3.5-5-6.5V4.3L8 1.8Z" strokeLinejoin="round" /></svg>
          <span>{props.modeLabel}</span>
        </span>
      )
  return (
    <div className="heroWorkspaceRow" data-hero-workspace-row="">
      <WorkspaceChipSeat
        sessionId={props.sessionId}
        cwd={props.cwd}
        rpc={props.rpc}
        pickerOpen={props.pickerOpen}
        onPickerOpenChange={props.onPickerOpenChange}
        onPickWorkspace={props.onPickWorkspace}
      />
      {seat}
    </div>
  )
}
