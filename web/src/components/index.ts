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
export { ApprovalSeat } from './approval/ApprovalSeat.tsx'
export { QuestionSeat } from './questions/QuestionSeat.tsx'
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

export { SettingsOverlay, isOwnerPage, useSettingsShell, SECTION_ORDER, type SettingsOverlayProps, type SettingsSectionRow } from './settings/SettingsRoot.tsx'
export { SettingsPage, SETTINGS_INVALIDATION_EVENTS, type SettingsInvalidations, type SettingsPageProps } from './settings/SettingsPage.tsx'
export { PluginsMainPanel, type PluginsMainPanelProps, type PluginsInvalidations } from './plugins/PluginsMainPanel.tsx'
export { AutomationPanel, type AutomationPanelProps } from './automation/AutomationPanel.tsx'
export { AccountMenu, type AccountMenuProps } from './account/AccountMenu.tsx'
export {
  applyAppearance,
  bootAppearance,
  readAppearance,
  resolvesDark,
  THEME_PREFERENCES,
  writeAppearance,
  type AppearanceState,
  type ThemePreference,
} from './theme.ts'
