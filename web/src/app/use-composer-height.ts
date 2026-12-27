import { useEffect, type RefObject } from 'react'

/** Publish the live composer seat height and scrollport height as the CSS
 * variables the Trajectory ledger and the back-to-bottom control read (the
 * dsh `ConversationContent` ResizeObserver). Without this the consumers fall
 * back to a fixed 152px clearance and drift when the composer grows. */
export function useComposerHeight(
  scrollRef: RefObject<HTMLDivElement | null>,
  panel: string,
  selectedId: string | undefined,
): void {
  useEffect(() => {
    const scroller = scrollRef.current
    if (scroller === null) return
    const seat = scroller.querySelector<HTMLElement>('[data-composer-seat]')
    if (seat === null) return
    const publish = (): void => {
      scroller.style.setProperty('--dsh-composer-height', `${seat.offsetHeight}px`)
      scroller.style.setProperty('--dsh-conversation-viewport-height', `${scroller.clientHeight}px`)
    }
    publish()
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(publish)
    observer.observe(seat)
    observer.observe(scroller)
    return () => { observer.disconnect() }
  }, [scrollRef, panel, selectedId])
}
