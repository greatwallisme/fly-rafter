/** The Plugins main panel (LEDGER B2 list + B3 drill-down).
 *
 * dsh opens Plugins as a center panel (`dom/03-plugins-list.html`): a
 * `Built-in plugin settings` list (Subagent / Web search / Agent loop / Shell),
 * each opening a config form with a `‹ Plugins` back link (`dom/04-*`). This
 * mirror lists the four built-in rows that map onto fr assembly namespaces and
 * drills into the real schema form (`SchemaCard` over the live
 * `settings.describe` mirror) — the same form the settings overlay edits, so a
 * save is the identical `settings.mutate` write. It never advertises an install
 * affordance (fr has no npm carrier, PRD 19.2).
 *
 * The experimental-plugin toggles dsh shows (Agent Teams / Voice / Auto Auth
 * Review / Dev Tools) have no fr backend and are excluded by PRD 19.1, so this
 * panel lists only the rows it can actually configure.
 */

import { useCallback, useEffect, useMemo, useState, useSyncExternalStore, type JSX } from 'react'
import { settingsDescribe } from '../../api/settings.ts'
import { pluginInventoryList, pluginManagerSetPluginEnabled } from '../../api/plugins.ts'
import { readModelCatalog, resolveLocalizedText } from '../../api/model-directory.ts'
import type { AuxiliarySlotDescriptor } from '../../api/model-directory.ts'
import { SettingsDescribeMirror } from '../../state/settings-mirror.ts'
import type { RpcCaller } from '../../transport/rpc.ts'
import { makeMutate, SchemaCard, useMirrorView } from '../settings/NamespaceFormCard.tsx'
import { AuxiliaryModels, auxiliaryActions } from '../settings/models/AuxiliaryModels.tsx'
import { ModelsSettingsStore } from '../settings/models/store.ts'
import type { AuxiliarySettings, ModelsSettingsState } from '../settings/models/store.ts'
import { createModelsOperations } from '../settings/models/operations.ts'
import { schemaOperations } from '../settings/schema-operations.ts'
import { zh as modelsZh, type ModelsKey } from '../settings/models/locales.ts'
import { PluginInventoryCard } from '../PluginInventoryCard.tsx'

/** One experimental bundle row the Plugins page can switch on live (the fr
 * counterpart of dsh's shipped optional bundles; session-auto-resume is the
 * one shipped experimental bundle in this build). */
interface ExperimentalBundle {
  readonly id: string
  readonly name: string
  readonly description: string
}

/** The shipped experimental bundles (fr's optional-bundle store). */
const EXPERIMENTAL_BUNDLES: readonly ExperimentalBundle[] = [
  {
    id: 'session-auto-resume',
    name: '会话自动恢复',
    description: '宿主重启后恢复被中断的会话，并在进程异常退出时询问。',
  },
]

/** One built-in plugin card: a fr assembly namespace plus its copy. */
interface BuiltInPlugin {
  readonly id: string
  readonly name: string
  readonly description: string
  readonly ns: string
}

/** The four built-in plugin rows (dsh B2 ↔ fr namespaces). */
const BUILT_IN: readonly BuiltInPlugin[] = [
  { id: 'subagent', name: '子代理', description: '设置子代理的递归深度、数量与模型。', ns: 'subagent' },
  { id: 'web-search', name: '内置工具', description: '配置文件、目标、任务、Web 与技能等内置工具。', ns: 'tools-builtin' },
  { id: 'agent-loop', name: 'Agent 循环', description: '控制 Agent 如何派发工具调用。', ns: 'agent-loop' },
  { id: 'shell', name: 'Shell', description: '限制单条命令的运行时长与输出量。', ns: 'shell' },
]

/** The live-invalidation subscription face (mirrors `SettingsInvalidations`). */
export interface PluginsInvalidations {
  subscribe(event: string, listener: () => void): () => void
}

/** Props for the plugins panel. */
export interface PluginsMainPanelProps {
  readonly rpc: RpcCaller | undefined
  readonly invalidations?: PluginsInvalidations
}

