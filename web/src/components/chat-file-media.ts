/** Chat file media and mention vocabulary (the dsh `localPathMediaUrl` from
 * `ui-chat/src/client/chat/AssistantMarkdown.tsx` and `producedFileMentions`
 * from `ui-deliverables/src/client/turn-deliverables.ts`, ported 1:1).
 *
 * `localPathMediaUrl` rewrites an authored local image destination to the
 * served `/api/file` route so an assistant's local-path image renders instead
 * of staying inert alt text. `producedFileMentions` turns inline-code tokens
 * into openers for the files the closing turn produced, so a `src/main.rs`
 * mention in the answer is clickable.
 */

import type { MarkdownFileMentions, MarkdownPathImages } from './ui-primitives/markdown/render.tsx'

/** Whether one path is absolute (POSIX `/` or a Windows drive/UNC spelling). */
export function isAbsoluteWorkspacePath(path: string): boolean {
  return path.startsWith('/') || /^[A-Za-z]:[\\/]/u.test(path) || path.startsWith('\\\\')
}

const basename = (path: string): string => path.split(/[/\\]/u).at(-1) ?? path

/**
 * Resolve one authored absolute image path against the served file route (the
 * dsh `fileMediaUrl`): `base` must be a web URL (or the desktop app base), the
 * path must be absolute and free of a UNC prefix or control characters.
 * @param base - canonical `document.baseURI` at render time.
 * @param value - authored markdown destination; URL escapes decoded once.
 * @returns an absolute `/api/file` URL, or undefined for unsupported values.
 */
export function localPathMediaUrl(base: string, value: string): string | undefined {
  const web = /^https?:/u.test(base)
  if (!web) return undefined
  let path: string
  try {
    path = decodeURIComponent(value.split(/[?#]/u)[0] ?? '')
  } catch {
    return undefined
  }
  if (!isAbsoluteWorkspacePath(path) || /^[/\\]{2}/u.test(path) || /[\u0000-\u001f\u007f]/u.test(path)) {
    return undefined
  }
  return new URL(`api/file?path=${encodeURIComponent(path)}`, base).href
}

/** The path-image vocabulary one message body carries, pinned to the render
 * base once (MarkdownText memoizes its vocabulary, so the identity must be
 * stable across chunks). */
export function pathImagesFor(base: string): MarkdownPathImages {
  return { resolve: (value: string) => localPathMediaUrl(base, value) }
}

/**
 * Build the inline-code file-mention opener for one closing turn's produced
 * paths (the dsh `producedFileMentions`): a token matching exactly one known
 * path, by full path or by basename, opens it; an ambiguous or unknown token
 * stays inert code.
 * @param paths - the closing turn's produced/presented file paths.
 * @param openFile - opens one resolved path (the dock file tab).
 * @param label - the accessible label for one resolved path.
 * @returns the mention vocabulary.
 */
export function producedFileMentions(
  paths: readonly string[],
  openFile: (path: string) => void,
  label: (path: string) => string,
): MarkdownFileMentions {
  const unique = [...new Set(paths)]
  return {
    resolve(value: string) {
      const matches = new Set(unique.filter((path) => path === value || basename(path) === value))
      const path = matches.size === 1 ? matches.values().next().value : undefined
      if (path === undefined) return undefined
      return { open: () => { openFile(path) }, label: label(path), title: path }
    },
  }
}
