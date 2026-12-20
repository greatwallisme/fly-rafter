import { unavailableError } from '../../api/errors.ts'
import { useSyncExternalStore, type JSX } from 'react'
import { createShortcutsStore } from './store.ts'
import { ShortcutReference, ShortcutsRow } from './Reference.tsx'
import { ShortcutRegistry } from './registry.ts'
import { bindingIssue, normalizeBinding, overlappingBindings, presentBinding } from './protocol.ts'
import { detectEnvironment, installKeyboard } from './dom.ts'
import { fixedCommands } from './fixed.ts'
import { zh } from './locales.ts'
import { webShortcutStorage } from './storage.ts'
import type { ObservableSnapshot } from '../questions/store/index.ts'
import type { ShortcutCommand, Shortcuts } from './types.ts'

export const shortcutT = (key: string, variables?: Record<string, string | number>): string => {
  const template = (zh as Record<string, string>)[key] ?? key
  return template.replaceAll(/\{(\w+)\}/gu, (_match, name: string) => String(variables?.[name] ?? ''))
}

/** Web command service: same registry, persistence and local arbitration as dsh. */
export class WebShortcuts implements Shortcuts {
  readonly runtime = 'web' as const
  readonly stopSequenceMs = 500
  readonly platform
  readonly registry: ShortcutRegistry
  readonly catalog
  readonly config
  readonly fixedCatalog
  private readonly storage
  readonly store = createShortcutsStore()
  constructor() {
    this.platform = detectEnvironment(document, navigator).platform
    this.registry = new ShortcutRegistry('web', this.platform)
    this.catalog = this.registry.catalog
    this.config = this.registry.config
    this.fixedCatalog = this.registry.fixedCatalog
    this.storage = webShortcutStorage(window, this.platform, snapshot => this.registry.configure(snapshot))
    for (const command of fixedCommands(shortcutT)) this.registerFixed(command)
  }
  register(command: ShortcutCommand): () => void {
    const dispose = this.registry.register(command)
    void this.storage.get(this.registry.definitions()).then(snapshot => this.registry.configure(snapshot))
    return () => { dispose(); void this.storage.get(this.registry.definitions()).then(snapshot => this.registry.configure(snapshot)) }
  }
  registerFixed(command: Parameters<Shortcuts['registerFixed']>[0]): () => void { return this.registry.registerFixed(command) }
  observeFixedInput(): () => void { return () => {} }
  describeBinding(binding: Parameters<Shortcuts['describeBinding']>[0]): ReturnType<Shortcuts['describeBinding']> {
    const normalized = binding === null ? null : normalizeBinding(binding, this.platform)
    return { binding: normalized, keys: presentBinding(normalized, this.platform).keys,
      issue: normalized === null ? null : bindingIssue(normalized, this.runtime, this.platform),
      conflicts: normalized === null ? [] : [...this.catalog.getSnapshot().filter(row => row.binding !== null
        && overlappingBindings(row.binding, normalized)).map(row => row.id),
      ...this.fixedCatalog.getSnapshot().filter(row => row.bindings.some(binding => overlappingBindings(binding, normalized))).map(row => row.id)] }
  }
  async edit(...args: Parameters<Shortcuts['edit']>): ReturnType<Shortcuts['edit']> {
    const result = await this.storage.edit(...args)
    this.registry.configure(result.snapshot)
    return result
  }
  async recording(_active: boolean): Promise<void> {}
  async closeWindow(): Promise<void> { throw unavailableError('Desktop keyboard bridge unavailable') }
  install(): () => void { return installKeyboard(window, this.registry) }
  dispose(): void { this.storage.dispose() }
}

function useObservable<T>(store: ObservableSnapshot<T>): T {
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot)
}

/** Singleton shell portal and settings seat, fed by one effective catalog. */
export function ShortcutShell(props: { readonly service: WebShortcuts, readonly settings?: boolean }): JSX.Element {
  const handle = props.service.store
  const { open, query, focusRequest } = useSyncExternalStore(handle.subscribe, handle.getSnapshot, handle.getSnapshot)
  const injected = {
    platform: props.service.platform,
    runtime: props.service.runtime,
    edit: props.service.edit.bind(props.service),
    recording: props.service.recording.bind(props.service),
    describeBinding: props.service.describeBinding.bind(props.service),
  }
  const view = {
    ...injected,
    t: shortcutT,
    useStore: <T,>(selector: (state: ReturnType<typeof handle.getSnapshot>) => T): T =>
      selector({ open, query, focusRequest }),
    useCatalog: <T,>(selector: (rows: ReturnType<typeof props.service.catalog.getSnapshot>) => T): T =>
      selector(useObservable(props.service.catalog)),
    useConfig: <T,>(selector: (rows: ReturnType<typeof props.service.config.getSnapshot>) => T): T =>
      selector(useObservable(props.service.config)),
    useFixedCatalog: <T,>(selector: (rows: ReturnType<typeof props.service.fixedCatalog.getSnapshot>) => T): T =>
      selector(useObservable(props.service.fixedCatalog)),
    actions: handle.actions,
  }
  return props.settings === true ? <ShortcutsRow useCatalog={view.useCatalog} t={shortcutT} actions={handle.actions} /> : <ShortcutReference {...view} />
}
