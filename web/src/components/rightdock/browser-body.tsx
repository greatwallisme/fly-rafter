/** The right dock's browser page (dsh `ui-sidebar-browser` IframeImpl arm). fr
 * is a plain browser deployment, so the only presentation is a sandboxed
 * iframe with an address bar: a fixed HTTP(S) allowlist, credentials refused,
 * the application's own origin blocked (it would let a page reach the host
 * document). Back/forward/reload drive the iframe's own history.
 */

import { useCallback, useRef, useState } from 'react'
import type { JSX } from 'react'
import {
  IconChevronLeftOutlineRegular,
  IconChevronRightOutlineRegular,
  IconRefreshOutlineRegular,
} from '../ui-primitives/icons/index.tsx'

/** Maximum accepted address length. */
const MAX_URL_LENGTH = 16 * 1024

/** The allowlist parse (the dsh `parseBrowserAddress` verbatim semantics). */
export type BrowserTarget =
  | { readonly ok: true, readonly url: string, readonly host: string }
  | { readonly ok: false, readonly reason: 'empty' | 'invalid' | 'protocol' | 'credentials' | 'application-origin' }

/** Parse one address-bar value into the fixed protocol allowlist. */
export function parseBrowserAddress(input: string, applicationOrigin?: string): BrowserTarget {
  const trimmed = input.trim()
  if (trimmed === '') return { ok: false, reason: 'empty' }
  if (trimmed.length > MAX_URL_LENGTH) return { ok: false, reason: 'invalid' }
  const explicitScheme = /^[A-Za-z][A-Za-z\d+.-]*:(?!\d+(?:[/?#]|$))/u.test(trimmed)
  const candidate = explicitScheme ? trimmed : `https://${trimmed}`
  let url: URL
  try { url = new URL(candidate) } catch { return { ok: false, reason: 'invalid' } }
  if (url.username !== '' || url.password !== '') return { ok: false, reason: 'credentials' }
  if (url.protocol === 'https:' || url.protocol === 'http:') {
    if (applicationOrigin !== undefined && applicationOrigin !== 'null') {
      try {
        if (url.origin === new URL(applicationOrigin).origin) return { ok: false, reason: 'application-origin' }
      } catch {
        // An unavailable application origin cannot grant access to a target.
      }
    }
    return { ok: true, url: url.href, host: url.hostname }
  }
  return { ok: false, reason: 'protocol' }
}

/** The refusal copy, in the product's language. */
const REFUSAL: Readonly<Record<Exclude<BrowserTarget, { ok: true }>['reason'], string>> = {
  empty: '请输入网址',
  invalid: '网址无效',
  protocol: '只支持 http 与 https',
  credentials: '网址不能包含账号或密码',
  'application-origin': '不能打开应用自身的地址',
}

/** The browser page body. */
export function BrowserBody({ applicationOrigin }: { readonly applicationOrigin?: string }): JSX.Element {
  const [address, setAddress] = useState('')
  const [src, setSrc] = useState<string | undefined>(undefined)
  const [error, setError] = useState<string | undefined>(undefined)
  // History the iframe accumulates; back/forward move this cursor.
  const history = useRef<string[]>([])
  const cursor = useRef(-1)
  // Nonce so a reload remounts the iframe against the same URL.
  const [nonce, setNonce] = useState(0)

  const navigate = useCallback((input: string): void => {
    const target = parseBrowserAddress(input, applicationOrigin)
    if (!target.ok) {
      setError(REFUSAL[target.reason])
      return
    }
    setError(undefined)
    setAddress(target.url)
    setSrc(target.url)
    history.current = [...history.current.slice(0, cursor.current + 1), target.url]
    cursor.current = history.current.length - 1
    setNonce((value) => value + 1)
  }, [applicationOrigin])

  const go = useCallback((delta: number): void => {
    const next = cursor.current + delta
    const url = history.current[next]
    if (url === undefined) return
    cursor.current = next
    setSrc(url)
    setAddress(url)
    setError(undefined)
    setNonce((value) => value + 1)
  }, [])

  return (
    <div className="rdBrowser" data-right-dock-browser>
      <form
        className="rdBrowserBar"
        onSubmit={(event) => { event.preventDefault(); navigate(address) }}
      >
        <button
          type="button"
          className="rdBrowserNav"
          aria-label="后退"
          disabled={cursor.current <= 0}
          onClick={() => { go(-1) }}
        >
          <IconChevronLeftOutlineRegular size={16} />
        </button>
        <button
          type="button"
          className="rdBrowserNav"
          aria-label="前进"
          disabled={cursor.current >= history.current.length - 1}
          onClick={() => { go(1) }}
        >
          <IconChevronRightOutlineRegular size={16} />
        </button>
        <button
          type="button"
          className="rdBrowserNav"
          aria-label="刷新"
          disabled={src === undefined}
          onClick={() => { setNonce((value) => value + 1) }}
        >
          <IconRefreshOutlineRegular size={16} />
        </button>
        <input
          className="rdBrowserAddress"
          type="text"
          inputMode="url"
          spellCheck={false}
          placeholder="输入网址"
          aria-label="网址"
          value={address}
          onChange={(event) => { setAddress(event.target.value) }}
        />
      </form>
      {error !== undefined ? <div className="rdBrowserError" role="alert">{error}</div> : null}
      {src === undefined
        ? <div className="rdBrowserEmpty">在上面输入网址开始浏览。</div>
        : (
            <iframe
              key={nonce}
              className="rdBrowserFrame"
              title="浏览器"
              src={src}
              sandbox="allow-scripts allow-same-origin allow-forms allow-popups allow-downloads"
              referrerPolicy="no-referrer"
            />
          )}
    </div>
  )
}
