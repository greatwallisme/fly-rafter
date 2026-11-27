/** The anchored dropdown menu (W6-c; transcribed from dsh
 * `ui-primitives/Menu.tsx`).
 *
 * While the list is open its keys mirror the composer's: Tab settles the
 * focused row — from the trigger, Tab enters the list instead — and Escape or
 * Shift+Tab close it and return focus to the anchor's first button, and
 * selecting a row does the same (the rows unmount with the list). Only a
 * keyboard on the trigger or inside the list is intercepted; Tab presses
 * elsewhere on the page stay the browser's.
 *
 * The project has no CSS-module or `clsx` dependency: class names are composed
 * by hand and the styles live in `web/src/styles/menu.css`.
 */

import {
  useEffect, useLayoutEffect, useRef, useState,
} from 'react'
import type { CSSProperties, ReactNode, SyntheticEvent, JSX } from 'react'
import { createPortal } from 'react-dom'
import { focusWithoutRing } from './focus.ts'
import { overlayTopMargin } from './overlay-top-margin.ts'
import { usePointerGrace } from './pointer-grace.ts'
import { isBehindModal } from './useModalLayer.ts'
import { observeComposition } from './keyboard-composition.ts'
import { ShortcutKeys } from './ShortcutKeys.tsx'
import { MenuSurface } from './MenuSurface.tsx'
import { IconCheckOutlineRegular } from '../icons.tsx'

/** Selectable row (optionally with a nested submenu). */
export interface MenuItem {
  readonly id: string
  readonly label: ReactNode
  readonly disabled?: boolean
  /** Effective binding supplied by the command owner; omitted for unbound actions. */
  readonly shortcut?: { readonly keys: readonly string[], readonly aria?: string | undefined }
  /** Leading icon (figma .Menu_cell gap 8). */
  readonly icon?: ReactNode
  /** Destructive row: error-colored text/icon and danger hover fill. */
  readonly danger?: boolean
  /** Nested card opened to the right on hover/focus. */
  readonly submenu?: readonly MenuItem[]
}

/** Hairline between item groups (not selectable). */
export interface MenuSeparator {
  readonly type: 'separator'
  readonly id: string
}

/** Non-interactive heading row above a group of items. */
export interface MenuLabel {
  readonly type: 'label'
  readonly id: string
  readonly text: string
}

/** One primary-menu entry: a row, a separator, or a heading label. */
export type MenuEntry = MenuItem | MenuSeparator | MenuLabel

/** Props for one component-rendered menu row. */
export interface MenuItemButtonProps {
  /** Visible row label. */
  readonly children: ReactNode
  /** Effective binding supplied by the command owner; omitted for unbound actions. */
  readonly shortcut?: MenuItem['shortcut']
  /** Leading icon (figma .Menu_cell gap 8). */
  readonly icon?: ReactNode
  /** Whether the row cannot be activated. */
  readonly disabled?: boolean
  /** Destructive row: error-colored text/icon and danger hover fill. */
  readonly danger?: boolean
  /** Start a new group: a hairline above this row. */
  readonly separatorBefore?: boolean
  /** Row activation (click, Enter, or Tab on the focused row). */
  readonly onSelect: () => void
}

/**
 * Render one `role="menuitem"` row for a {@link Menu} whose rows are components
 * rather than `items` data: the same markup and styling as a data row, so it
 * joins the list's keyboard walk and post-selection focus return without any
 * shared state. Closing the menu stays the owner's decision, as it is for data
 * rows.
 * @param props - the row's presentation and activation callback.
 * @returns one menu-item row.
 */
export function MenuItemButton({
  children, shortcut, icon, disabled = false, danger = false, separatorBefore = false, onSelect,
}: MenuItemButtonProps): JSX.Element {
  const itemClass = ['menuItem', danger ? 'menuDanger' : ''].filter((p) => p !== '').join(' ')
  return (
    <div className="menuItemWrap">
      {separatorBefore ? <div className="menuSeparator" role="separator" /> : null}
      <button
        type="button"
        role="menuitem"
        className={itemClass}
        disabled={disabled}
        aria-keyshortcuts={shortcut?.aria}
        onClick={onSelect}
      >
        {icon !== undefined ? <span className="menuItemIcon">{icon}</span> : null}
        <span className="menuItemLabel">{children}</span>
        {shortcut !== undefined
          ? (
              <span aria-hidden="true" className="menuShortcut">
                <ShortcutKeys keys={shortcut.keys} className="menuShortcutKeys" />
              </span>
            )
          : null}
      </button>
    </div>
  )
}

