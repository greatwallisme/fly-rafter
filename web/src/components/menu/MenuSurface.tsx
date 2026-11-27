/** Shared menu material: the translucent surface the dropdown card paints
 * (W6-c; transcribed from dsh `ui-primitives/MenuSurface.tsx`).
 *
 * The macOS opaque backing exists because Chromium needs opaque pixels behind
 * the page content to blur it over native vibrancy; the browser leaves the
 * backing `display: none` off macOS.
 */

import { useId, useLayoutEffect, useRef } from 'react'
import type { ComponentPropsWithoutRef, CSSProperties, JSX, Ref } from 'react'
import { createPortal } from 'react-dom'

/** Menu containers preserve native div props and refs. */
export interface MenuSurfaceProps extends ComponentPropsWithoutRef<'div'> {
  /** Match the shared compact menu's smaller outer radius. */
  readonly compact?: boolean
  /** The visible menu div (the backing portal is derived from it). */
  readonly surfaceRef?: Ref<HTMLDivElement>
}

/**
 * Paint a menu and, on macOS, an opaque backing behind the page content within
 * its bounds.
 * @param props - Div content and placement, and compact geometry.
 * @param props.surfaceRef - the visible menu div, excluding the non-interactive
 * backing.
 * @returns menu content plus a backing portal removed with the menu.
 */
export function MenuSurface({
  compact = false, className, style, children, surfaceRef, ...props
}: MenuSurfaceProps): JSX.Element {
  const id = useId()
  const backingRef = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    // Nested React portals can insert the backing before its anchor. CSS anchor
    // positioning requires the anchor to precede the positioned element.
    if (backingRef.current !== null) document.body.appendChild(backingRef.current)
  }, [])
  const anchorStyle = {
    '--dsh-menu-anchor': `--dsh-menu-${id.replaceAll(':', '')}`,
  } as CSSProperties
  const wrapper = ['msSurface', compact ? 'msCompact' : '', className ?? '']
    .filter((part) => part !== '').join(' ')
  const backing = ['msBacking', compact ? 'msCompact' : '']
    .filter((part) => part !== '').join(' ')
  return (
    <>
      <div
        {...props}
        ref={surfaceRef}
        data-menu-material="translucent"
        className={wrapper}
        style={{ ...style, ...anchorStyle }}
      >
        <div aria-hidden="true" className="msMaterial" />
        {children}
      </div>
      {createPortal(
        <div
          ref={backingRef}
          aria-hidden="true"
          data-menu-backing=""
          className={backing}
          style={{ ...anchorStyle, visibility: style?.visibility }}
        />,
        document.body,
      )}
    </>
  )
}
