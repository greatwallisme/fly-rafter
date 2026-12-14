/**
 * The e2e host fixture: boot one real `fr --profile web` process, wait for its
 * URL line, drive it, then stop it.
 *
 * Discipline (the W6-e finding): every host binds `--port 0` (OS-assigned), so
 * parallel or leftover processes never collide. A boot that never prints its
 * line fails with the child's stderr instead of hanging.
 */

import { type ChildProcessWithoutNullStreams, spawn } from 'node:child_process'
import { appendFileSync, closeSync, mkdirSync, mkdtempSync, openSync, readSync, readdirSync, readlinkSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { sealObservers } from './observers'

/** The repository root (this file sits at `web/tests/e2e/fixtures/`). */
export const REPO_ROOT = resolve(import.meta.dirname, '..', '..', '..', '..')

/** The built host binary (the four-gate runs `cargo build --workspace`). */
export const HOST_BINARY = join(REPO_ROOT, 'target', 'debug', 'fr')

/** The built frontend dist served through `FR_WEB_DIST`. */
export const WEB_DIST = join(REPO_ROOT, 'web', 'dist')

/**
 * Seeds one active schedule row into a fresh home's storage unit, so the
 * header clock trigger (which dsh hides while the catalog is empty) renders.
 * The row shape matches the durable form (`fr-schedule` `ScheduleTask::to_value`:
 * the table key equals the record id, the record carries the camelCase fields).
 *
 * @param home - the freshly-minted `FR_HOME` directory.
 */
export function seedOneSchedule(home: string): void {
  const storages = join(home, 'storages')
  mkdirSync(storages, { recursive: true })
  const unit = {
    unit: { name: 'schedule', version: 1 },
    global: null,
    tables: {
      tasks: {
        'schedule-seed-1': {
          sessionId: 'seed-session',
          record: {
            id: 'schedule-seed-1',
            kind: 'after',
            title: '每晚检查',
            prompt: '检查夜间构建',
            afterSeconds: 3600,
            scheduledAt: '2030-01-01T00:00:00.000Z',
          },
          status: 'active',
        },
      },
    },
  }
  writeFileSync(join(storages, 'schedule.json'), JSON.stringify(unit, null, 2))
}

/** One booted host: the child, its authenticated URL, and its stderr log. */
export interface WebHost {
  readonly child: ChildProcessWithoutNullStreams
  /** The `fr web: <authenticatedUrl>` line the host printed. */
  readonly authenticatedUrl: string
  /** The listener's own origin (independent of any advertised root). */
  readonly origin: string
  readonly token: string
  readonly home?: string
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
  retainHome?: boolean
  home?: string
  /**
   * Seeds the freshly-minted `FR_HOME` before the host starts (so a case can
   * pre-place durable state the host reads at boot — e.g. a schedule unit).
   */
  seedHome?: (home: string) => void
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
  const home = options.home ?? mkdtempSync(join(tmpdir(), 'fr-web-e2e-'))
  // Seed durable state before the host opens its domains (the storage unit
  // reader reads a missing file as empty and materializes on first write, so
  // a pre-placed `storages/<domain>.json` is honored).
  options.seedHome?.(home)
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
  // Diagnostic seam: a case post-mortem needs the host's OWN stderr (the
  // provider-lifecycle warnings never reach the browser). When
  // FR_E2E_STDERR_DIR is set, every host's full stderr lands in one file
  // named by its pid, so a full-suite run leaves the server-side cause on
  // disk instead of it being discarded with the temp home.
  const stderrDir = process.env.FR_E2E_STDERR_DIR
  if (stderrDir !== undefined) {
    mkdirSync(stderrDir, { recursive: true })
    const stderrPath = join(stderrDir, `host-${String(child.pid)}.stderr.log`)
    child.stderr.on('data', (chunk: string) => {
      appendFileSync(stderrPath, chunk)
    })
  }
  let line: string | undefined
  let pending = ''
  child.stdout.setEncoding('utf8')
  child.stdout.on('data', (chunk: string) => {
    pending += chunk
    const match = /^fr web: (http\S+)$/m.exec(pending)
    if (match !== null && line === undefined) line = match[1]
  })

  const stop = async (): Promise<void> => {
    // The intentional teardown begins here: seal the failure floor so the
    // client's reconnect ladder and any in-flight RPC racing this shutdown are
    // not charged to the product (observers.ts capture-time sealing).
    sealObservers()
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
    if (options.retainHome !== true) rmSync(home, { recursive: true, force: true })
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
      home: options.retainHome === true ? home : undefined,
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
