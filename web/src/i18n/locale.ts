/** The Web client's locale seat (the dsh `@deepseek-ai/dsh-client-locale`
 * registry subset): namespaces register per-locale dictionaries; one active
 * locale translates through the fallback chain active → English → Chinese →
 * the key. fr's Web UI opens in `zh` (the fixed-zh convention of its
 * components); a test or a future Host preference switches through
 * `setLocale`. */

import { useMemo, useSyncExternalStore } from 'react'

/** One locale identifier (a BCP 47-style tag). */
export type LocaleId = string

/** One flat key → template dictionary (`{name}` placeholders). */
export type LocaleDict = Readonly<Record<string, string>>

/** A namespace-bound translator. */
export type Translate = (key: string, params?: Readonly<Record<string, string | number>>) => string

/** The immutable locale state published on every change. */
export interface LocaleSnapshot {
  /** The active locale id. */
  readonly active: LocaleId
  /** Monotonic change counter (registry or active changes). */
  readonly revision: number
}

/** The locale the UI opens in (fr's fixed-zh convention). */
const DEFAULT_LOCALE: LocaleId = 'zh'
/** The first fallback consulted when the active locale misses a key. */
const FALLBACK_LOCALE: LocaleId = 'en'

const namespaces = new Map<string, Map<LocaleId, LocaleDict>>()
const listeners = new Set<() => void>()
let active: LocaleId = DEFAULT_LOCALE
let snapshot: LocaleSnapshot = Object.freeze({ active, revision: 0 })

/** Publishes a new snapshot and wakes every subscriber. */
function notify(): void {
  snapshot = Object.freeze({ active, revision: snapshot.revision + 1 })
  for (const listener of listeners) listener()
}

/**
 * Register one namespace's dictionaries in the seat.
 * @param namespace - the namespace key (for example `sessionAutoResume`).
 * @param dictionaries - locale id → dictionary.
 * @returns a disposer withdrawing the registration.
 */
export function registerLocaleNamespace(
  namespace: string,
  dictionaries: Readonly<Record<LocaleId, LocaleDict>>,
): () => void {
  const table = new Map<LocaleId, LocaleDict>(Object.entries(dictionaries))
  namespaces.set(namespace, table)
  notify()
  return () => {
    if (namespaces.get(namespace) !== table) return
    namespaces.delete(namespace)
    notify()
  }
}

/**
 * Switch the active locale (a no-op when already active).
 * @param locale - the locale id to activate.
 */
export function setLocale(locale: LocaleId): void {
  if (locale === active) return
  active = locale
  notify()
}

/** The active locale id. */
export function getLocale(): LocaleId {
  return active
}

/** The current locale snapshot (stable reference between changes). */
export function localeSnapshot(): LocaleSnapshot {
  return snapshot
}

/**
 * Subscribe to locale changes (registry or active locale).
 * @param listener - called after each change.
 * @returns an unsubscribe function.
 */
export function subscribeLocale(listener: () => void): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}

/** Substitutes `{name}` placeholders in one dictionary entry. */
function interpolate(text: string, params?: Readonly<Record<string, string | number>>): string {
  if (params === undefined) return text
  return text.replace(/\{(\w+)\}/gu, (whole, name: string) => {
    const value = params[name]
    return value === undefined ? whole : String(value)
  })
}

/**
 * Translate one key in one namespace under the active locale (active →
 * English → Chinese → the key).
 * @param namespace - the namespace key.
 * @param key - the dictionary key.
 * @param params - placeholder values.
 * @returns the translated string.
 */
export function translate(namespace: string, key: string, params?: Readonly<Record<string, string | number>>): string {
  const table = namespaces.get(namespace)
  const text = table?.get(active)?.[key]
    ?? table?.get(FALLBACK_LOCALE)?.[key]
    ?? table?.get(DEFAULT_LOCALE)?.[key]
    ?? key
  return interpolate(text, params)
}

/**
 * Bind a namespace's translator.
 * @param namespace - the namespace key.
 * @returns a translator reading the seat at call time.
 */
export function bindTranslate(namespace: string): Translate {
  return (key, params) => translate(namespace, key, params)
}

/** The current locale snapshot for React consumers. */
export function useLocaleSnapshot(): LocaleSnapshot {
  return useSyncExternalStore(subscribeLocale, localeSnapshot, localeSnapshot)
}

/** The active locale id for React consumers. */
export function useLocale(): LocaleId {
  return useLocaleSnapshot().active
}

/**
 * A namespace's translator that re-renders the component when the locale
 * changes.
 * @param namespace - the namespace key.
 * @returns the translator.
 */
export function useTranslate(namespace: string): Translate {
  const current = useLocaleSnapshot()
  return useMemo(() => bindTranslate(namespace), [namespace, current.revision])
}
