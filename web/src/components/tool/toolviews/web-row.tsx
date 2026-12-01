import { IconBrowseOutlineRegular, IconGlobeOutlineRegular } from '../../ui-primitives/index.ts'
import type { PropsLocale } from '../../ui-primitives/dsh-deps.ts'
import type { ToolCallViewProps } from '../../ui-primitives/dsh-deps.ts'
import { webCardModel, webFetchHref } from '../models/web-card-model.ts'
import { toolRowModel } from '../models/tool-call-model.ts'
import { ToolRow } from '../components/ToolRow.tsx'

type WebRowProps = ToolCallViewProps & PropsLocale<'conversation'>

const WEB_TITLE_KEYS = {
  web_search: 'tool.title.webSearch',
  web_fetch: 'tool.title.webFetch',
} as const

/** Lets users expand a completed web search or fetch result. */
export function WebRow({ toolName, block, inspect, useDisclosure, t }: WebRowProps) {
  const model = toolRowModel(toolName, block)
  const web = webCardModel(block)
  const icon = toolName === 'web_fetch' ? <IconBrowseOutlineRegular size={14} /> : <IconGlobeOutlineRegular size={14} />
  return (
    <ToolRow
      useDisclosure={useDisclosure}
      t={t}
      variant={model.variant}
      toolName={toolName}
      icon={icon}
      title={t(toolName === 'web_search'
        ? WEB_TITLE_KEYS.web_search
        : toolName === 'web_fetch' ? WEB_TITLE_KEYS.web_fetch : model.titleKey)}
      summary={model.summary}
      output={model.output}
      errorSummary={model.errorSummary}
      web={web}
      href={webFetchHref(block)}
      state={model.state}
      inspect={inspect}
    />
  )
}

