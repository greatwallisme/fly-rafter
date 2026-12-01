/** K10 secret-mask: the dsh `ui-secret-mask` credential scanner + the user-text
 * renderer. Drives the real scanner over published credential formats (a
 * prefixed provider key, a private key block, an address password), then the
 * `UserText` renderer that masks those ranges and keeps plain prose intact. */

import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { scanUserText, UserText } from '../../src/components/secret/UserText.tsx'
import { createSecretRule } from '../../src/components/secret/secret-rule.ts'

const SK_KEY = 'sk-1234567890abcdef1234567890abcdef'

describe('secret scanner (dsh CredentialScanner port)', () => {
  it('recognizes a prefixed provider key and masks it', () => {
    const rule = createSecretRule()
    const node = rule.match(`here is my key ${SK_KEY} ok`, 0)
    expect(node?.id).toBe('secret')
    if (node?.id !== 'secret') return
    // The visible prefix (8 chars) stays readable; the rest is masked.
    expect(node.data.masked.startsWith('sk-12345')).toBe(true)
    expect(node.data.masked.endsWith('*')).toBe(true)
    expect(node.data.masked).not.toContain('67890abcdef')
  })

  it('recognizes a private key block and keeps its BEGIN/END lines', () => {
    const block = ['-----BEGIN RSA PRIVATE KEY-----', 'MIIEowIBAAKCAQEA', '-----END RSA PRIVATE KEY-----'].join('\n')
    const node = createSecretRule().match(block, 0)
    expect(node?.id).toBe('secret')
    if (node?.id !== 'secret') return
    expect(node.data.masked.startsWith('-----BEGIN RSA PRIVATE KEY-----')).toBe(true)
    expect(node.data.masked).not.toContain('MIIEowIBAAKCAQEA')
  })

  it('leaves plain prose untouched', () => {
    expect(createSecretRule().match('just a normal sentence with no key', 0)).toBeUndefined()
  })
})

describe('scanUserText', () => {
  it('splits text into plain and secret segments', () => {
    const segments = scanUserText(`token: ${SK_KEY} done`)
    expect(segments.map((s) => s.kind)).toEqual(['text', 'secret', 'text'])
  })

  it('returns a single plain segment when no credential is present', () => {
    const segments = scanUserText('hello there')
    expect(segments).toHaveLength(1)
    expect(segments[0]?.kind).toBe('text')
  })
})

describe('UserText renderer', () => {
  it('renders a masked secret with a reveal control in interactive mode', () => {
    const markup = renderToStaticMarkup(createElement(UserText, { text: `key=${SK_KEY}`, interactive: true }))
    expect(markup).toContain('data-secret')
    expect(markup).toContain('显示密钥')
    expect(markup).not.toContain('67890abcdef')
    expect(markup).toContain('key=')
  })

  it('renders plain text intact when nothing matches', () => {
    const markup = renderToStaticMarkup(createElement(UserText, { text: 'hello there' }))
    expect(markup).toContain('hello there')
    expect(markup).not.toContain('data-secret')
  })
})
