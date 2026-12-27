/** General work-details and coding-view controls (dsh Chat preference rows). */
import { useId, type JSX } from 'react'
import { TRANSCRIPT_VIEW_MODES, useChatPreferences, writeChatPreferences,
  type CollapseTiming, type TranscriptViewMode } from '../../chat-preferences.ts'
const VIEWS: Readonly<Record<TranscriptViewMode, string>> = {
  compact: '简洁', standard: '标准', detailed: '详细', verbose: '完全展开',
}
function Row(props: {
  readonly title: string, readonly description: string, readonly labelledBy: string
  readonly children: JSX.Element
}): JSX.Element {
  return <div className="settingsPreferenceRow">
    <div className="settingsPreferenceText"><div id={props.labelledBy} className="settingsPreferenceTitle">{props.title}</div>
      <div className="settingsPreferenceDescription">{props.description}</div></div>{props.children}</div>
}
export function GeneralConversationSection(): JSX.Element {
  const preferences = useChatPreferences()
  const modeId = useId(); const timingId = useId(); const codingId = useId()
  const update = (patch: Parameters<typeof writeChatPreferences>[0]): void => { writeChatPreferences(patch) }
  return <div className="settingsConversationPreferences">
    <Row title="工作步骤展示" description="选择希望看到多少工具调用细节" labelledBy={modeId}>
      <select id={`${modeId}-select`} name="transcript-view" aria-labelledby={modeId} className="settingsPreferenceSelector" value={preferences.transcriptView}
        onChange={event => { update({ transcriptView: event.target.value as TranscriptViewMode }) }}>
        {TRANSCRIPT_VIEW_MODES.map(value => <option key={value} value={value}>{VIEWS[value]}</option>)}
      </select>
    </Row>
    <Row title="工作步骤收起时机" description="选择何时自动收起工作步骤" labelledBy={timingId}>
      <select id={`${timingId}-select`} name="collapse-timing" aria-labelledby={timingId} className="settingsPreferenceSelector" value={preferences.collapseTiming}
        onChange={event => { update({ collapseTiming: event.target.value as CollapseTiming }) }}>
        <option value="completion">回答结束后</option><option value="next-input">下次有新消息时</option>
      </select>
    </Row>
    <Row title="显示编程视图" description="显示轨迹、代码差异和全部 Agent preset" labelledBy={codingId}>
      <button type="button" role="switch" aria-checked={preferences.codingView} aria-labelledby={codingId}
        className="settingsCodingSwitch" onClick={() => { update({ codingView: !preferences.codingView }) }}>
        <span className="settingsCodingSwitchThumb" />
      </button>
    </Row>
  </div>
}
