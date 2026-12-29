/** The slash surfaces' application wiring (W6-b, REQ-FR-WEB-W6B-10): one hook
 * that owns the trigger menu session, the `/model` directory, and the
 * popupSelect controller, and exposes the props the composer renders.
 *
 * Everything lives for one mounted tree (the disposer aborts in-flight
 * fetches and closes both surfaces). Every surface reads the selected session
 * through the store at call time — never a captured id — so a session switch
 * reaches the next fetch without rebuilding the hook.
 */

import { validationError } from '../../api/errors.ts'
import { useEffect, useRef, useState, type MutableRefObject, type RefObject } from 'react'
import { createWebConnectionRpc } from '../../api/index.ts'
import { appStore } from '../../state/app-store.ts'
import { CommandCatalogue } from '../../api/commands.ts'
import { createReferenceApi } from '../../api/references.ts'
import { ModelDirectory } from '../../api/model-directory.ts'
import { refreshSessionProjections } from '../../api/projection-refresh.ts'
import { PopupController, type PopupState } from './popup.ts'
import { MenuSession, type CandidateSource, type MenuSnapshot } from './session.ts'
import { acceptsAttachments, createCommandSource, createContributionList } from './wiring.ts'
import type { Contribution } from './catalogue.ts'
import { createReferenceSource } from '../reference/source.ts'

/** The `/model` popup's own search copy (dsh `model` namespace). */
const MODEL_SEARCH_LABELS = {
  placeholder: '搜索模型…',
  empty: '暂无可用模型',
  noResults: '没有匹配的模型。',
}

/** What the composer's menu/popup props need, plus the imperative faces the
 * App drives. */
export interface SlashSurfaces {
  readonly menuSnapshot: MenuSnapshot | undefined
  readonly popupState: PopupState | undefined
  readonly menuSession: MenuSession | undefined
  readonly popupController: PopupController | undefined
  /** Adopt one landed `modelSelection` projection value for one session (the
   * App forwards every frame for the selected session). The value is cached
   * per session so a directory created later (first popup open, or a session
   * switch) still parks on the host's real selection. */
  readonly applyProjection: (sessionId: string | undefined, value: unknown) => void
  /** Drop the warm command catalogue (a forwarded `commands/change` frame). */
  readonly invalidateCommands: (resetGeneration: boolean) => void
  /** The live draft-span replacer the composer registers (it owns `text`). */
  readonly replaceDraftSpanRef: MutableRefObject<
    ((span: { readonly start: number; readonly end: number }, value: string) => void) | undefined
  >
  /** The live file-picker the composer registers (the `/file` contribution's
   * action opens the composer's own file input). */
  readonly pickFilesRef: MutableRefObject<(() => void) | undefined>
}

/** The hook's inputs. */
export interface UseSlashSurfacesOptions {
  readonly created: boolean
  /** The composer input element (the popup returns focus here on close). */
  readonly inputRef: RefObject<HTMLDivElement | null>
  /** Whether the selected session is an addressed read-only child. */
  readonly readOnly: boolean
  /** Run one `commands/execute` line (the App owns its outcome surfacing). */
  readonly executeCommandLine: (line: string) => Promise<void>
  /** Fork one side conversation from the selected session (the `/side`
   * contribution's action; dsh `sidechat.fork`). */
  readonly forkSide?: () => Promise<void>
}

/**
 * Build the slash surfaces for one mounted tree.
 * @returns the render snapshots plus the draft-span seam.
 */
