/**
 * The in-app workspace-directory browser (the dsh
 * `ui-directory-picker-browse/src/client/DirectoryBrowser.tsx` port, figma
 * Harness 813-23126 family): a 680×500 dialog whose header carries the title,
 * the selection-path breadcrumb, and a click-to-edit path zone; below it a
 * Miller view — one full-width level until a row is selected, then two
 * columns splitting the row evenly around a hairline divider. Navigations land
 * selection-anchored and quiet: the previous view keeps rendering while a crumb
 * jump or a submitted path is scanned, then target and parent legs land as one
 * two-pane frame (a slow parent leg falls back to landing the target alone and
 * upgrading in place). Selecting in the right column shifts the view one level
 * deeper. "New folder" opens a nested create dialog targeting the selected
 * folder (or the level itself) and selects the created folder. Open adopts the
 * selected folder, falling back to the listed level. Pure consumer of the
 * injected browse calls — the owning flow decides what "Open" means.
 */

import { useCallback, useEffect, useRef, useState } from 'react'
import clsx from 'clsx'
import {
  Button, IconCheckOutlineRegular, IconChevronRightOutlineRegular, IconEditOutlineRegular,
  IconFolderCloseRegular, IconFolderOpenRegular, IconPlusOutlineRegular, Modal,
} from './ui-primitives/index.ts'
import type { DirectoryPickerEntry, DirectoryPickerListing } from '../api/directory-picker.ts'
import css from './DirectoryBrowser.module.css'

type DirectoryEntry = DirectoryPickerEntry
type DirectoryListing = DirectoryPickerListing

/** Localized copy the dialog renders (the dsh `directory-browser` namespace). */
export const browserZh = {
  title: '选择工作区目录',
  home: '主目录',
  newFolder: '新建文件夹',
  folderName: '文件夹名称',
  createIn: '在"{name}"中新建文件夹',
  untitledFolder: '未命名文件夹',
  create: '创建',
  cancel: '取消',
  open: '打开',
  editPath: '编辑路径',
  loading: '加载中…',
  truncated: '文件夹过多，仅显示开头部分。',
  showHidden: '显示隐藏文件',
} as const

/** Owner-supplied browser props: browse calls, pick semantics, and copy. */
export interface DirectoryBrowserProps {
  open: boolean
  listDirectory: (path?: string, signal?: AbortSignal) => Promise<DirectoryListing>
  createDirectory: (path: string, name: string) => Promise<string>
  onOpen: (path: string) => void
  onClose: () => void
  busy: boolean
}

/** Localized reasons for the directory picker's stable English refusals. */
const DIRECTORY_ERROR_REASONS: Readonly<Record<string, string>> = {
  FS_NOT_FOUND: '目录不存在',
  FS_PERMISSION_DENIED: '没有权限',
  FS_NOT_A_DIRECTORY: '不是目录',
  'not a fully qualified path': '不是绝对路径',
  'not found': '目录不存在',
  'permission denied': '没有权限',
  'not a directory': '不是目录',
}

/** Failure text from the injected directory operation. The picker's
 * `cannot list <path>: <reason>` refusals are localized; unknown messages
 * pass through verbatim. */
function failureText(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error)
  const prefix = 'cannot list '
  if (!message.startsWith(prefix)) return message
  const rest = message.slice(prefix.length)
  const separator = rest.lastIndexOf(': ')
  if (separator <= 0) return message
  const target = rest.slice(0, separator).replace(/^"|"$/gu, '')
  const reason = rest.slice(separator + 2)
  return `无法列出目录“${target}”：${DIRECTORY_ERROR_REASONS[reason] ?? reason}`
}

const SLOW_SCAN_DELAY_MS = 300
const PARENT_LEG_WAIT_MS = 200
const DRAFT_PREVIEW_DEBOUNCE_MS = 250

/** Breadcrumb rows for display: inside the home subtree the chain starts at a
 * localized Home crumb; outside it the full ancestry shows. */
