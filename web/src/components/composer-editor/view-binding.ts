/** dsh DraftEditor's selection reveal and scrollport edge forwarding. */
import type { RefObject } from 'react'
import type { LexicalEditor } from 'lexical'

export function focusDraftEditor(editor: LexicalEditor, reveal: () => void): void {
  editor.getRootElement()?.focus({ preventScroll: true })
  editor.focus(reveal)
}

export function revealDraftSelection(scrollRef: RefObject<HTMLDivElement>): void {
  const scroll = scrollRef.current
  if (scroll === null || scroll.scrollHeight <= scroll.clientHeight) return
  const selection = window.getSelection()
  if (selection === null || selection.rangeCount === 0) return
  const range = selection.getRangeAt(0)
  let rect = range.getBoundingClientRect()
  if (rect.height === 0 && rect.width === 0) {
    const anchor = selection.anchorNode
    const element = anchor instanceof HTMLElement ? anchor : anchor?.parentElement
    if (element === null || element === undefined) return
    rect = element.getBoundingClientRect()
  }
  const box = scroll.getBoundingClientRect()
  if (rect.bottom > box.bottom) scroll.scrollTop += rect.bottom - box.bottom
  else if (rect.top < box.top) scroll.scrollTop -= box.top - rect.top
}

export function installDraftWheel(scrollRef: RefObject<HTMLDivElement>): (() => void) | undefined {
  const element = scrollRef.current
  if (element === null) return
  const wheel = (event: WheelEvent): void => {
    const host = element.closest('#convScroll')
    if (!(host instanceof HTMLElement) || event.deltaY === 0) return
    const atTop = element.scrollTop <= 0
    const atEnd = element.scrollTop + element.clientHeight >= element.scrollHeight - 1
    if ((event.deltaY < 0 && !atTop) || (event.deltaY > 0 && !atEnd)) return
    event.preventDefault()
    host.scrollTop += event.deltaY
  }
  element.addEventListener('wheel', wheel, { passive: false })
  return () => { element.removeEventListener('wheel', wheel) }
}
