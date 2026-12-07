/** The sidebar collapse-rail state (A10, the dsh `SidebarRoot` collapse).
 *
 * Owns the settled target width and the frame's discrete animation window: a
 * toggle eases the sidebar track 280px↔56px, and the frame marks itself
 * `data-animating` only across the toggle (steady-state tracks must move
 * instantly — an eased track chases the live window edge and rubber-bands). */

import { useCallback, useEffect, useRef, useState } from 'react'

/** The collapse-rail state the App frame and Sidebar share. */
export interface SidebarCollapse {
  /** Whether the sidebar is collapsed to the 56px rail. */
  readonly collapsed: boolean
  /** Whether the frame should ease its grid tracks right now. */
  readonly animating: boolean
  /** Toggle the rail. */
  readonly toggle: () => void
}

/** How long the frame eases its tracks after a collapse toggle (matches the
 * slow transition). */
const FRAME_ANIMATION_MS = 320

/** The sidebar collapse-rail state hook. */
export function useSidebarCollapse(): SidebarCollapse {
  const [collapsed, setCollapsed] = useState(false)
  const [animating, setAnimating] = useState(false)
  const timer = useRef<number | undefined>(undefined)
  const toggle = useCallback(() => {
    setCollapsed((value) => !value)
    setAnimating(true)
    window.clearTimeout(timer.current)
    timer.current = window.setTimeout(() => { setAnimating(false) }, FRAME_ANIMATION_MS)
  }, [])
  useEffect(() => () => { window.clearTimeout(timer.current) }, [])
  return { collapsed, animating, toggle }
}
