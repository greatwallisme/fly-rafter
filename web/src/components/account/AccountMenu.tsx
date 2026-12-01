/** The sidebar-foot `More` account menu (LEDGER A9; the dsh `settings.launcher`
 * → `H7 account trigger` in `dom/06-account-menu.body.html`).
 *
 * dsh opens a small dropdown from the foot `More` row with Settings / Feedback
 * / Sign in (the third is the hosted account surface, which fr does not have).
 * This module renders the two rows fr can honor (Settings, Feedback) and never
 * advertises a Sign in it cannot perform. The dropdown is the shared `Menu`
 * primitive, so keyboard walk, Escape dismissal and focus return are the same
 * as every other fr menu.
 */

import { useState, type JSX } from 'react'
import { Menu, type MenuItem } from '../menu/Menu.tsx'

/** The account menu's presentation inputs. */
export interface AccountMenuProps {
  /** Opens the settings overlay on the General section. */
  readonly onSettings: () => void
  /** Opens the feedback surface (the composer `/feedback` contribution). */
  readonly onFeedback: () => void
  /** The collapsed rail renders the trigger without its label. */
  readonly collapsed?: boolean
}

/** The gear glyph (the Settings row). */
function GearIcon(): JSX.Element {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true">
      <circle cx="8" cy="8" r="2.2" />
      <path d="M8 1.8v1.8M8 12.4v1.8M1.8 8h1.8M12.4 8h1.8M3.6 3.6l1.3 1.3M11.1 11.1l1.3 1.3M12.4 3.6l-1.3 1.3M4.9 11.1l-1.3 1.3" strokeLinecap="round" />
    </svg>
  )
}

/** The chat-bubble glyph (the Feedback row). */
function FeedbackIcon(): JSX.Element {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true">
      <path d="M13.5 8.2c0 2.7-2.46 4.8-5.5 4.8-.62 0-1.22-.09-1.78-.26L3 14l.62-2.1C2.6 11.05 2 9.7 2 8.2 2 5.5 4.46 3.4 7.5 3.4s6 2.1 6 4.8Z" strokeLinejoin="round" />
    </svg>
  )
}

/** The `More` account trigger and its dropdown. */
export function AccountMenu(props: AccountMenuProps): JSX.Element {
  const [open, setOpen] = useState(false)
  const items: readonly MenuItem[] = [
    { id: 'settings', label: '设置', icon: <GearIcon /> },
    { id: 'feedback', label: '反馈', icon: <FeedbackIcon /> },
  ]
  return (
    <Menu
      open={open}
      align="start"
      side="top"
      items={items}
      onClose={() => { setOpen(false) }}
      onSelect={(id) => {
        setOpen(false)
        if (id === 'settings') props.onSettings()
        else if (id === 'feedback') props.onFeedback()
      }}
      anchor={(
        <button
          type="button"
          className="accountTrigger"
          aria-label="更多"
          aria-haspopup="menu"
          aria-expanded={open}
          onClick={() => { setOpen((value) => !value) }}
        >
          <span className="accountDots" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
              <circle cx="3.2" cy="8" r="1.2" />
              <circle cx="8" cy="8" r="1.2" />
              <circle cx="12.8" cy="8" r="1.2" />
            </svg>
          </span>
          {props.collapsed === true ? null : <span className="accountLabel">更多</span>}
        </button>
      )}
    />
  )
}