/** A small glyph per built-in row (the dsh plugin card icon family). */
function PluginGlyph(props: { readonly kind: string }): JSX.Element {
  const common = { width: 18, height: 18, viewBox: '0 0 16 16', fill: 'none', stroke: 'currentColor', strokeWidth: 1.3 } as const
  if (props.kind === 'web-search') {
    return (
      <svg {...common} aria-hidden="true"><circle cx="6.8" cy="6.8" r="3.9" /><path d="m9.9 9.9 3 3" strokeLinecap="round" /></svg>
    )
  }
  if (props.kind === 'shell') {
    return (
      <svg {...common} aria-hidden="true"><path d="m3 5 3 3-3 3M8 11.5h5" strokeLinecap="round" strokeLinejoin="round" /></svg>
    )
  }
  if (props.kind === 'agent-loop') {
    return (
      <svg {...common} aria-hidden="true"><path d="M12.5 8a4.5 4.5 0 1 1-1.5-3.35" strokeLinecap="round" /><path d="M12.5 2.6v2.8h-2.8" strokeLinecap="round" strokeLinejoin="round" /></svg>
    )
  }
  return (
    <svg {...common} aria-hidden="true"><path d="M8 2.2 3.3 4.9v6.2L8 13.8l4.7-2.7V4.9L8 2.2Z" strokeLinejoin="round" /><path d="M8 8.2v5.4M3.5 5l4.5 2.6L12.5 5" strokeLinejoin="round" /></svg>
  )
}

