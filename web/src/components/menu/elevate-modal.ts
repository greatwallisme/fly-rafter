/** Body-portal visual elevation shared by the settings owner and Modal primitive. */
export function elevateModalRoot(element: HTMLDivElement | null, open: boolean): () => void {
  if (!open || element === null) return () => {}
  const roots = [...document.querySelectorAll<HTMLElement>('[data-fr-modal-root]')]
  const used = roots.map(root => Number(root.style.zIndex) || 1000)
  const level = Math.max(1000, ...used) + 1
  element.style.zIndex = String(level)
  return () => { element.style.zIndex = '' }
}