export function useSlashSurfaces(options: UseSlashSurfacesOptions): SlashSurfaces {
  const [menuSnapshot, setMenuSnapshot] = useState<MenuSnapshot | undefined>(undefined)
  const [popupState, setPopupState] = useState<PopupState | undefined>(undefined)
  const [menuSession, setMenuSession] = useState<MenuSession | undefined>(undefined)
  const [popupController, setPopupController] = useState<PopupController | undefined>(undefined)
  const directoryRef = useRef<ModelDirectory | undefined>(undefined)
  const replaceDraftSpanRef = useRef<
    ((span: { readonly start: number; readonly end: number }, value: string) => void) | undefined
  >(undefined)
  const pickFilesRef = useRef<(() => void) | undefined>(undefined)
  const catalogueRef = useRef<CommandCatalogue | undefined>(undefined)
  // The last landed `modelSelection` view, keyed by session: a directory the
  // popup creates later is seeded from it (see {@link directoryFor}).
  const projectionRef = useRef<{ readonly sessionId: string | undefined, readonly value: unknown }>({
    sessionId: undefined,
    value: undefined,
  })
  const executeRef = useRef(options.executeCommandLine)
  executeRef.current = options.executeCommandLine
  const forkSideRef = useRef(options.forkSide)
  forkSideRef.current = options.forkSide
  const readOnlyRef = useRef(options.readOnly)
  readOnlyRef.current = options.readOnly
  const inputRef = options.inputRef
  // Stable imperatives the App drives (their identity must not change per
  // render, or the journal/menu effects below re-subscribe every frame).
  const [applyProjection] = useState(() => (sessionId: string | undefined, value: unknown) => {
    projectionRef.current = { sessionId, value }
    const directory = directoryRef.current
    if (directory !== undefined && directory.sessionIdOf() === sessionId) {
      directory.applyProjection(value)
    }
  })
  const [invalidateCommands] = useState(() => (resetGeneration: boolean) => {
    catalogueRef.current?.invalidate(resetGeneration)
  })

  useEffect(() => {
    if (!options.created) return
    const rpc = createWebConnectionRpc()
    const catalogue = new CommandCatalogue(rpc)
    catalogueRef.current = catalogue
    const referenceApi = createReferenceApi(rpc, (report) => {
      appStore.toast(`引用候选（${report.arm}）: ${report.message}`)
    })
    const sessionIdOf = (): string | undefined => appStore.getSnapshot().sessions.selectedId
    const contributions = (): readonly Contribution[] => createContributionList(readOnlyRef.current)
    const readCatalogue = (signal: AbortSignal) => {
      const sessionId = sessionIdOf()
      return sessionId === undefined ? Promise.resolve([]) : catalogue.list(sessionId, signal)
    }
    const commandSource = createCommandSource({ catalog: readCatalogue, contributions })
    const referenceSource = createReferenceSource({
      api: referenceApi,
      sessionId: sessionIdOf,
      rows: () => appStore.getSnapshot().sessions.rows.map((row) => ({
        sessionId: row.sessionId,
        updatedAt: row.updatedAt,
        ...(row.origin === undefined ? {} : { origin: row.origin }),
        ...(row.parentSessionId === undefined ? {} : { parentSessionId: row.parentSessionId }),
      })),
      now: () => Date.now(),
      // The host's home path is not on this wire today: the `~` abbreviation
      // then never fires and a location renders its absolute path (never a
      // guessed home).
      home: () => undefined,
      cwd: () => {
        const state = appStore.getSnapshot().sessions
        return state.rows.find((row) => row.sessionId === state.selectedId)?.cwd
      },
    })

    // The `/model` directory is created lazily per selected session; the
    // popup reads it through the holder so a session switch rebinds it.
    const directoryHolder: { current: ModelDirectory | undefined } = { current: undefined }
    const directoryFor = (): ModelDirectory | undefined => {
      const sessionId = sessionIdOf()
      const existing = directoryHolder.current
      if (existing !== undefined && existing.sessionIdOf() === sessionId) return existing
      existing?.dispose()
      const created = sessionId === undefined
        ? undefined
        : new ModelDirectory(rpc, sessionId, () => {})
      directoryHolder.current = created
      directoryRef.current = created
      // Seed the new directory from the cached projection so the popup parks
      // on the host's real selection even on its first open / after a switch
      // (the App forwards the projection before the directory exists).
      if (created !== undefined && projectionRef.current.sessionId === sessionId) {
        created.applyProjection(projectionRef.current.value)
      }
      return created
    }

    const popup = new PopupController({
      options: async () => directoryFor()?.pickerOptions() ?? [],
      onSelect: async (option) => {
        const directory = directoryFor()
        if (directory === undefined) throw validationError('当前会话不可选择模型')
        const selection = directory.resolveRow(option.id)
        if (selection === undefined) throw validationError('该模型不在已加载的目录中')
        await directory.select(selection)
        // The composer chip reads the durable `modelSelection` projection;
        // the write's read-path checkpoint must run after the select lands.
        await refreshSessionProjections(rpc, directory.sessionIdOf(), undefined, true)
      },
      consume: () => {},
      focusComposer: () => { inputRef.current?.focus() },
      publish: (state) => { setPopupState(state) },
    })
    const openModelPopup = (): void => {
      const directory = directoryFor()
      if (directory === undefined) {
        appStore.toast('当前会话不可选择模型')
        return
      }
      popup.close()
      void directory.load().then(() => {
        popup.open('model', 'fuzzy-label', MODEL_SEARCH_LABELS)
      }, (error: unknown) => {
        appStore.toast(error instanceof Error ? error.message : String(error))
      })
    }

    const sources: readonly CandidateSource[] = [commandSource, referenceSource]
    const menu = new MenuSession(
      sources,
      contributions,
      readCatalogue,
      acceptsAttachments,
      {
        replaceSpan: (span, value) => { replaceDraftSpanRef.current?.(span, value) },
        execute: (line) => executeRef.current(line),
        openPopup: (name) => {
          menu.dismiss()
          if (name === 'model') openModelPopup()
          // `/file` runs its own action (dsh `ui-conversation`'s `file`
          // contribution opens the input's file picker); it opens no shell.
          else if (name === 'file') pickFilesRef.current?.()
          // `/side` forks a side conversation at the source's latest stored
          // event and opens the child (dsh `client-ui-sidechat`'s `/side`).
          else if (name === 'side') void forkSideRef.current?.()
        },
        notice: (message) => { appStore.toast(message) },
      },
      (snapshot) => { setMenuSnapshot(snapshot) },
    )
    setMenuSession(menu)
    setPopupController(popup)
    setMenuSnapshot(menu.snapshot())
    setPopupState(popup.snapshot())

    return () => {
      menu.dispose()
      popup.dispose()
      directoryHolder.current?.dispose()
      directoryHolder.current = undefined
      directoryRef.current = undefined
      setMenuSession(undefined)
      setPopupController(undefined)
      setMenuSnapshot(undefined)
      setPopupState(undefined)
    }
    // The mount gate is the only real input; every other value is read
    // through a ref or the store at call time.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [options.created])

  return {
    menuSnapshot,
    popupState,
    menuSession,
    popupController,
    replaceDraftSpanRef,
    pickFilesRef,
    applyProjection,
    invalidateCommands,
  }
}

