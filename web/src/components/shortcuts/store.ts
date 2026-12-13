import { useSyncExternalStore } from 'react'

type State = { open: boolean; query: string; focusRequest: number }
type Actions = { open(): void; close(): void; search(query: string): void }

/** Reference state shared by settings and its bound global command. */
export function createShortcutsStore() {
  let state: State = { open: false, query: '', focusRequest: 0 }
  const listeners = new Set<() => void>()
  const update = (next: State): void => { state = next; for (const listener of listeners) listener() }
  const actions: Actions = {
    open: () => update({ ...state, open: true, focusRequest: state.focusRequest + 1 }),
    close: () => update({ ...state, open: false, query: '' }),
    search: query => update({ ...state, query }),
  }
  return {
    getSnapshot: () => state,
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener) } },
    actions,
    useStore<T>(selector: (current: State) => T): T {
      return useSyncExternalStore(this.subscribe, () => selector(state), () => selector(state))
    },
  }
}
