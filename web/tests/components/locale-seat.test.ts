/** The Web locale seat: namespace registration, active-locale switching,
 * the active → English → Chinese → key fallback chain, placeholder
 * substitution, and snapshot notifications (the dsh client-locale subset
 * fr's recovery card registers into). */

import { describe, expect, it } from 'vitest'
import {
  getLocale,
  localeSnapshot,
  registerLocaleNamespace,
  setLocale,
  subscribeLocale,
  translate,
} from '../../src/i18n/locale.ts'

describe('web locale seat', () => {
  it('starts in Chinese and falls back through English then Chinese then the key', () => {
    expect(getLocale()).toBe('zh')
    const dispose = registerLocaleNamespace('seatTest', {
      zh: { greeting: '你好', onlyZh: '只有中文' },
      en: { greeting: 'Hello', onlyEn: 'English only' },
    })
    try {
      expect(translate('seatTest', 'greeting')).toBe('你好')
      expect(translate('seatTest', 'onlyEn')).toBe('English only')
      expect(translate('seatTest', 'onlyZh')).toBe('只有中文')
      expect(translate('seatTest', 'missing.key')).toBe('missing.key')
      expect(translate('unregistered', 'any')).toBe('any')
    } finally {
      dispose()
    }
  })

  it('switches the active locale, substitutes placeholders, and notifies subscribers', () => {
    const dispose = registerLocaleNamespace('seatTest', {
      zh: { count: '共 {count} 项', raw: '原样 {unknown}' },
      en: { count: '{count} items' },
    })
    const before = localeSnapshot()
    let notified = 0
    const unsubscribe = subscribeLocale(() => { notified += 1 })
    try {
      setLocale('en')
      expect(getLocale()).toBe('en')
      expect(translate('seatTest', 'count', { count: 3 })).toBe('3 items')
      // A missing English key still falls back to Chinese? No: Chinese is the
      // last dictionary fallback, then the key itself.
      expect(translate('seatTest', 'raw', {})).toBe('原样 {unknown}')
      expect(localeSnapshot().revision).toBeGreaterThan(before.revision)
      expect(notified).toBeGreaterThan(0)
      // Switching to the same locale is a no-op.
      const revision = localeSnapshot().revision
      setLocale('en')
      expect(localeSnapshot().revision).toBe(revision)
    } finally {
      unsubscribe()
      setLocale('zh')
      dispose()
    }
  })

  it('withdraws a namespace registration on dispose', () => {
    const dispose = registerLocaleNamespace('seatDispose', { zh: { key: '值' } })
    expect(translate('seatDispose', 'key')).toBe('值')
    dispose()
    expect(translate('seatDispose', 'key')).toBe('key')
  })
})
