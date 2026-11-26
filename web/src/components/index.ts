/** Component index (W1-e-3): the sample-geometry core-face components. */

export { Sidebar, type SidebarProps } from './Sidebar.tsx'
export { ScheduleCatalog, useScheduleCatalog, type ScheduleEvents } from './ScheduleCatalog.tsx'
export {
  WorkspaceGroups,
  WorkspaceFileTree,
  useWorkspaceBaseline,
} from './WorkspaceGroups.tsx'
export { SessionList, type SessionListProps } from './SessionList.tsx'
export { ChatFlow, type ChatFlowProps } from './ChatFlow.tsx'
export { Composer, type ComposerProps } from './Composer.tsx'
export { ApprovalCard, QuestionCard } from './QuestionComposer.tsx'
export { Toasts } from './Toasts.tsx'
export {
  WATERMARK_BASE,
  displayTitleOf,
  dotClass,
  relativeTime,
  rowStateOf,
  workspaceTitleOf,
} from './presentation.ts'
export { JobMenu, jobDuration, type JobMenuProps } from './JobMenu.tsx'
export { TerminalPage, type TerminalPageProps } from './TerminalPage.tsx'