/** The Plugins center panel. */
export function PluginsMainPanel(props: PluginsMainPanelProps): JSX.Element {
  const rpc = props.rpc
  const [activeId, setActiveId] = useState<string | undefined>(undefined)
  const mirror = useMemo<SettingsDescribeMirror | undefined>(
    () => (rpc === undefined ? undefined : new SettingsDescribeMirror(() => settingsDescribe(rpc))),
    [rpc],
  )
  useEffect(() => {
    if (mirror === undefined) return
    void mirror.ensure()
  }, [mirror])
  useEffect(() => {
    if (mirror === undefined || props.invalidations === undefined) return
    const disposers = SETTINGS_REFRESH.map(event => props.invalidations?.subscribe(event, () => {
      void mirror.load()
    }))
    return () => {
      for (const dispose of disposers) if (dispose !== undefined) dispose()
    }
  }, [mirror, props.invalidations])
  const describeView = useMirrorView(mirror)
  const mutate = useMemo(() => makeMutate(rpc), [rpc])

  const [experimentalEnabled, setExperimentalEnabled] = useState<Readonly<Record<string, boolean>>>({})
  const [experimentalNotice, setExperimentalNotice] = useState<string | undefined>(undefined)
  const refreshExperimental = useCallback(async () => {
    if (rpc === undefined) return
    try {
      const snapshot = await pluginInventoryList(rpc)
      setExperimentalEnabled(() => {
        const next: Record<string, boolean> = {}
        for (const bundle of EXPERIMENTAL_BUNDLES) {
          next[bundle.id] = snapshot.entries.find(entry => entry.entryId === bundle.id)?.enabled ?? false
        }
        return next
      })
    } catch {
      /* the last confirmed switch state stays when the inventory read fails */
    }
  }, [rpc])
  useEffect(() => {
    void refreshExperimental()
  }, [refreshExperimental])
  const toggleExperimental = useCallback(async (id: string) => {
    if (rpc === undefined) return
    const enabled = !(experimentalEnabled[id] ?? false)
    try {
      const result = await pluginManagerSetPluginEnabled(rpc, id, enabled)
      setExperimentalNotice(
        result.application === 'applied'
          ? (enabled ? '已启用，立即生效。' : '已停用，立即生效。')
          : (result.nextStep ?? result.application),
      )
      await refreshExperimental()
    } catch (error) {
      setExperimentalNotice(error instanceof Error ? error.message : String(error))
    }
  }, [rpc, experimentalEnabled, refreshExperimental])
  const [taskSlots, setTaskSlots] = useState<readonly AuxiliarySlotDescriptor[]>([])
  const [taskId, setTaskId] = useState<string | undefined>(undefined)
  useEffect(() => {
    if (rpc === undefined) return
    let cancelled = false
    void readModelCatalog(rpc).then(
      (catalog) => {
        if (cancelled) return
        setTaskSlots((catalog.auxiliarySlots ?? []).filter(task => task.rowId === undefined))
      },
      () => { /* the task pages stay hidden when the catalog is unavailable */ },
    )
    return () => { cancelled = true }
  }, [rpc])
  useEffect(() => {
    if (rpc === undefined || props.invalidations === undefined) return
    return props.invalidations.subscribe('auxiliary-model/changed', () => {
      void readModelCatalog(rpc).then(
        (catalog) => { setTaskSlots((catalog.auxiliarySlots ?? []).filter(slot => slot.rowId === undefined)) },
        () => { /* a failed catalog refresh keeps the last task cards */ },
      )
    })
  }, [rpc, props.invalidations])

  const task = taskId === undefined ? undefined : taskSlots.find(slot => slot.id === taskId)
  if (task !== undefined && mirror !== undefined && rpc !== undefined) {
    return (
      <div className="pluginsPage" data-testid="plugins-drilldown">
        <button type="button" className="pluginsBack" onClick={() => { setTaskId(undefined) }}>
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true"><path d="m10 4-4 4 4 4" strokeLinecap="round" strokeLinejoin="round" /></svg>
          插件
        </button>
        <div className="pluginsCardHead">
          <span className="pluginsGlyphBadge" aria-hidden="true"><PluginGlyph kind={task.id} /></span>
          <div>
            <h2 className="pluginsTitle">{resolveLocalizedText(task.label)}</h2>
          </div>
        </div>
        <div className="pluginsForm">
          <TaskModelsPage key={task.id} rpc={rpc} mirror={mirror} taskId={task.id} />
        </div>
      </div>
    )
  }

  const active = activeId === undefined ? undefined : BUILT_IN.find((row) => row.id === activeId)
  if (active !== undefined && mirror !== undefined) {
    return (
      <div className="pluginsPage" data-testid="plugins-drilldown">
        <button type="button" className="pluginsBack" onClick={() => { setActiveId(undefined) }}>
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true"><path d="m10 4-4 4 4 4" strokeLinecap="round" strokeLinejoin="round" /></svg>
          插件
        </button>
        <div className="pluginsCardHead">
          <span className="pluginsGlyphBadge" aria-hidden="true"><PluginGlyph kind={active.id} /></span>
          <div>
            <h2 className="pluginsTitle">{active.name}</h2>
            <p className="pluginsDesc">{active.description}</p>
          </div>
        </div>
        <div className="pluginsForm">
          <SchemaCard
            title={active.name}
            ns={active.ns}
            mirror={mirror}
            mutate={mutate}
          />
        </div>
      </div>
    )
  }

  return (
    <div className="pluginsPage" data-testid="plugins-page">
      <div className="pluginsHeading">
        <h1 className="pluginsHeadingTitle">插件</h1>
        <p className="pluginsHeadingDesc">安装、启用并配置插件</p>
      </div>
      <section aria-labelledby="builtin-heading">
        <h2 className="pluginsSectionTitle" id="builtin-heading">内置插件设置</h2>
        <div className="pluginsCards">
          {BUILT_IN.map((row) => {
            const served = describeView?.namespaces.some((ns) => ns.ns === row.ns) ?? false
            return (
              <button
                key={row.id}
                type="button"
                className="pluginsCard"
                data-plugin={row.id}
                data-served={served ? 'true' : 'false'}
                onClick={() => { if (served) setActiveId(row.id) }}
                aria-disabled={served ? undefined : true}
              >
                <span className="pluginsGlyphBadge" aria-hidden="true"><PluginGlyph kind={row.id} /></span>
                <span className="pluginsCardText">
                  <span className="pluginsCardName">{row.name}</span>
                  <span className="pluginsCardDesc">{served ? row.description : '本部署未提供该装配行'}</span>
                </span>
              </button>
            )
          })}
          {taskSlots.map((slot) => {
            const served = describeView?.namespaces.some((ns) => ns.ns === slot.settingsNs) ?? false
            return (
              <button
                key={`auxiliary-model:${slot.id}`}
                type="button"
                className="pluginsCard"
                data-plugin={`auxiliary-model:${slot.id}`}
                data-served={served ? 'true' : 'false'}
                onClick={() => { if (served) setTaskId(slot.id) }}
                aria-disabled={served ? undefined : true}
              >
                <span className="pluginsGlyphBadge" aria-hidden="true"><PluginGlyph kind={slot.id} /></span>
                <span className="pluginsCardText">
                  <span className="pluginsCardName">{resolveLocalizedText(slot.label)}</span>
                  <span className="pluginsCardDesc">{served ? '选择该任务的模型和推理等级。' : '本部署未提供该装配行'}</span>
                </span>
              </button>
            )
          })}
        </div>
      </section>
      <section aria-labelledby="experimental-heading" style={{ marginTop: '20px' }}>
        <h2 className="pluginsSectionTitle" id="experimental-heading">实验功能</h2>
        <div className="pluginsCards">
          {EXPERIMENTAL_BUNDLES.map((bundle) => {
            const enabled = experimentalEnabled[bundle.id] ?? false
            return (
              <button
                key={bundle.id}
                type="button"
                className="pluginsCard"
                data-experimental={bundle.id}
                data-enabled={enabled ? 'true' : 'false'}
                aria-pressed={enabled}
                disabled={rpc === undefined}
                onClick={() => { void toggleExperimental(bundle.id) }}
              >
                <span className="pluginsGlyphBadge" aria-hidden="true"><PluginGlyph kind={bundle.id} /></span>
                <span className="pluginsCardText">
                  <span className="pluginsCardName">{bundle.name}</span>
                  <span className="pluginsCardDesc">{enabled ? '已启用' : '已停用'} · {bundle.description}</span>
                </span>
              </button>
            )
          })}
        </div>
        {experimentalNotice !== undefined
          ? <p role="status" className="pluginsHeadingDesc">{experimentalNotice}</p>
          : null}
      </section>
      <section aria-labelledby="inventory-heading" style={{ marginTop: '20px' }}>
        <h2 className="pluginsSectionTitle" id="inventory-heading">已装配插件</h2>
        <PluginInventoryCard rpc={props.rpc} />
      </section>
    </div>
  )
}

