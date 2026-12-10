import { useEffect, useLayoutEffect } from 'react'

/** DOM synchronization happens before interaction; static server markup has no
 * effects and therefore stays free of React's useLayoutEffect SSR warning.
 */
export const useIsomorphicLayoutEffect = typeof window === 'undefined' ? useEffect : useLayoutEffect
