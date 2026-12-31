/** The application API layer (W1-e-3): session RPC, session streams, the
 * forwarded-event registry, and the one-client assembly over the W1-e-2
 * transport. */

export {
  API_CHANNEL,
  ApiError,
  callApi,
  clientTimeZone,
  createInteractionApi,
  createSessionApi,
  downloadSessionExport,
  saveExportBlob,
  sessionAddress,
  sessionAddressOf,
  unwrap,
  type ApiFailure,
  type ExportOutcome,
  type GoalRef,
  type GoalViewValue,
  type InteractionApi,
  type SessionAddress,
  type SessionApi,
  type SessionListValue,
  type SessionPageValue,
  type SessionPromptRequest,
  type SessionPromptValue,
  type SessionSummaryRow,
} from './rpc.ts'
export {
  createSessionStreams,
  parseControlBaseline,
  parseControlFrame,
  parseFollowFrame,
  parseFollowSnapshot,
  type AssistantStreamFrame,
  type ControlBaseline,
  type ControlFrame,
  type ControlProjectionBlock,
  type ControlProjectionFrame,
  type FollowAssistantFrame,
  type FollowEventFrame,
  type FollowFrame,
  type FollowRequest,
  type FollowSnapshot,
  type SessionEventLike,
  type SessionRecordLike,
  type SessionStreams,
} from './stream.ts'
export type { TimelineState } from '../state/app-store.ts'
export {
  FORWARDED_EVENT_TABLE,
  ForwardedEventRegistry,
  registryCoversDshWhitelist,
  routeOf,
  EventRoute,
  type ForwardedEventRow,
} from './events.ts'
export {
  createWebClient,
  type MuxOpener,
  type NotificationSinks,
  type WebClient,
} from './connection.ts'
export { createWebConnectionRpc, randomUuid } from '../transport/index.ts'
export type { WaterfallDelivery, RemoteEventReplyOutcome } from '../transport/index.ts'
export {
  createMcpManagerApi,
  mcpManagerProbe,
  mcpManagerRestart,
  parseMcpServerList,
  type McpCloseResult,
  type McpManagerApi,
  type McpProbeResult,
  type McpServerStatus,
  type McpServerView,
} from './mcp.ts'

export {
  SETTINGS_NAMESPACE,
  credentialsDescribe,
  credentialsSet,
  credentialsUnset,
  llmDiscoverModels,
  llmListConfigurableProviders,
  llmListProviders,
  settingsDescribe,
  settingsMutate,
  settingsOpenDocument,
  settingsReplace,
  settingsUpdate,
  type CredentialInfo,
  type LlmConfigurableProvider,
  type LlmDiscoveredModel,
  type LlmProviderInfo,
  type SettingsDescribeValue,
  type SettingsNamespaceView,
  type SettingsPathOp,
  type SettingsSecretSlot,
} from './settings.ts'

export {
  workspaceArchiveAllSessions,
  workspaceArchiveSession,
  workspaceBaseline,
  workspaceCheckResources,
  workspaceCreate,
  workspaceFileList,
  workspaceFileRead,
  workspaceFileReadBytes,
  workspacePinSession,
  workspaceUnarchiveSession,
  workspaceUnpinSession,
  workspaceUpdateEnvironment,
  type EnvironmentResource,
  type EnvironmentView,
  type WorkspaceBaseline,
  type WorkspaceDirectoryEntry,
  type WorkspaceDirectoryListing,
  type WorkspaceFileBytes,
  type WorkspaceFileText,
  type WorkspaceLocation,
  type WorkspaceView,
} from './workspace.ts'

export { officeRender, type OfficeRenderResult } from './office.ts'
