/** L1-L3 first-run surfaces: the versioned Preview Notice and the Get started
 * dialog. The open-arm dialogs portal to document.body (the dsh Modal chrome),
 * which the node test env cannot mount, so those arms assert the exported copy
 * (real data) and the closed arm asserts the honest silent render; the
 * acknowledgement persistence is driven through localStorage directly. */

import { describe, expect, it, beforeEach } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { GetStartedDialog, getStartedZh } from '../../src/components/firstrun/GetStartedDialog.tsx'
import { onboardingReadiness, providerUsable, type OnboardingProviderRow } from '../../src/components/firstrun/models-onboarding.ts'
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
    expect(renderToStaticMarkup(createElement(GetStartedDialog, { open: false, rpc: undefined, onOpenSettings: () => {}, onClose: () => {} }))).toBe('')
  })

  it('offers an inline API-key editor over a local-storage model, never a fabricated Sign in', () => {
    expect(getStartedZh.loginTitle).toBe('开始使用')
    expect(getStartedZh.addApiKey).toBe('保存并继续')
    expect(getStartedZh.loginDescription).toContain('本机')
    // fr has no hosted account: the copy must not promise a Sign in.
    expect(JSON.stringify(getStartedZh)).not.toContain('登录')
    expect(JSON.stringify(getStartedZh)).not.toContain('Sign in')
  })
})

describe('Models onboarding readiness (C10, dsh onboardingReadiness)', () => {
  const row = (over: Partial<OnboardingProviderRow> & { provider?: string } = {}): OnboardingProviderRow => ({
    entry: {
      provider: over.provider ?? 'deepseek-official',
      displayName: 'DeepSeek',
      settingsNs: over.provider === 'other' ? '' : 'llm-deepseek',
      settingsPath: [],
      active: over.entry?.active ?? true,
    },
    apiKeyEnv: over.apiKeyEnv ?? 'DEEPSEEK_API_KEY',
    credential: over.credential,
  })

  it('marks a provider usable only when active and its credential is configured', () => {
    expect(providerUsable(row({ credential: { configured: true, writable: true } }))).toBe(true)
    expect(providerUsable(row({ credential: { configured: false, writable: true } }))).toBe(false)
    expect(providerUsable(row({ entry: { active: false } as never, credential: { configured: true, writable: true } }))).toBe(false)
  })

  it('reaches provider-ready once any provider is usable', () => {
    const rows = [row({ provider: 'other', credential: { configured: true, writable: true } }), row({ credential: { configured: false, writable: true } })]
    expect(onboardingReadiness(rows).kind).toBe('provider-ready')
  })

  it('asks for the key when only the official route is present and unconfigured', () => {
    const readiness = onboardingReadiness([row({ credential: { configured: false, writable: true } })])
    expect(readiness).toEqual({ kind: 'credential-missing', ref: 'DEEPSEEK_API_KEY', displayName: 'DeepSeek' })
  })

  it('does not block when there is no official route to offer', () => {
    const rows = [row({ provider: 'other', entry: { active: true } as never, credential: { configured: false, writable: true } })]
    expect(onboardingReadiness(rows).kind).toBe('provider-ready')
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
