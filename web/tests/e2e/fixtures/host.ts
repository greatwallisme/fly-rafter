/**
 * The e2e host fixture: boot one real `fr --profile web` process, wait for its
 * URL line, drive it, then stop it.
 *
 * Discipline (the W6-e finding): every host binds `--port 0` (OS-assigned), so
 * parallel or leftover processes never collide. A boot that never prints its
 * line fails with the child's stderr instead of hanging.
 */

import { type ChildProcessWithoutNullStreams, spawn } from 'node:child_process'
import { closeSync, mkdtempSync, openSync, readSync, readdirSync, readlinkSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

/** The repository root (this file sits at `web/tests/e2e/fixtures/`). */
export const REPO_ROOT = resolve(import.meta.dirname, '..', '..', '..', '..')

/** The built host binary (the four-gate runs `cargo build --workspace`). */
export const HOST_BINARY = join(REPO_ROOT, 'target', 'debug', 'fr')

/** The built frontend dist served through `FR_WEB_DIST`. */
export const WEB_DIST = join(REPO_ROOT, 'web', 'dist')

/** One booted host: the child, its authenticated URL, and its stderr log. */
export interface WebHost {
  readonly child: ChildProcessWithoutNullStreams
  /** The `fr web: <authenticatedUrl>` line the host printed. */
  readonly authenticatedUrl: string
  /** The listener's own origin (independent of any advertised root). */
  readonly origin: string
  readonly token: string
  stderr(): string
  stop(): Promise<void>
}

/** One boot's options. */
export interface BootOptions {
  args?: readonly string[]
  env?: Record<string, string>
  budgetMs?: number
  /** The host process's working directory (a new session's default cwd). */
  cwd?: string
}

/** Runs `probe` until it answers or the budget runs out. */
async function waitFor<T>(probe: () => T | undefined, budgetMs: number, label: string): Promise<T> {
  const deadline = Date.now() + budgetMs
  for (;;) {
    const value = probe()
    if (value !== undefined) return value
    if (Date.now() >= deadline) throw new Error(`timed out waiting for ${label}`)
    await new Promise((done) => setTimeout(done, 50))
  }
}

/**
 * The first TCP port the child is listening on, read from `/proc`.
 *
 * `--public-url` replaces the printed URL's origin with the advertised proxy
 * authority, so the real bind port cannot be parsed from the URL line. The
 * lane keeps `--port 0` (an OS-assigned port never collides with a leftover
 * process), so the port is read from the child's own socket inodes. Linux
 * only (the lane's platform); a non-Linux runner fails the case loudly rather
 * than guessing a port.
 */
function listeningPortOf(pid: number): number | undefined {
  const socketInodes = new Set<string>()
  const fdDir = `/proc/${pid}/fd`
  let entries: string[]
  try {
    entries = readdirSync(fdDir)
  } catch {
    return undefined
  }
  for (const entry of entries) {
    try {
      const target = readlinkSync(`${fdDir}/${entry}`)
      const match = /^socket:\[(\d+)\]$/.exec(target)
      if (match !== null) socketInodes.add(match[1])
    } catch {
      // A descriptor closed mid-scan: skip it.
    }
  }
  if (socketInodes.size === 0) return undefined
  // `/proc/<pid>/net/tcp` is namespace-wide; match the child's inodes so a
  // sibling's listener never answers for this process. State 0A = LISTEN.
  for (const table of [`/proc/${pid}/net/tcp`, `/proc/${pid}/net/tcp6`]) {
    let text: string
    try {
      const fd = readSmallFile(table)
      text = fd
    } catch {
      continue
    }
    for (const row of text.split('\n').slice(1)) {
      const fields = row.trim().split(/\s+/)
      if (fields.length < 10) continue
      if (fields[3] !== '0A') continue
      if (!socketInodes.has(fields[9])) continue
      const [, hexPort] = fields[1].split(':')
      const port = Number.parseInt(hexPort, 16)
      if (Number.isInteger(port) && port > 0) return port
    }
  }
  return undefined
}

/**
 * Reads one procfs table fully. The TCP tables are namespace-wide (the whole
 * machine's connections on a busy runner), so they can exceed a single fixed
 * buffer; a one-shot read would truncate before the child's own LISTEN row and
 * the boot would time out with the socket plainly there.
 * @param path - the procfs table to read.
 * @returns the complete file text.
 */
function readSmallFile(path: string): string {
  const fd = openSync(path, 'r')
  try {
    const chunk = 1 << 18
    const parts: Buffer[] = []
    let offset = 0
    for (;;) {
      const buffer = Buffer.alloc(chunk)
      const count = readSync(fd, buffer, 0, chunk, offset)
      if (count === 0) break
      parts.push(buffer.subarray(0, count))
      offset += count
      if (count < chunk) break
    }
    return Buffer.concat(parts).toString('utf8')
  } finally {
    closeSync(fd)
  }
}

/**
 * Boots one host.
 *
 * @param options - argv, environment, and the URL-line budget.
 * @returns the live host handle.
 */
export async function bootWebHost(options: BootOptions = {}): Promise<WebHost> {
  const home = mkdtempSync(join(tmpdir(), 'fr-web-e2e-'))
  let stderrText = ''
  const env: NodeJS.ProcessEnv = {
    ...process.env,
    FR_HOME: home,
    FR_WEB_DIST: WEB_DIST,
    NO_COLOR: '1',
    ...options.env,
  }
  // Never inherit a display: the host must not try to open a real browser.
  delete env.DISPLAY
  delete env.WAYLAND_DISPLAY
  const args = ['--profile', 'web', '--port', '0', ...(options.args ?? ['--no-open'])]
  const child = spawn(HOST_BINARY, args, { env, cwd: options.cwd ?? REPO_ROOT }) as ChildProcessWithoutNullStreams
  child.stderr.setEncoding('utf8')
  child.stderr.on('data', (chunk: string) => {
    stderrText += chunk
  })
  let line: string | undefined
  let pending = ''
  child.stdout.setEncoding('utf8')
  child.stdout.on('data', (chunk: string) => {
    pending += chunk
    const match = /^fr web: (http\S+)$/m.exec(pending)
    if (match !== null && line === undefined) line = match[1]
  })

  const stop = async (): Promise<void> => {
    if (child.exitCode === null && !child.killed) {
      child.kill('SIGTERM')
      await new Promise<void>((done) => {
        const timer = setTimeout(() => {
          child.kill('SIGKILL')
          done()
        }, 10_000)
        child.once('exit', () => {
          clearTimeout(timer)
          done()
        })
      })
    }
    rmSync(home, { recursive: true, force: true })
  }

  try {
    const authenticatedUrl = await waitFor(() => line, options.budgetMs ?? 60_000, 'the URL line')
    const url = new URL(authenticatedUrl)
    // The URL line's origin is the listener's own UNLESS `--public-url`
    // replaced it with a proxy authority. `--host` is always `127.0.0.1` and
    // `--port 0` is always passed, so a port mismatch means an advertised
    // root; the real port then comes from the child's listening socket.
    const advertised = options.args?.some((arg) => arg === '--public-url') ?? false
    const tls = options.args?.some((arg) => arg === '--tls-cert') ?? false
    // The listener protocol follows the TLS flag, never the advertised root:
    // a proxy deployment advertises https while the listener may stay plain.
    const protocol = tls ? 'https:' : 'http:'
    const port = advertised
      ? await waitFor(
          () => listeningPortOf(child.pid ?? -1),
          options.budgetMs ?? 60_000,
          'the listening port',
        )
      : Number(url.port)
    return {
      child,
      authenticatedUrl,
      origin: `${protocol}//127.0.0.1:${port}`,
      token: url.searchParams.get('token') ?? '',
      stderr: () => stderrText,
      stop,
    }
  } catch (error) {
    child.kill('SIGKILL')
    rmSync(home, { recursive: true, force: true })
    throw new Error(`${String(error)}\nhost stderr:\n${stderrText || '<empty>'}`)
  }
}

/** Exchanges the launch token for the browser cookie the index gate needs. */
export async function exchangeToken(
  origin: string,
  token: string,
): Promise<{ cookie: string; status: number; location?: string }> {
  const response = await fetch(`${origin}/?token=${encodeURIComponent(token)}`, {
    redirect: 'manual',
  })
  const setCookie = response.headers.get('set-cookie')
  const cookie = setCookie === null ? '' : setCookie.split(';', 1)[0]
  return {
    cookie,
    status: response.status,
    location: response.headers.get('location') ?? undefined,
  }
}