function isSeparator(entry: MenuEntry): entry is MenuSeparator {
  return 'type' in entry && entry.type === 'separator'
}

function isLabel(entry: MenuEntry): entry is MenuLabel {
  return 'type' in entry && entry.type === 'label'
}

/** Unplaced portal list: hidden but laid out at a fixed origin so
 * offsetWidth/offsetHeight are real. */
const MEASURE_STYLE: CSSProperties = { visibility: 'hidden', left: 0, top: 0 }

/** One `Menu`'s props (documented on the component). */
export interface MenuProps {
  readonly open: boolean
  readonly autoFocus?: boolean
  readonly anchor: ReactNode
  readonly items?: readonly MenuEntry[]
  readonly children?: ReactNode
  readonly footer?: readonly MenuEntry[]
  readonly selectedId?: string | undefined
  readonly selectedIds?: readonly string[] | undefined
  readonly onSelect?: (id: string) => void
  readonly onClose: () => void
  readonly align?: 'start' | 'end'
  readonly side?: 'bottom' | 'top' | 'right'
  readonly portal?: boolean
  readonly closeOnPointerLeave?: boolean
  readonly dense?: boolean
  readonly compact?: boolean
  readonly selection?: 'check' | 'fill'
  readonly getAnchorRect?: () => DOMRect | null
  readonly className?: string | undefined
  readonly listClassName?: string | undefined
}

/**
 * Render an anchored dropdown menu.
 * @param props - open state, anchor, rows, selection/close callbacks, and
 * placement.
 * @returns anchor wrapper with the conditional list.
 */