function displayCrumbs(listing: DirectoryListing, homeLabel: string): DirectoryEntry[] {
  const homeIndex = listing.crumbs.findIndex((crumb) => crumb.path === listing.home)
  if (homeIndex === -1) return listing.crumbs.map((crumb) => ({ name: crumb.name, path: crumb.path, hidden: false }))
  const tail = listing.crumbs.slice(homeIndex + 1)
  return [{ name: homeLabel, path: listing.home, hidden: false }, ...tail.map((crumb) => ({ name: crumb.name, path: crumb.path, hidden: false }))]
}

/** The listing's platform separator, inferred from the home path. */
function separatorOf(listing: DirectoryListing): '\\' | '/' {
  return listing.home.includes('\\') ? '\\' : '/'
}

/** The listed level as a separator-terminated directory part. */
function levelDirectory(listing: DirectoryListing): string {
  const sep = separatorOf(listing)
  return listing.path.endsWith(sep) ? listing.path : `${listing.path}${sep}`
}

interface ScannedDirectory {
  readonly directory: string
  readonly landed: string
}

/** The draft's directory part — everything through its last separator. */
function draftDirectory(listing: DirectoryListing, draft: string): string | null {
  const cut = separatorOf(listing) === '\\'
    ? Math.max(draft.lastIndexOf('\\'), draft.lastIndexOf('/'))
    : draft.lastIndexOf('/')
  return cut === -1 ? null : draft.slice(0, cut + 1)
}

/** How the draft reads against one level: the directory part it names, and the
 * filtering tail when this level answers that directory. */
function readDraft(listing: DirectoryListing, draft: string, scanned: ScannedDirectory | null): { directory: string | null; tail: string | null } {
  const directory = draftDirectory(listing, draft)
  if (directory === null) return { directory: null, tail: null }
  const answers = directory === levelDirectory(listing)
    || (scanned !== null && scanned.directory === directory && scanned.landed === listing.path)
  return { directory, tail: answers ? draft.slice(directory.length) : null }
}

/** The rows one column renders (the selection is exempt from every filter). */
function visibleEntries(entries: readonly DirectoryEntry[], selectedPath: string | null, showHidden: boolean, filterPrefix: string | null): readonly DirectoryEntry[] {
  const needle = filterPrefix === null ? '' : filterPrefix.toLowerCase()
  const displayable = (entry: DirectoryEntry): boolean => showHidden || !entry.hidden || needle.startsWith('.')
  const matches = (entry: DirectoryEntry): boolean => displayable(entry) && entry.name.toLowerCase().startsWith(needle)
  const narrowing = needle !== '' && entries.some(matches)
  return entries.filter((entry) => {
    if (entry.path === selectedPath) return true
    if (narrowing) return matches(entry)
    return showHidden || !entry.hidden
  })
}

/** One column of folder rows (the Miller view renders one or two of these). */
function LevelColumn({ entries, selectedPath, busy, onPick, showHidden, filterPrefix, pathEditing }: {
  entries: readonly DirectoryEntry[]
  selectedPath: string | null
  busy: boolean
  onPick: (entry: DirectoryEntry) => void
  showHidden: boolean
  filterPrefix: string | null
  pathEditing: boolean
}): JSX.Element {
  const visible = visibleEntries(entries, selectedPath, showHidden, filterPrefix)
  return (
    <div className={css.column} role="list">
      {visible.map((entry) => {
        const selected = entry.path === selectedPath
        return (
          <span key={entry.path} role="listitem" className={css.rowSeat}>
            <button
              type="button"
              aria-current={selected || undefined}
              className={clsx(css.row, selected && css.rowSelected)}
              disabled={busy}
              onMouseDown={pathEditing ? (event) => { event.preventDefault() } : undefined}
              onClick={() => { onPick(entry) }}
            >
              {selected
                ? <IconFolderOpenRegular size={16} className={css.rowIconSelected} />
                : <IconFolderCloseRegular size={16} className={css.rowIcon} />}
              <span className={css.rowName}>{entry.name}</span>
              <IconChevronRightOutlineRegular size={12} className={css.rowChevron} />
            </button>
          </span>
        )
      })}
    </div>
  )
}

