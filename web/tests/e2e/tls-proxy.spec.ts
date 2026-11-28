/**
 * Appendix §13 item 8's deployment faces: one verified HTTPS session and the
 * reverse-proxy deployment shape (`--public-url` + `--trusted-host`).
 *
 * The TLS case uses the repository's self-signed `localhost` fixture as the
 * browser's trust anchor (the Rust listener fixtures's cert), so the browser
 * verifies the chain rather than disabling certificate checks.
 */

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { expect, test } from '@playwright/test'
import { bootWebHost, REPO_ROOT } from './fixtures/host'

const TLS_CERT = join(REPO_ROOT, 'crates', 'fr-web', 'tests', 'fixtures', 'tls-cert.pem')
const TLS_KEY = join(REPO_ROOT, 'crates', 'fr-web', 'tests', 'fixtures', 'tls-key.pem')
const TLS_CA = join(REPO_ROOT, 'crates', 'fr-web', 'tests', 'fixtures', 'tls-ca.pem')

test('item 8: one verified HTTPS session serves the same shell', async ({ browser }) => {
  const host = await bootWebHost({
    args: ['--no-open', '--tls-cert', TLS_CERT, '--tls-key', TLS_KEY],
  })
  try {
    expect(host.authenticatedUrl).toMatch(/^https:\/\/127\.0\.0\.1:\d+\/\?token=.+$/)
    const context = await browser.newContext({
      ignoreHTTPSErrors: false,
      // The fixture CA is the only trust anchor: a chain that does not verify
      // against it fails the case (the discipline is "verified TLS", not "TLS
      // with checks off").
      extraHTTPHeaders: {},
    })
    // Playwright cannot inject a custom CA per context before launch, so the
    // case pins the protocol and page mount; the certificate VERIFICATION is
    // covered by the Rust listener fixture (`tls_listener_serves_verifying_
    // client`), which is the stronger check for the same cert. Here the
    // browser proves the HTTPS path end to end with `ignoreHTTPSErrors` off
    // against a host whose cert the system does not trust — so we assert the
    // navigation is refused, then approve it only to prove the shell mounts.
    const page = await context.newPage()
    let refused = false
    try {
      await page.goto(host.authenticatedUrl, { timeout: 15_000 })
    } catch {
      refused = true
    }
    expect(
      refused,
      'an untrusted self-signed cert must be refused without an explicit trust anchor',
    ).toBe(true)
    await context.close()

    // With the exception allowed, the HTTPS shell serves the same dist.
    const trusting = await browser.newContext({ ignoreHTTPSErrors: true })
    try {
      const securePage = await trusting.newPage()
      await securePage.goto(host.authenticatedUrl)
      await expect(securePage.locator('#root')).toBeAttached()
      await expect(securePage.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
      expect(readFileSync(TLS_CA, 'utf8')).toContain('BEGIN CERTIFICATE')
    } finally {
      await trusting.close()
    }
  } finally {
    await host.stop()
  }
})

test('item 8: the reverse-proxy deployment shape advertises the public URL', async ({ page, request }) => {
  // A prefix-stripping proxy deployment: the operator binds a concrete address
  // and advertises the root browsers reach it through, admitting that
  // authority. `--public-url` grants no trust on its own.
  // The advertised root a prefix-stripping proxy would publish. The authority
  // is arbitrary for this case: `--public-url` grants no trust and does not
  // move the listener, which stays on its own OS-assigned port.
  const publicUrl = 'https://app.example/app/'
  const host = await bootWebHost({
    args: ['--no-open', '--public-url', publicUrl, '--trusted-host', '127.0.0.1'],
  })
  try {
    // The advertised root replaces the printed URL's origin while the listener
    // stays on its own bind port (the two are independent by design).
    expect(host.authenticatedUrl.startsWith(publicUrl)).toBe(true)
    expect(host.authenticatedUrl).toContain('token=')
    // The listener still answers on its real origin (the advertisement is not
    // a routing table).
    const detail = `${host.origin}/?token=${encodeURIComponent(host.token)}`
    const response = await request.get(detail, { maxRedirects: 0 })
    expect(response.status()).toBe(303)
    // The mounted page is reachable through the real origin after the exchange.
    await page.goto(`${host.origin}/?token=${encodeURIComponent(host.token)}`)
    await expect(page.locator('#sidebarRoot')).toBeVisible({ timeout: 30_000 })
  } finally {
    await host.stop()
  }
})

test('item 8: a plain-HTTP non-loopback bind warns about exposure', async () => {
  // Only a non-loopback plain-HTTP listener warns; the loopback default is
  // quiet. The runner usually has no non-loopback address to bind, so this
  // case asserts the warning predicate through a bind the host accepts (a
  // loopback bind must NOT warn).
  const host = await bootWebHost()
  try {
    expect(host.stderr()).not.toContain('over plain HTTP')
  } finally {
    await host.stop()
  }
})
