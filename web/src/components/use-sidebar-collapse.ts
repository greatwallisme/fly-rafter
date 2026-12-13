/** The sidebar collapse-rail state (A10, the dsh `SidebarRoot` collapse).
 *
 * Owns the settled target width and the frame's discrete animation window: a
 * toggle eases the sidebar track 280px↔56px, and the frame marks itself
 * `data-animating` only across the toggle (steady-state tracks must move
 * instantly — an eased track chases the live window edge and rubber-bands). */

import { useCallback, useEffect, useRef, useState, type RefObject } from 'react'

/** The collapse-rail state the App frame and Sidebar share. */
export interface SidebarCollapse {
  /** Whether the sidebar is collapsed to the 56px rail. */
  readonly collapsed: boolean
  /** Whether the frame should ease its grid tracks right now. */
  readonly animating: boolean
  /** Observe the actual frame's width, bind this ref to its root element. */
  readonly frameRef: RefObject<HTMLDivElement>
  /** Accommodation for a right dock opening (a narrow expanded rail yields). */
  readonly dockOpen: boolean
  /** Opens or closes the right dock, yielding a narrow expanded rail. */
  readonly setDockOpen: (open: boolean) => void
  /** Toggle the rail. */
  readonly toggle: () => void
}

/** How long the frame eases its tracks after a collapse toggle (matches the
 * slow transition). */
const FRAME_ANIMATION_MS = 320
const SIDEBAR_AUTO_COLLAPSE = 1024

/** The rail follows the frame breakpoint independently of the window size. */
export function useSidebarCollapse(): SidebarCollapse {
  const frameRef = useRef<HTMLDivElement | null>(null)
  const [wideCollapsed, setWideCollapsed] = useState(false)
  const [narrowExpanded, setNarrowExpanded] = useState(false)
  const [dockOpen, setDockOpen] = useState(false)
  const [viewport, setViewport] = useState(() => window.innerWidth)
  const previousNarrow = useRef(viewport < SIDEBAR_AUTO_COLLAPSE)
  const [animating, setAnimating] = useState(false)
  const timer = useRef<number | undefined>(undefined)
  const narrow = viewport < SIDEBAR_AUTO_COLLAPSE
  const collapsed = narrow ? !narrowExpanded : wideCollapsed
  useEffect(() => {
    const node = frameRef.current
    if (node === null) return
    const measure = (): void => {
      const width = node.getBoundingClientRect().width
      if (width === 0) return
      if (previousNarrow.current !== (width < SIDEBAR_AUTO_COLLAPSE)) {
        previousNarrow.current = width < SIDEBAR_AUTO_COLLAPSE
        setNarrowExpanded(false)
      }
      setViewport(width)
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(node)
    return () => { observer.disconnect() }
  }, [])
  const toggle = useCallback(() => {
    setNarrowExpanded(narrow && !collapsed)
    setWideCollapsed(!narrow && !collapsed)
    setAnimating(true)
    window.clearTimeout(timer.current)
    timer.current = window.setTimeout(() => { setAnimating(false) }, FRAME_ANIMATION_MS)
  }, [narrow, collapsed])
  useEffect(() => () => { window.clearTimeout(timer.current) }, [])
  const changeDock = useCallback((open: boolean) => {
    if (open && viewport < SIDEBAR_AUTO_COLLAPSE) setNarrowExpanded(false)
    setDockOpen(open)
  }, [viewport])
  return { collapsed, animating, toggle, frameRef, dockOpen, setDockOpen: changeDock }
}