/** Render the directory-browser dialog. */
export function DirectoryBrowser({ open, listDirectory, createDirectory, onOpen, onClose, busy }: DirectoryBrowserProps): JSX.Element | null {
  const [parent, setParent] = useState<DirectoryListing | null>(null)
  const [selected, setSelected] = useState<DirectoryEntry | null>(null)
  const [child, setChild] = useState<DirectoryListing | null>(null)
  const [loading, setLoading] = useState(false)
  const [slowScan, setSlowScan] = useState(false)
  const [scanWindow, setScanWindow] = useState(0)
  const [error, setError] = useState<string | null>(null)
  const [pathDraft, setPathDraft] = useState<string | null>(null)
  const [showHidden, setShowHidden] = useState(false)
  const [folderDraft, setFolderDraft] = useState<string | null>(null)
  const [creatingFolder, setCreatingFolder] = useState(false)
  const [createError, setCreateError] = useState<string | null>(null)
  const requestSeq = useRef(0)
  const scanController = useRef<AbortController | null>(null)
  const openGeneration = useRef(0)
  const crumbTrailRef = useRef<HTMLSpanElement | null>(null)
  const composingRef = useRef(false)
  useEffect(() => () => {
    requestSeq.current += 1
    openGeneration.current += 1
    scanController.current?.abort()
  }, [])
  const compositionGuard = {
    onCompositionStart: () => { composingRef.current = true },
    onCompositionEnd: () => { composingRef.current = false },
  }

  const supersede = useCallback((): number => {
    scanController.current?.abort()
    scanController.current = null
    return ++requestSeq.current
  }, [])

  const restartSlowScanWindow = useCallback((): void => {
    setSlowScan(false)
    setScanWindow((value) => value + 1)
  }, [])

  const launchListing = useCallback((path: string | undefined): { seq: number, scan: Promise<DirectoryListing> } => {
    const seq = supersede()
    const controller = new AbortController()
    scanController.current = controller
    restartSlowScanWindow()
    return { seq, scan: listDirectory(path, controller.signal) }
  }, [supersede, restartSlowScanWindow, listDirectory])

  const continueScan = useCallback((path: string): Promise<DirectoryListing> => {
    const controller = new AbortController()
    scanController.current = controller
    restartSlowScanWindow()
    return listDirectory(path, controller.signal)
  }, [restartSlowScanWindow, listDirectory])

  const previewSuspended = useRef(false)
  const viewRef = useRef<{ parent: DirectoryListing | null, child: DirectoryListing | null }>({ parent: null, child: null })
  useEffect(() => { viewRef.current = { parent, child } }, [parent, child])
  const scanned = useRef<ScannedDirectory | null>(null)
  const refocusPathInput = useRef(false)

  const land = useCallback((path: string | undefined, options: { closeEditor: boolean, announce: boolean }) => {
    const { seq, scan } = launchListing(path)
    setLoading(true)
    if (options.announce) setError(null)
    const settle = (): void => {
      setLoading(false)
      if (options.closeEditor) {
        setPathDraft(null)
        return
      }
      setError(null)
      refocusPathInput.current = true
    }
    scan.then((target) => {
      if (seq !== requestSeq.current) return
      if (!options.closeEditor && path !== undefined) scanned.current = { directory: path, landed: target.path }
      let landed = false
      const landSingle = (): void => {
        if (landed || seq !== requestSeq.current) return
        landed = true
        setParent(target)
        setSelected(null)
        setChild(null)
        settle()
      }
      if (displayCrumbs(target, '').length < 2) { landSingle(); return }
      const parentCrumb = target.crumbs.at(-2)
      if (parentCrumb === undefined) { landSingle(); return }
      continueScan(parentCrumb.path).then((parentLevel) => {
        if (seq !== requestSeq.current) return
        const sep = separatorOf(parentLevel)
        const fold = (value: string): string => (sep === '\\' ? value.toLowerCase() : value)
        const match = parentLevel.entries.find((entry) => fold(entry.path) === fold(target.path))
        if (match === undefined) { landSingle(); return }
        landed = true
        setParent(parentLevel)
        setSelected(match)
        setChild(target)
        settle()
      }, () => {
        landSingle()
      })
      if (options.closeEditor) window.setTimeout(landSingle, PARENT_LEG_WAIT_MS)
    }, (reason: unknown) => {
      if (seq !== requestSeq.current) return
      setLoading(false)
      if (options.announce) setError(failureText(reason))
    })
  }, [launchListing, continueScan])

  const navigate = useCallback((path?: string) => {
    land(path, { closeEditor: true, announce: true })
  }, [land])

  const refocusPick = useRef(false)
  const refocusEditZone = useRef(false)
  const pathInputRef = useRef<HTMLInputElement | null>(null)
  const editZoneRef = useRef<HTMLButtonElement | null>(null)

  const select = useCallback((entry: DirectoryEntry) => {
    const { seq, scan } = launchListing(entry.path)
    if (pathDraft !== null) refocusPick.current = true
    setPathDraft(null)
    setSelected(entry)
    setChild(null)
    setLoading(true)
    setError(null)
    scan.then((next) => {
      if (seq !== requestSeq.current) return
      setChild(next)
      setLoading(false)
    }, (reason: unknown) => {
      if (seq !== requestSeq.current) return
      setLoading(false)
      setError(failureText(reason))
      setSelected(null)
      refocusEditZone.current = true
    })
  }, [launchListing, pathDraft])

  const previewDraftLevel = useCallback((directory: string) => {
    land(directory, { closeEditor: false, announce: false })
  }, [land])

  const cancelPathEdit = useCallback(() => {
    supersede()
    setLoading(false)
    setPathDraft(null)
    setError(null)
    if (child === null) setSelected(null)
    if (parent === null) navigate()
  }, [supersede, child, parent, navigate])

  const advance = useCallback((entry: DirectoryEntry) => {
    if (child === null) return
    setParent(child)
    select(entry)
  }, [child, select])

  useEffect(() => {
    openGeneration.current += 1
    if (open) {
      setParent(null)
      setSelected(null)
      setChild(null)
      setCreatingFolder(false)
      setShowHidden(false)
      navigate()
      return
    }
    supersede()
    setLoading(false)
    setError(null)
    setPathDraft(null)
    setFolderDraft(null)
    setCreateError(null)
    refocusPick.current = false
    refocusEditZone.current = false
  }, [open, navigate, supersede])

  const targetPath = selected?.path ?? parent?.path ?? null
  const targetName = selected?.name
    ?? (parent === null ? '' : (displayCrumbs(parent, browserZh.home).at(-1)?.name ?? parent.path))

  const confirmCreate = (): void => {
    if (targetPath === null || folderDraft === null || creatingFolder) return
    const name = folderDraft
    if (name.trim() === '') return
    setCreatingFolder(true)
    setCreateError(null)
    const generation = openGeneration.current
    createDirectory(targetPath, name).then((createdPath) => {
      if (generation !== openGeneration.current) return
      setCreatingFolder(false)
      setFolderDraft(null)
      const { seq, scan } = launchListing(targetPath)
      setLoading(true)
      setError(null)
      scan.then((level) => {
        if (seq !== requestSeq.current) return
        setParent(level)
        setLoading(false)
        select({ name, path: createdPath, hidden: false })
      }, (reason: unknown) => {
        if (seq !== requestSeq.current) return
        setLoading(false)
        setError(failureText(reason))
      })
    }, (reason: unknown) => {
      if (generation !== openGeneration.current) return
      setCreatingFolder(false)
      setCreateError(failureText(reason))
    })
  }

  useEffect(() => {
    if (!loading) {
      setSlowScan(false)
      return
    }
    const timer = window.setTimeout(() => { setSlowScan(true) }, SLOW_SCAN_DELAY_MS)
    return () => { window.clearTimeout(timer) }
  }, [loading, scanWindow])

  useEffect(() => {
    if (pathDraft === null) return
    const timer = window.setTimeout(() => {
      if (previewSuspended.current) return
      const current = viewRef.current.child ?? viewRef.current.parent
      if (current === null) return
      const { directory, tail } = readDraft(current, pathDraft, scanned.current)
      if (directory === null || tail !== null) return
      previewDraftLevel(directory)
    }, DRAFT_PREVIEW_DEBOUNCE_MS)
    return () => { window.clearTimeout(timer) }
  }, [pathDraft, previewDraftLevel])

  const crumbSource = child ?? parent
  const typedPrefix = crumbSource === null || pathDraft === null
    ? null
    : readDraft(crumbSource, pathDraft, scanned.current).tail
  const crumbs = crumbSource === null ? [] : displayCrumbs(crumbSource, browserZh.home)
  const crumbTail = crumbs.at(-1)?.path
  useEffect(() => {
    const trail = crumbTrailRef.current
    if (trail !== null) trail.scrollLeft = trail.scrollWidth
  }, [crumbTail])
  const millerRowRef = useRef<HTMLDivElement | null>(null)
  const childPath = child?.path
  useEffect(() => {
    const row = millerRowRef.current
    if (row !== null && childPath !== undefined) row.scrollLeft = row.scrollWidth
  }, [childPath])
  useEffect(() => {
    if (refocusPathInput.current) {
      refocusPathInput.current = false
      if (document.activeElement === document.body) pathInputRef.current?.focus()
    }
    if (pathDraft !== null) return
    if (refocusPick.current) {
      refocusPick.current = false
      refocusEditZone.current = false
      const rowHost = millerRowRef.current
      if (rowHost === null) return
      const row = rowHost.querySelector<HTMLButtonElement>('button[aria-current="true"]')
      if (row === null) return
      row.focus()
      return
    }
    if (refocusEditZone.current) {
      refocusEditZone.current = false
      if (document.activeElement !== document.body) return
      const zone = editZoneRef.current
      if (zone === null) return
      zone.focus()
    }
  })

  if (!open) return null
  const twoPane = selected !== null
  const parentInert = busy || folderDraft !== null
  const draftPending = pathDraft !== null

  return (
    <Modal
      open={open}
      onClose={() => { if (folderDraft === null && !busy) onClose() }}
      title={browserZh.title}
      className={css.dialog}
      headless
    >
      <div
        className={css.editorScope}
        onKeyDown={(event) => {
          if (event.key !== 'Escape' || pathDraft === null) return
          event.stopPropagation()
          refocusEditZone.current = document.activeElement === pathInputRef.current
          cancelPathEdit()
        }}
        onBlur={(event) => {
          if (pathDraft === null) return
          if (!document.hasFocus()) return
          const card = event.currentTarget.closest('[role="dialog"]')
          if (card === null) return
          if (event.relatedTarget instanceof Node && card.contains(event.relatedTarget)) return
          refocusEditZone.current = false
          cancelPathEdit()
        }}
      >
        <div className={css.header}>
          <h2 className={css.title}>{browserZh.title}</h2>
          <div className={css.crumbBar}>
            {pathDraft === null
              ? (
                <>
                  <span className={css.crumbTrail} role="navigation" ref={crumbTrailRef}>
                    {crumbs.map((crumb, index) => (
                      <span key={crumb.path} className={css.crumbSeat}>
                        {index > 0 && <IconChevronRightOutlineRegular size={12} className={css.crumbChevron} />}
                        <button type="button" className={css.crumb} disabled={parentInert} onClick={() => { navigate(crumb.path) }}>
                          {crumb.name}
                        </button>
                      </span>
                    ))}
                  </span>
                  <button
                    type="button"
                    className={css.crumbEditZone}
                    aria-label={browserZh.editPath}
                    title={browserZh.editPath}
                    disabled={parentInert}
                    ref={editZoneRef}
                    onClick={() => {
                      supersede()
                      setLoading(false)
                      previewSuspended.current = false
                      if (parent === null) {
                        setPathDraft('')
                        return
                      }
                      const base = selected?.path ?? parent.path
                      const sep = separatorOf(parent)
                      setPathDraft(base.endsWith(sep) ? base : `${base}${sep}`)
                    }}
                  >
                    <IconEditOutlineRegular size={14} className={css.crumbEditGlyph} />
                  </button>
                </>
              )
              : (
                <input
                  className={css.pathInput}
                  value={pathDraft}
                  aria-label={browserZh.editPath}
                  autoFocus
                  ref={pathInputRef}
                  disabled={parentInert}
                  onChange={(event) => {
                    supersede()
                    setLoading(false)
                    previewSuspended.current = false
                    setPathDraft(event.target.value)
                  }}
                  {...compositionGuard}
                  onKeyDown={(event) => {
                    if (event.key === 'Enter' && !composingRef.current) {
                      event.preventDefault()
                      if (pathDraft.trim() !== '') {
                        refocusEditZone.current = true
                        previewSuspended.current = true
                        navigate(pathDraft)
                      }
                    }
                  }}
                />
              )}
          </div>
        </div>
        <div className={css.content}>
          <div className={css.millerRow} ref={millerRowRef}>
            {parent !== null && (
              <LevelColumn
                entries={parent.entries}
                selectedPath={selected?.path ?? null}
                busy={parentInert}
                onPick={select}
                showHidden={showHidden}
                filterPrefix={child === null ? typedPrefix : null}
                pathEditing={draftPending}
              />
            )}
            {twoPane && <span className={css.divider} />}
            {twoPane && child !== null && (
              <LevelColumn
                entries={child.entries}
                selectedPath={null}
                busy={parentInert}
                onPick={advance}
                showHidden={showHidden}
                filterPrefix={typedPrefix}
                pathEditing={draftPending}
              />
            )}
          </div>
          {loading && slowScan && <div className={clsx(css.status, css.loadingFloat)} role="status">{browserZh.loading}</div>}
          {(parent?.truncated === true || child?.truncated === true) && <div className={css.status} role="status">{browserZh.truncated}</div>}
          {error !== null && <div className={css.error} role="alert">{error}</div>}
        </div>
        <div className={css.footerBar}>
          <Button
            variant="outline"
            icon={<IconPlusOutlineRegular size={14} />}
            disabled={parent === null || loading || parentInert || draftPending}
            onClick={() => {
              setFolderDraft('')
              setCreateError(null)
            }}
          >
            {browserZh.newFolder}
          </Button>
          <button
            type="button"
            className={clsx(css.showHiddenToggle, showHidden && css.showHiddenToggleActive)}
            aria-pressed={showHidden}
            disabled={parentInert}
            onMouseDown={draftPending ? (event) => { event.preventDefault() } : undefined}
            onClick={() => { setShowHidden((prev) => !prev) }}
          >
            {browserZh.showHidden}
            {showHidden && <IconCheckOutlineRegular size={14} />}
          </button>
          <span className={css.footerGap} />
          <Button variant="outline" className={css.footerAction} disabled={parentInert} onClick={onClose}>{browserZh.cancel}</Button>
          <Button
            variant="primary"
            className={css.footerAction}
            disabled={targetPath === null || loading || parentInert || draftPending}
            onClick={() => { if (targetPath !== null) onOpen(targetPath) }}
          >
            {browserZh.open}
          </Button>
        </div>
      </div>
      <Modal
        open={folderDraft !== null}
        onClose={() => { if (!creatingFolder) setFolderDraft(null) }}
        title={browserZh.newFolder}
        className={css.createDialog}
        headless
      >
        <div className={css.createBody}>
          <h3 className={css.createTitle}>{browserZh.newFolder}</h3>
          <p className={css.createIn}>{browserZh.createIn.replace('{name}', targetName)}</p>
          <input
            className={css.createInput}
            value={folderDraft ?? ''}
            aria-label={browserZh.folderName}
            placeholder={browserZh.untitledFolder}
            disabled={creatingFolder}
            onChange={(event) => { setFolderDraft(event.target.value) }}
            {...compositionGuard}
            onKeyDown={(event) => {
              if (event.key === 'Enter' && !composingRef.current) {
                event.preventDefault()
                confirmCreate()
              }
              if (event.key === 'Escape') {
                event.stopPropagation()
                if (!creatingFolder) setFolderDraft(null)
              }
            }}
          />
          {createError !== null && <div className={css.error} role="alert">{createError}</div>}
          <div className={css.createActions}>
            <Button variant="outline" disabled={creatingFolder} onClick={() => { setFolderDraft(null) }}>{browserZh.cancel}</Button>
            <Button variant="primary" disabled={creatingFolder || folderDraft === null || folderDraft.trim() === ''} onClick={confirmCreate}>
              {browserZh.create}
            </Button>
          </div>
        </div>
      </Modal>
    </Modal>
  )
}
