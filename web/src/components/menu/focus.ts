/** Focus presentation for automatic entry and restoration (W6-c; transcribed
 * from dsh `ui-primitives/focus.ts`).
 *
 * The theme suppresses outlines while `data-dsh-automatic-focus` is present;
 * borders and shadows remain intact. Tab and directional navigation restore
 * normal focus styling.
 */

const releases = new WeakMap<HTMLElement, () => void>()
const navigationKeys = new Set([
  'Tab', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End',
])

/**
 * Focus an automatic destination without a focus outline until keyboard
 * navigation or blur.
 * @param element - control or container receiving automatic focus.
 * @param options - browser focus options, including scroll preservation.
 */
export function focusWithoutRing(element: HTMLElement, options?: FocusOptions): void {
  const release = (): void => {
    element.removeAttribute('data-dsh-automatic-focus')
    element.removeEventListener('blur', release)
    element.removeEventListener('keydown', navigate, true)
    releases.delete(element)
  }
  const navigate = (event: KeyboardEvent): void => {
    if (!event.isComposing && !event.ctrlKey && !event.altKey && !event.metaKey
      && navigationKeys.has(event.key)) release()
  }
  releases.get(element)?.()
  releases.set(element, release)
  element.setAttribute('data-dsh-automatic-focus', '')
  element.addEventListener('blur', release)
  element.addEventListener('keydown', navigate, true)
  element.focus(options)
  if (!element.matches(':focus')) release()
}
