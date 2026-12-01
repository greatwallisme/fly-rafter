/** The right dock's file tree (dsh `ui-sidebar-files`: the session's workspace
 * root listed one level at a time, directories first then by natural name
 * order). Every level keys by absolute path and asks the workspace-file face for
 * exactly that level; a file row asks the dock's owner to open it (a `file:`
 * document tab claims it). This is the listing face over fr's real
 * `workspaceFiles/list`; the root is the session's working directory.
 */

import { useCallback, useEffect, useRef, useState } from 'react'
import type { JSX, ReactNode } from 'react'
import {
  FileTypeIcon,
} from '../ui-primitives/FileTypeIcon.tsx'
import {
  IconFolderOpenRegular,
  IconFolderCloseRegular,
  IconRefreshOutlineRegular,
} from '../ui-primitives/icons/index.tsx'
import { workspaceFileList } from '../../api/workspace.ts'
import type { WorkspaceDirectoryEntry } from '../../api/workspace.ts'
import type { RpcCaller } from '../../transport/rpc.ts'
import { filesZh } from './dock-labels.ts'

/** Natural, case-insensitive name order so `file2` precedes `file10`. */
const byName = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' })

/** Directories first, then everything else, each group by name. */
export function orderEntries(entries: readonly WorkspaceDirectoryEntry[]): WorkspaceDirectoryEntry[] {
  return [...entries].sort((left, right) => {
    const group = Number(right.type === 'directory') - Number(left.type === 'directory')
    return group !== 0 ? group : byName.compare(left.name, right.name)
  })
}

/** Join a parent directory with one child name (never a doubled separator). */
export function childPath(parent: string, name: string): string {
  return parent.endsWith('/') ? `${parent}${name}` : `${parent}/${name}`
}

/** One directory level's read state. */
type LevelState =
  | { readonly kind: 'loading' }
  | { readonly kind: 'ready', readonly entries: readonly WorkspaceDirectoryEntry[], readonly truncated: boolean }
  | { readonly kind: 'failed', readonly message: string }

/** The files tab's props: the rpc face, the session whose workspace it shows,
 * and the open-a-file intent. */
export interface FilesBodyProps {
  readonly rpc: RpcCaller
  readonly sessionId: string
  /** Absolute root; the session's cwd. */
  readonly root: string
  readonly onOpen: (path: string) => void
}

/** The file tree body. */
export function FilesBody({ rpc, sessionId, root, onOpen }: FilesBodyProps): JSX.Element {
  const [levels, setLevels] = useState<Record<string, LevelState>>({})
  const [expanded, setExpanded] = useState<readonly string[]>([root])
  // One listing in force per level: asking again retires the in-flight read.
  const inFlight = useRef<Map<string, number>>(new Map())

  const load = useCallback((path: string): void => {
    const ticket = (inFlight.current.get(path) ?? 0) + 1
    inFlight.current.set(path, ticket)
    setLevels((current) => ({ ...current, [path]: { kind: 'loading' } }))
    void workspaceFileList(rpc, sessionId, path).then(
      (listing) => {
        if (inFlight.current.get(path) !== ticket) return
        setLevels((current) => ({
          ...current,
          [path]: { kind: 'ready', entries: orderEntries(listing.entries), truncated: listing.truncated },
        }))
      },
      (error: unknown) => {
        if (inFlight.current.get(path) !== ticket) return
        const message = error instanceof Error ? error.message : String(error)
        setLevels((current) => ({ ...current, [path]: { kind: 'failed', message } }))
      },
    )
  }, [rpc, sessionId])

  // Load the root once per (session, root) change.
  useEffect(() => {
    inFlight.current = new Map()
    setLevels({})
    setExpanded([root])
    load(root)
  }, [root, load])

  const toggle = useCallback((path: string): void => {
    // Collapse, or expand (loading the level once). The fetch stays outside the
    // state updater: calling it inside one runs it twice under StrictMode and
    // violates updater purity.
    if (expanded.includes(path)) {
      setExpanded(expanded.filter((value) => value !== path))
      return
    }
    const level = levels[path]
    if (level === undefined || level.kind !== 'ready') load(path)
    setExpanded([...expanded, path])
  }, [expanded, levels, load])

  /** Render one directory level's children, with nested expanded subtrees. */
  const renderLevel = (path: string, depth: number): ReactNode => {
    const level = levels[path]
    if (level === undefined || level.kind === 'loading') {
      return <li className="rdFilesStatus" data-files-status="loading" style={{ paddingLeft: 8 + depth * 14 }}>…</li>
    }
    if (level.kind === 'failed') {
      return <li className="rdFilesError" data-files-status="failed" style={{ paddingLeft: 8 + depth * 14 }}>{level.message}</li>
    }
    if (level.entries.length === 0) {
      return <li className="rdFilesEmpty" data-files-status="empty" style={{ paddingLeft: 8 + depth * 14 }}>{filesZh.empty}</li>
    }
    return (
      <>
        {level.entries.map((entry) => {
          const entryPath = childPath(path, entry.name)
          if (entry.type === 'directory') {
            const open = expanded.includes(entryPath)
            return (
              <li key={entryPath} className="rdFilesGroup" data-files-entry="directory" data-files-path={entryPath}>
                <button
                  type="button"
                  className="rdFilesRow"
                  aria-expanded={open}
                  style={{ paddingLeft: 8 + depth * 14 }}
                  onClick={() => { toggle(entryPath) }}
                >
                  {open
                    ? <IconFolderOpenRegular size={16} className="rdFilesIcon" />
                    : <IconFolderCloseRegular size={16} className="rdFilesIcon" />}
                  <span className="rdFilesName">{entry.name}</span>
                </button>
                {open ? <ul className="rdFilesList">{renderLevel(entryPath, depth + 1)}</ul> : null}
              </li>
            )
          }
          if (entry.type === 'file') {
            return (
              <li key={entryPath} className="rdFilesGroup" data-files-entry="file" data-files-path={entryPath}>
                <button
                  type="button"
                  className="rdFilesRow"
                  style={{ paddingLeft: 8 + depth * 14 }}
                  onClick={() => { onOpen(entryPath) }}
                >
                  <FileTypeIcon path={entry.name} size={16} className="rdFilesIcon" />
                  <span className="rdFilesName">{entry.name}</span>
                </button>
              </li>
            )
          }
          // `other` (a symlink, socket, device): shown, not openable.
          return (
            <li key={entryPath} className="rdFilesGroup" data-files-entry="other" data-files-path={entryPath}>
              <span className="rdFilesRow rdFilesName" style={{ paddingLeft: 8 + depth * 14 }}>{entry.name}</span>
            </li>
          )
        })}
        {level.truncated
          ? <li className="rdFilesTruncated" style={{ paddingLeft: 8 + depth * 14 }}>{filesZh.truncated}</li>
          : null}
      </>
    )
  }

  const rootLabel = root.split('/').filter((part) => part !== '').at(-1) ?? root

  return (
    <div className="rdFiles" data-right-dock-files>
      <div className="rdFilesHeader">
        <span className="rdFilesRoot" title={root}>{rootLabel}</span>
        <button
          type="button"
          className="rdFilesRefresh"
          aria-label={filesZh.reload}
          title={filesZh.reload}
          onClick={() => { load(root) }}
        >
          <IconRefreshOutlineRegular size={15} />
        </button>
      </div>
      <ul className="rdFilesList" role="tree" aria-label={filesZh.title}>
        {renderLevel(root, 0)}
      </ul>
    </div>
  )
}
