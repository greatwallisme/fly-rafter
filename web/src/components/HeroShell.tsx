/** The conversation hero empty state (LEDGER D1/D2; the dsh `dom/08-
 * conversation-empty.html` hero: centered logo + title + `Preview` badge, a
 * `Choose workspace` / `Standard mode` row, and the dashed composer above).
 *
 * dsh shows this hero above the composer while a session has no turns. The
 * composer itself (with its base controls) sits inside the hero stack here; the
 * workspace chip is presentational (fr sessions bind their workspace at
 * creation, so the hero names the session's cwd) and the mode seat is the
 * agent-preset seat (D64: the dsh `conversation.hero.agentPreset` >
 * `ZfgWmq_seat` — one menu button on the hero row, never a permanent sidebar
 * list). Nothing here invents a turn or a task.
 */

import { useState, type JSX } from 'react'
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

/** Props for the hero. */
export interface HeroShellProps {
  /** The session's workspace cwd (the chip label); absent renders the
   * `Choose workspace` invitation dsh shows before a workspace is bound. */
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

/** The hero workspace row (dsh `heroWorkspaceRow`): the workspace chip and the
 * agent-preset seat sharing one row above the composer card. */
export function HeroWorkspaceRow(props: HeroShellProps): JSX.Element {
  const workspace = props.cwd === undefined || props.cwd === ''
    ? undefined
    : workspaceTitleOf(props.cwd)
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
      <span className="heroOptionChip" data-hero-workspace={workspace ?? ''}>
        <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4.5A1.5 1.5 0 0 1 4 3h2.6l1.2 1.5H12A1.5 1.5 0 0 1 13.5 6v5A1.5 1.5 0 0 1 12 12.5H4A1.5 1.5 0 0 1 2.5 11v-6.5Z" strokeLinejoin="round" /></svg>
        <span>{workspace ?? '选择工作区'}</span>
      </span>
      {seat}
    </div>
  )
}