export function Menu({
  open, autoFocus = false, anchor, items = [], children, footer, selectedId, selectedIds,
  onSelect, onClose, align = 'start', side = 'bottom', portal = false,
  closeOnPointerLeave = false, dense = false, compact = false, selection = 'check',
  getAnchorRect, className, listClassName,
}: MenuProps): JSX.Element {
  const rootRef = useRef<HTMLSpanElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  /** Index the arrow walk last focused, the resume point when focus left the rows. */
  const walkIndex = useRef<number | null>(null)
  /** The control that had the keyboard when this menu opened. */
  const triggerRef = useRef<HTMLElement | null>(null)
  const selectingWithTab = useRef(false)
  const openRef = useRef(open)
  openRef.current = open
  const [openSubmenuId, setOpenSubmenuId] = useState<string | null>(null)
  const [fixedPos, setFixedPos] = useState<CSSProperties | null>(null)
  const { arm: armClose, cancel: cancelClose } = usePointerGrace(onClose)

  /**
   * Hand the keyboard back to the trigger that opened the menu — or, when the
   * anchor never held it, to the anchor's first button.
   * @param navigation - whether explicit keyboard traversal should retain its
   * focus indicator.
   */
  const refocusAnchor = (navigation = false): void => {
    const trigger = triggerRef.current
    const target = trigger !== null && document.contains(trigger)
      && !(trigger as HTMLButtonElement).disabled
      ? trigger
      : rootRef.current?.querySelector<HTMLButtonElement>('button:not(:disabled)')
    if (target === null || target === undefined) return
    if (navigation) target.focus()
    else focusWithoutRing(target)
  }

  /**
   * Post-selection focus, for the paths where the rows unmount with the list.
   */
  const refocusAfterSelection = (): void => {
    const navigation = selectingWithTab.current
    queueMicrotask(() => {
      if (openRef.current) return
      const active = document.activeElement
      if (active === null || active === document.body
        || listRef.current?.contains(active) === true) refocusAnchor(navigation)
    })
  }

  // Portal mode: fixed-position the list from the anchor rect before paint;
  // track the anchor while open (capture-phase scroll catches nested panes).
  useLayoutEffect(() => {
    if (!open || !portal) {
      setFixedPos(null)
      return
    }
    const place = (): void => {
      let r: DOMRect | null
      if (getAnchorRect !== undefined) {
        r = getAnchorRect()
      } else {
        r = rootRef.current?.getBoundingClientRect() ?? null
      }
      if (r === null) return
      const MARGIN = 12
      const vw = window.innerWidth
      const vh = window.innerHeight
      const listEl = listRef.current
      const lw = listEl?.offsetWidth ?? 0
      const lh = listEl?.offsetHeight ?? 0

      let x: number
      let y: number
      if (side === 'right') {
        x = r.right + 4
        y = r.top
      } else if (align === 'start') {
        x = r.left
        y = side === 'bottom' ? r.bottom + 4 : r.top - lh - 4
      } else {
        x = r.right - lw
        y = side === 'bottom' ? r.bottom + 4 : r.top - lh - 4
      }

      if (lw > 0) x = Math.min(Math.max(x, MARGIN), vw - lw - MARGIN)
      if (lh > 0) y = Math.min(Math.max(y, overlayTopMargin(MARGIN)), vh - lh - MARGIN)

      setFixedPos((current) => (current?.left === x && current.top === y
        ? current
        : { left: x, top: y }))
    }
    // The first run measures the hidden pre-render (same commit as `open`), so
    // end/top alignment and clamping use real dimensions before anything paints.
    place()
    let frame = requestAnimationFrame(function track() {
      place()
      frame = requestAnimationFrame(track)
    })
    window.addEventListener('scroll', place, true)
    window.addEventListener('resize', place)
    return () => {
      cancelAnimationFrame(frame)
      window.removeEventListener('scroll', place, true)
      window.removeEventListener('resize', place)
    }
  }, [open, portal, align, side, getAnchorRect])

  // Opening remembers where the keyboard was, so closing can hand it back to
  // that control. Declared before the autoFocus effect so the capture sees the
  // trigger, not the row autoFocus is about to focus.
  useEffect(() => {
    if (!open) {
      triggerRef.current = null
      return
    }
    const active = document.activeElement
    triggerRef.current = active instanceof HTMLElement
      && rootRef.current?.contains(active) === true
      ? active
      : null
  }, [open])

  useEffect(() => {
    if (!open || !autoFocus) return
    const first = listRef.current?.querySelector<HTMLButtonElement>('button:not(:disabled)')
    walkIndex.current = first === undefined || first === null ? null : 0
    if (first !== null && first !== undefined) focusWithoutRing(first)
  }, [open, autoFocus])

  useEffect(() => {
    if (!open) {
      setOpenSubmenuId(null)
      walkIndex.current = null
      return
    }
    const composition = observeComposition(document)
    const onPointerDown = (e: PointerEvent): void => {
      if (!(e.target instanceof Node)) return
      // The portaled list is outside the anchor subtree; check both.
      if (rootRef.current?.contains(e.target) === true) return
      if (listRef.current?.contains(e.target) === true) return
      onClose()
    }
    const onKeyDown = (e: KeyboardEvent): void => {
      if (composition.guards(e) || isBehindModal(rootRef.current) || e.defaultPrevented
        || e.ctrlKey || e.altKey || e.metaKey) return
      // Where the keyboard is, computed once: the menu owns it when it holds a
      // row or sits on its anchor region.
      const focused = document.activeElement
      const insideList = listRef.current?.contains(focused) === true
      const anchored = rootRef.current?.contains(focused) === true || insideList
      if (e.key === 'Escape' && !e.shiftKey) {
        e.preventDefault()
        if (e.repeat) return
        onClose()
        if (anchored || autoFocus) refocusAnchor()
      }
      // Tab settles like Enter and Shift+Tab leaves like Escape. Only a
      // keyboard already on the trigger or inside the list is intercepted.
      if (e.key === 'Tab') {
        const list = listRef.current
        if (list === null || !anchored) return
        if (e.shiftKey) {
          e.preventDefault()
          onClose()
          refocusAnchor(true)
          return
        }
        // Tab settles the row it is on; from anywhere else in the menu region
        // it enters the list.
        if (insideList) {
          if (focused instanceof Element && focused.getAttribute('role') === 'menuitem') {
            e.preventDefault()
            selectingWithTab.current = true
            try {
              (focused as HTMLElement).click()
            } finally {
              selectingWithTab.current = false
            }
          }
          return
        }
        const row = list.querySelector<HTMLButtonElement>('button:not(:disabled)')
        if (row === null) return
        e.preventDefault()
        row.focus()
        walkIndex.current = 0
        return
      }
      // Arrows walk the list whether or not the menu focused its first item on
      // open. The walk resumes from where it last put focus, not from
      // `document.activeElement`.
      if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) return
      const list = listRef.current
      if (list === null || !anchored) return
      const buttons = Array.from(list.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'))
      if (buttons.length === 0) return
      const index = buttons.indexOf(focused as HTMLButtonElement)
      const from = index >= 0 ? index : walkIndex.current
      const next = e.key === 'Home'
        ? 0
        : e.key === 'End'
          ? buttons.length - 1
          : from === null
            ? (e.key === 'ArrowDown' ? 0 : buttons.length - 1)
            : (from + (e.key === 'ArrowDown' ? 1 : -1) + buttons.length) % buttons.length
      e.preventDefault()
      walkIndex.current = next
      buttons[next]?.focus()
    }
    // A pointerdown inside a cross-origin iframe never reaches this document;
    // the focus move it causes blurs the window instead. Only that case closes.
    const onWindowBlur = (): void => {
      if (document.activeElement instanceof HTMLIFrameElement) onClose()
    }
    document.addEventListener('pointerdown', onPointerDown)
    const onEscape = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') onKeyDown(event)
    }
    const onOtherKey = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape') onKeyDown(event)
    }
    document.addEventListener('keydown', onOtherKey)
    document.addEventListener('keydown', onEscape, true)
    window.addEventListener('blur', onWindowBlur)
    return () => {
      composition.dispose()
      document.removeEventListener('pointerdown', onPointerDown)
      document.removeEventListener('keydown', onOtherKey)
      document.removeEventListener('keydown', onEscape, true)
      window.removeEventListener('blur', onWindowBlur)
    }
  }, [open, onClose, autoFocus])

  // A close from selection/Escape/outside click outruns a pending grace close;
  // left armed it would shut a list reopened inside the grace window.
  useEffect(() => {
    if (!open) cancelClose()
  }, [open, cancelClose])

  // The submenu card is absolutely positioned outside the list box; the scroll
  // clip would crop it, so only submenu-free menus get the height cap.
  const scrollable = !items.some((entry) => !isSeparator(entry) && !isLabel(entry)
    && entry.submenu !== undefined && entry.submenu.length > 0)

  const renderEntry = (entry: MenuEntry): JSX.Element => {
    if (isSeparator(entry)) {
      return <div key={entry.id} className="menuSeparator" role="separator" />
    }
    if (isLabel(entry)) {
      return <div key={entry.id} className="menuHeading" role="presentation">{entry.text}</div>
    }
    const hasSub = entry.submenu !== undefined && entry.submenu.length > 0
    const subOpen = hasSub && openSubmenuId === entry.id
    const selected = entry.id === selectedId || selectedIds?.includes(entry.id) === true
    const itemClass = [
      'menuItem',
      selected && selection === 'fill' ? 'menuSelectedFill' : '',
      selected && selection === 'check' ? 'menuSelected' : '',
      entry.danger === true ? 'menuDanger' : '',
    ].filter((part) => part !== '').join(' ')
    return (
      <div
        key={entry.id}
        className="menuItemWrap"
        onMouseEnter={hasSub ? () => { setOpenSubmenuId(entry.id) } : undefined}
        onMouseLeave={() => { setOpenSubmenuId(null) }}
      >
        <button
          type="button"
          role="menuitem"
          className={itemClass}
          disabled={entry.disabled}
          aria-keyshortcuts={entry.shortcut?.aria}
          aria-haspopup={hasSub ? 'menu' : undefined}
          aria-expanded={hasSub ? subOpen : undefined}
          onFocus={hasSub ? () => { setOpenSubmenuId(entry.id) } : undefined}
          onClick={() => {
            if (hasSub) {
              setOpenSubmenuId(entry.id)
              return
            }
            onSelect?.(entry.id)
          }}
        >
          {entry.icon !== undefined ? <span className="menuItemIcon">{entry.icon}</span> : null}
          <span className="menuItemLabel">{entry.label}</span>
          {entry.shortcut !== undefined
            ? (
                <span aria-hidden="true" className="menuShortcut">
                  <ShortcutKeys keys={entry.shortcut.keys} className="menuShortcutKeys" />
                </span>
              )
            : null}
          {selected && selection === 'check'
            ? <IconCheckOutlineRegular className="menuCheck" />
            : null}
        </button>
        {subOpen && entry.submenu !== undefined
          ? (
              <MenuSurface
                compact={compact}
                className={compact ? 'menuSubmenu menuCompactList' : 'menuSubmenu'}
                role="menu"
              >
                {entry.submenu.map((sub) => (
                  <button
                    key={sub.id}
                    type="button"
                    role="menuitem"
                    className="menuItem"
                    disabled={sub.disabled}
                    aria-keyshortcuts={sub.shortcut?.aria}
                    onClick={() => {
                      onSelect?.(sub.id)
                      refocusAfterSelection()
                    }}
                  >
                    {sub.icon !== undefined ? <span className="menuItemIcon">{sub.icon}</span> : null}
                    <span className="menuItemLabel">{sub.label}</span>
                    {sub.shortcut !== undefined
                      ? (
                          <span aria-hidden="true" className="menuShortcut">
                            <ShortcutKeys keys={sub.shortcut.keys} className="menuShortcutKeys" />
                          </span>
                        )
                      : null}
                  </button>
                ))}
              </MenuSurface>
            )
          : null}
      </div>
    )
  }

  // Submenu exclusivity is decided from the list's own bubble, by DOM:
  // reaching a top-level row that is not a submenu parent closes the open card.
  const collapseSubmenuFrom = (e: SyntheticEvent<HTMLDivElement>): void => {
    const row = e.target instanceof Element
      ? e.target.closest('button[role="menuitem"]')
      : null
    if (row === null || row.getAttribute('aria-haspopup') === 'menu') return
    if (row.closest('[role="menu"]') !== e.currentTarget) return
    setOpenSubmenuId(null)
  }

  const listClass = [
    'menuList',
    listClassName ?? '',
    dense ? 'menuDenseList' : '',
    compact ? 'menuCompactList' : '',
    scrollable ? 'menuScrollable' : '',
    portal ? 'menuPortal' : '',
    side === 'top' && !portal ? 'menuSideTop' : '',
    align === 'end' && !portal ? 'menuAlignEnd' : '',
  ].filter((part) => part !== '').join(' ')

  // Portal lists render hidden until placed: the placement effect measures this
  // pre-render in the same commit, so the first painted frame is already at the
  // final position.
  const list = open
    ? (
        <MenuSurface
          compact={compact}
          surfaceRef={listRef}
          className={listClass}
          style={portal ? fixedPos ?? MEASURE_STYLE : undefined}
          role="menu"
          // React portals bubble synthetic events through the React tree:
          // without this stop, an item click would re-fire the anchor row's own
          // onClick after onSelect.
          onClick={(e) => {
            e.stopPropagation()
            const row = e.target instanceof Element
              ? e.target.closest('button[role="menuitem"]')
              : null
            if (row !== null && row.getAttribute('aria-haspopup') !== 'menu') {
              refocusAfterSelection()
            }
          }}
          onMouseOver={collapseSubmenuFrom}
          onFocus={collapseSubmenuFrom}
        >
          <div className="menuViewport" role="presentation">
            {items.map(renderEntry)}
            {children}
          </div>
          {footer !== undefined && footer.length > 0
            ? (
                <div className="menuFooter" role="presentation">
                  {footer.map(renderEntry)}
                </div>
              )
            : null}
        </MenuSurface>
      )
    : null

  // Pointer-leave dismissal watches the WRAPPER, not the list: React's
  // enter/leave traversal runs over the React tree, so trigger and portaled list
  // are one region here.
  const rootClass = ['menuRoot', className ?? ''].filter((part) => part !== '').join(' ')
  return (
    <span
      ref={rootRef}
      className={rootClass}
      onPointerEnter={closeOnPointerLeave ? cancelClose : undefined}
      onPointerLeave={closeOnPointerLeave ? () => { if (open) armClose() } : undefined}
    >
      {anchor}
      {portal ? (list !== null ? createPortal(list, document.body) : null) : list}
    </span>
  )
}
