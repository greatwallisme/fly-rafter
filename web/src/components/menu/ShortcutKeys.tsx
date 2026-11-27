/** Shared shortcut keycaps; callers supply the effective platform
 * presentation (W6-c; transcribed from dsh
 * `ui-primitives/ShortcutKeys.tsx`).
 */

import type { JSX } from 'react'

/** The keycap presentation variant. */
export type ShortcutVariant = 'plain' | 'tooltip'

/**
 * Render one command's keycaps without owning binding defaults or localized
 * copy.
 * @param props.keys - effective key labels (`'+'` is a combination separator).
 * @param props.variant - `plain` keys or the compact tooltip keycaps.
 * @param props.className - extra class on the wrapper.
 * @returns unboxed keys by default, or tooltip keycaps with plus-separated
 * combinations grouped together.
 */
export function ShortcutKeys({
  keys, variant = 'plain', className,
}: {
  readonly keys: readonly string[]
  readonly variant?: ShortcutVariant
  readonly className?: string
}): JSX.Element {
  const wrapper = [
    'skKeys',
    variant === 'tooltip' ? 'skTooltip' : '',
    variant === 'tooltip' && keys.includes('+') ? 'skJoined' : '',
    className ?? '',
  ].filter((part) => part !== '').join(' ')
  return (
    <span className={wrapper}>
      {keys.map((key, index) => (
        <kbd key={index} className={key === '+' ? 'skSeparator' : 'skKey'}>{key}</kbd>
      ))}
    </span>
  )
}