/** The notifications that refresh the describe mirror (the same set the
 * settings page subscribes to). */
const SETTINGS_REFRESH: readonly string[] = [
  'settings/document-updated',
  'credentials/record-updated',
  'credentials/reference-updated',
  'llm/adapters-updated',
  'llm/models-updated',
  'auxiliary-model/changed',
]

/** The built-in task page: the task's model and effort row from the shared
 * models store (dsh `PluginModels` built-in page). */
function TaskModelsPage(props: {
  readonly rpc: RpcCaller
  readonly mirror: SettingsDescribeMirror
  readonly taskId: string
}): JSX.Element {
  const [controller] = useState(() => new ModelsSettingsStore(props.rpc, schemaOperations, props.mirror))
  const [operations] = useState(() => createModelsOperations(props.rpc, props.mirror))
  const actions = useMemo(() => auxiliaryActions(controller, operations), [controller, operations])
  const useSnapshot = useCallback(<T,>(select: (state: ModelsSettingsState) => T): T => (
    useSyncExternalStore(controller.store.subscribe, () => select(controller.store.getSnapshot()))
  ), [controller])
  useEffect(() => {
    void controller.load()
    return () => { controller.dispose() }
  }, [controller])
  const state = useSnapshot(value => value)
  const catalog = state.auxiliary !== undefined && !('error' in state.auxiliary)
    ? state.auxiliary.catalog
    : undefined
  const tasks = catalog?.auxiliarySlots
    ?.filter(slot => slot.rowId === undefined && slot.id === props.taskId)
    .flatMap(slot => {
      const namespace = state.namespaces.get(slot.settingsNs)
      return namespace === undefined ? [] : [{ ...slot, namespace }]
    })
  let data: AuxiliarySettings | undefined
  if (state.auxiliary !== undefined) {
    if ('error' in state.auxiliary) data = state.auxiliary
    else {
      const namespace = state.namespaces.get('auxiliary-model')
      data = namespace === undefined ? undefined : { catalog: state.auxiliary.catalog, namespace }
    }
  }
  return (
    <AuxiliaryModels
      key={props.taskId}
      {...actions}
      tasks={tasks}
      data={data}
      readOnly={!state.writable}
      loading={state.status !== 'ready'}
      t={key => modelsZh[key as ModelsKey]}
    />
  )
}
