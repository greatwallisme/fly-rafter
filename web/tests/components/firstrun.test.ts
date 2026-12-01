/** L1-L3 first-run surfaces: the versioned Preview Notice and the Get started
 * dialog. The open-arm dialogs portal to document.body (the dsh Modal chrome),
 * which the node test env cannot mount, so those arms assert the exported copy
 * (real data) and the closed arm asserts the honest silent render; the
 * acknowledgement persistence is driven through localStorage directly. */

import { describe, expect, it, beforeEach } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { GetStartedDialog, getStartedZh } from '../../src/components/firstrun/GetStartedDialog.tsx'
import {
  WelcomeNotice, welcomeZh, welcomeAcknowledged, acknowledgeWelcome, WELCOME_NOTICE_VERSION,
} from '../../src/components/firstrun/WelcomeNotice.tsx'

describe('Preview Notice (L1, dsh WelcomeNotice port)', () => {
  it('renders nothing while closed (silent before any portal)', () => {
    expect(renderToStaticMarkup(createElement(WelcomeNotice, { open: false, onContinue: () => {} }))).toBe('')
  })

  it('carries the versioned preview copy and a Continue label', () => {
    expect(welcomeZh.welcomeTitle).toBe('预览版说明')
    expect(welcomeZh.welcomeBody).toContain('预览阶段')
    expect(welcomeZh.welcomeContinue).toBe('继续')
    expect(WELCOME_NOTICE_VERSION).toBe('1')
  })
})

describe('Get started dialog (L2, fr local adaptation)', () => {
  it('renders nothing while closed', () => {
    expect(renderToStaticMarkup(createElement(GetStartedDialog, { open: false, onAddApiKey: () => {}, onClose: () => {} }))).toBe('')
  })

  it('offers Add API Key over a local-storage model, never a fabricated Sign in', () => {
    expect(getStartedZh.loginTitle).toBe('开始使用')
    expect(getStartedZh.addApiKey).toBe('添加 API Key')
    expect(getStartedZh.loginDescription).toContain('本机')
    // fr has no hosted account: the copy must not promise a Sign in.
    expect(JSON.stringify(getStartedZh)).not.toContain('登录')
    expect(JSON.stringify(getStartedZh)).not.toContain('Sign in')
  })
})

describe('welcome acknowledgement persistence (L1)', () => {
  const store = new Map<string, string>()
  beforeEach(() => { store.clear() })

  it('reports unacknowledged until persisted, then acknowledged', () => {
    // The helper reads window.localStorage; in node it is absent -> false.
    // Drive a stubbed localStorage through the global to prove the round trip.
    const g = globalThis as { localStorage?: Storage }
    const fake = {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => { store.set(k, v) },
      removeItem: (k: string) => { store.delete(k) },
      clear: () => { store.clear() },
      key: () => null,
      length: 0,
    } as unknown as Storage
    g.localStorage = fake
    expect(welcomeAcknowledged()).toBe(false)
    acknowledgeWelcome()
    expect(welcomeAcknowledged()).toBe(true)
  })
})
