// ========== API Error Types ==========

import {
  isOperationalErrorMessage,
  isReportableError,
  normalizeErrorFingerprintInput,
} from '../../shared/error-report-policy.js'

/** Structured error codes matching backend ApiErrorCode */
export type ApiErrorCode =
  | 'validation_failed'
  | 'permission_denied'
  | 'not_found'
  | 'conflict_exists'
  | 'corrupted_data'
  | 'network_error'
  | 'archive_error'
  | 'password_required'
  | 'incorrect_password'
  | 'cancelled'
  | 'insufficient_space'
  | 'security_violation'
  | 'timeout'
  | 'database_error'
  | 'migration_failed'
  | 'environment_error'
  | 'external_software_blocked'
  | 'application_control_blocked'
  | 'internal'

export type ApiErrorOrigin =
  | 'application'
  | 'user_input'
  | 'environment'
  | 'external_data'
  | 'external_service'
  | 'cancelled'

/** Structured API error from backend */
export interface ApiError {
  code: ApiErrorCode
  message: string
  details?: string
  origin?: ApiErrorOrigin
  operation?: string
  userAction?: string
  reportable?: boolean
}

export interface ErrorReportPolicy {
  code?: ApiErrorCode
  origin?: ApiErrorOrigin
  operation?: string
  message: string
  reportable: boolean
  fingerprintInput: string
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function parseApiErrorObject(value: Record<string, unknown>): ApiError | null {
  const code = value.code
  const message = value.message
  const details = value.details
  const origin = value.origin
  const operation = value.operation
  const userAction = value.userAction
  const reportable = value.reportable

  if (typeof code === 'string' && typeof message === 'string') {
    return {
      code: code as ApiErrorCode,
      message,
      details: typeof details === 'string' ? details : undefined,
      origin: typeof origin === 'string' ? (origin as ApiErrorOrigin) : undefined,
      operation: typeof operation === 'string' ? operation : undefined,
      userAction: typeof userAction === 'string' ? userAction : undefined,
      reportable: typeof reportable === 'boolean' ? reportable : undefined,
    }
  }

  if (message !== undefined) {
    const nested = parseApiError(message)
    if (nested) return nested
  }

  if (value.error !== undefined) {
    const nested = parseApiError(value.error)
    if (nested) return nested
  }

  return null
}

/**
 * Parse a Tauri invoke error to check if it's a structured ApiError
 * @param error The error from invoke (typically a string)
 * @returns Parsed ApiError if structured, or null if it's a plain string error
 */
export function parseApiError(error: unknown): ApiError | null {
  if (typeof error === 'string') {
    // Try to parse as JSON (structured error)
    try {
      const parsed = JSON.parse(error)
      if (isRecord(parsed)) {
        return parseApiErrorObject(parsed)
      }
    } catch {
      // Not JSON, it's a plain string error
    }

    const displayMatch = error.match(/^\[([a-z_]+)]\s+(.+?)(?:\s+\((.*)\))?$/)
    if (displayMatch) {
      return {
        code: displayMatch[1] as ApiErrorCode,
        message: displayMatch[2],
        details: displayMatch[3],
      }
    }

    return null
  }

  if (isRecord(error)) {
    return parseApiErrorObject(error)
  }

  if (error instanceof Error) {
    return parseApiError(error.message)
  }

  return null
}

/**
 * Check if an error has a specific error code
 */
export function isApiErrorCode(error: unknown, code: ApiErrorCode): boolean {
  const apiError = parseApiError(error)
  return apiError?.code === code
}

/**
 * Get the error message from either an ApiError or plain string
 */
export function getErrorMessage(error: unknown): string {
  const apiError = parseApiError(error)
  if (apiError) {
    return apiError.message
  }
  if (typeof error === 'string') {
    return error
  }
  if (error instanceof Error) {
    return error.message
  }
  if (isRecord(error)) {
    if (typeof error.message === 'string') {
      return error.message
    }
    if (typeof error.error === 'string') {
      return error.error
    }
    try {
      return JSON.stringify(error)
    } catch {
      // Ignore JSON serialization failures and fall back below.
    }
  }
  return String(error)
}

export function getErrorReportPolicy(error: unknown): ErrorReportPolicy {
  const apiError = parseApiError(error)
  const message = apiError?.message ?? getErrorMessage(error)
  const reportable = isReportableError({
    code: apiError?.code,
    origin: apiError?.origin,
    operation: apiError?.operation,
    message,
    reportable: apiError?.reportable,
  })

  return {
    code: apiError?.code,
    origin: apiError?.origin,
    operation: apiError?.operation,
    message,
    reportable,
    fingerprintInput: normalizeErrorFingerprintInput({
      code: apiError?.code,
      origin: apiError?.origin,
      operation: apiError?.operation,
      message,
    }),
  }
}

/**
 * Known user/environment/data errors that should not show the bug-report CTA.
 */
export function shouldHideBugReportForMessage(message: string): boolean {
  return isOperationalErrorMessage(message)
}

// ========== Addon Types ==========

export enum AddonType {
  Aircraft = 'Aircraft',
  /** Scenery with Earth nav data (.dsf files) */
  Scenery = 'Scenery',
  /** Scenery library with library.txt */
  SceneryLibrary = 'SceneryLibrary',
  Plugin = 'Plugin',
  Navdata = 'Navdata',
  /** Aircraft livery (auto-detected by pattern) */
  Livery = 'Livery',
  /** FlyWithLua Lua script */
  LuaScript = 'LuaScript',
  /** Aircraft model patch — overlaid into an existing aircraft folder (user-directed) */
  Patch = 'Patch',
}

/** Represents a nested archive within another archive */
export interface NestedArchiveInfo {
  /** Path within parent archive (e.g., "aircraft/A330.zip") */
  internalPath: string
  /** Password for this specific nested archive (if different from parent) */
  password?: string
  /** Archive format: "zip", "7z", or "rar" */
  format: string
}

/** Extraction chain for nested archives (outer to inner order) */
export interface ExtractionChain {
  /** Ordered list of archives to extract (outer to inner) */
  archives: NestedArchiveInfo[]
  /** Final internal root after all extractions */
  finalInternalRoot?: string
}

export interface NavdataInfo {
  name: string
  cycle?: string
  airac?: string
}

export interface VersionInfo {
  version?: string
}

export interface InstallTask {
  /** Standalone XLua runtime requiring a warning before global installation. */
  isXluaRuntime?: boolean
  id: string
  type: AddonType
  sourcePath: string
  /** Stable internal source path used when the original source may be transient. */
  resolvedSourcePath?: string
  /** Original file or folder supplied by the user before source-path resolution. */
  originalInputPath?: string
  targetPath: string
  displayName: string
  conflictExists?: boolean
  /** For archives: the root folder path inside the archive to extract from */
  archiveInternalRoot?: string
  /** For nested archives: extraction chain (takes precedence over archiveInternalRoot) */
  extractionChain?: ExtractionChain
  /** Whether to overwrite existing folder (delete before install) */
  shouldOverwrite?: boolean
  /** Password for encrypted archives */
  password?: string
  /** Estimated uncompressed size in bytes (for archives) */
  estimatedSize?: number
  /** Size warning message if archive is suspiciously large or has high compression ratio */
  sizeWarning?: string
  /** Whether user has confirmed they trust this archive (for large/suspicious archives) */
  sizeConfirmed?: boolean
  /** For Navdata: existing cycle info (if conflict exists) */
  existingNavdataInfo?: NavdataInfo
  /** For Navdata: new cycle info to be installed */
  newNavdataInfo?: NavdataInfo
  /** For Aircraft/Plugin: existing version info (if conflict exists) */
  existingVersionInfo?: VersionInfo
  /** For Aircraft/Plugin: new version info to be installed */
  newVersionInfo?: VersionInfo
  /** Whether to backup liveries during clean install (Aircraft only) */
  backupLiveries?: boolean
  /** Whether to backup configuration files during clean install (Aircraft only) */
  backupConfigFiles?: boolean
  /** Glob patterns for config files to backup (Aircraft only) */
  configFilePatterns?: string[]
  /** Whether to backup navdata during clean install (Navdata only) */
  backupNavdata?: boolean
  /** For Livery: the aircraft type this livery belongs to (e.g., "FF777") */
  liveryAircraftType?: string
  /** For Livery: whether the target aircraft is installed */
  liveryAircraftFound?: boolean
  /** For LuaScript: whether FlyWithLua plugin is installed */
  flyWithLuaInstalled?: boolean
  /** For LuaScript: companion files/folders referenced by SCRIPT_DIRECTORY */
  companionPaths?: string[]
  /** Optional replacements bundled alongside a scenery's default files. */
  sceneryOptions?: {
    root: string
    name: string
    files: { source: string; destination: string }[]
  }[]
  selectedSceneryOption?: string
  /** For Patch: back up files that will be overwritten before merging (revertable) */
  patchBackup?: boolean
  /** For Patch: selected aircraft root that all write targets must stay inside */
  patchAircraftRoot?: string
  /** Per-install record directory, including optional copies of the original files */
  patchBackupDir?: string
}

export interface AnalysisResult {
  tasks: InstallTask[]
  errors: string[]
  /** List of archive paths that require a password */
  passwordRequired: string[]
  /** Map of nested archive paths to their parent archive */
  nestedPasswordRequired?: Record<string, string>
}

export interface ConflictInfo {
  task: InstallTask
  existingVersion?: string
  newVersion?: string
}

// --- Aircraft model patch (overlay install) ---

export type PatchConfidence = 'high' | 'medium' | 'low'

/** A candidate target aircraft, ranked by file tree evidence. */
export interface PatchAircraftCandidate {
  folderName: string
  displayName: string
  matchedCount: number
  fileCount: number
  matchScore: number
  bestOffset: string
  bestDestination: string
  ambiguousMapping: boolean
  confidence: PatchConfidence
}

export interface PatchTargetDetection {
  candidates: PatchAircraftCandidate[]
  recommendedFolder?: string | null
}

/** A suggested archive-subfolder -> aircraft-subpath mapping. */
export interface PatchMapping {
  archiveSubpath: string
  destSubpath: string
  fileCount: number
  confidence: PatchConfidence
  /** Machine-readable reason token (e.g. "matchedExisting:142", "liveryFolder"). */
  reason: string
}

export interface PatchPlan {
  /** Directory and file paths inside the archive, for manual mapping edits. */
  archiveTree: string[]
  suggestedMappings: PatchMapping[]
  /** Archive top-level entries not covered by any suggested mapping. */
  unmapped: string[]
  /** Existing directories at any depth under the target aircraft. */
  aircraftDirectories: string[]
  /** Local memory key for this aircraft and archive layout. */
  mappingKey: string
}

/** A user-confirmed mapping sent back to the backend to build install tasks. */
export interface PatchMappingInput {
  archiveSubpath: string
  destSubpath: string
}

export interface PatchMappingPreview {
  fileCount: number
  overwriteCount: number
  destinationExists: boolean
}

/** Plain-language preview of what a patch install will do. */
export interface PatchInstallSummary {
  /** Distinct files that will be written across all mappings. */
  totalFiles: number
  /** How many of those already exist at their destination (overwritten). */
  overwriteCount: number
  /** Confirms that installation still matches the preview. */
  planId: string
  mappingPreviews: PatchMappingPreview[]
  unmapped: string[]
}

export interface PatchBackupSession {
  id: string
  name: string
  timestamp: number | null
  /** Size of the original file, whether or not a restorable copy was kept. */
  files: { path: string; sizeBytes: number }[]
  addedFiles: string[] | null
  hasBackup: boolean
  preserveEnabled: boolean
  legacy: boolean
  interrupted: boolean
  cleanupOnly: boolean
  blockedBy: string | null
  error: string | null
}

export interface PatchRestoreResult {
  restoredCount: number
  removedCount: number
  skippedCount: number
  backupCleanupError: string | null
}

export type InstallPhase = 'calculating' | 'installing' | 'verifying' | 'finalizing'

export interface InstallProgress {
  percentage: number
  totalBytes: number
  processedBytes: number
  currentTaskIndex: number
  totalTasks: number
  currentTaskName: string
  currentFile?: string | null
  phase: InstallPhase
  /** Verification progress (0-100), only present during verifying phase */
  verificationProgress?: number
  /** Current task progress percentage (0-100), represents progress of current task only */
  currentTaskPercentage: number
  /** Current task total bytes */
  currentTaskTotalBytes: number
  /** Current task processed bytes */
  currentTaskProcessedBytes: number
  /** Active tasks in parallel mode */
  activeTasks?: ParallelTaskProgress[]
  /** Count of completed tasks in parallel mode */
  completedTaskCount?: number
  /** IDs of completed tasks in parallel mode */
  completedTaskIds?: string[]
}

export interface ParallelTaskProgress {
  taskId: string
  taskIndex: number
  taskName: string
  phase: InstallPhase
  percentage: number
  currentFile?: string | null
}

export interface TaskResult {
  taskId: string
  taskName: string
  success: boolean
  errorMessage?: string
}

export interface InstallResult {
  totalTasks: number
  successfulTasks: number
  failedTasks: number
  taskResults: TaskResult[]
}

export interface UpdateInfo {
  currentVersion: string
  latestVersion: string
  isUpdateAvailable: boolean
  releaseNotes: string
  releaseUrl: string
  publishedAt: string
}

// ========== Scenery Auto-Sorting Types ==========

export enum SceneryCategory {
  FixedHighPriority = 'FixedHighPriority',
  Airport = 'Airport',
  DefaultAirport = 'DefaultAirport',
  RegionalOverlay = 'RegionalOverlay',
  Library = 'Library',
  Overlay = 'Overlay',
  AirportMesh = 'AirportMesh',
  Mesh = 'Mesh',
  Other = 'Other',
  Unrecognized = 'Unrecognized',
}

export type AirportFlattenSourceKind = 'default' | 'custom'

export interface AirportFlattenTarget {
  icao: string
  airportName: string
  sourceKind: AirportFlattenSourceKind
  sourceLabel: string
  sourcePath: string
  folderName?: string
  flattened: boolean
}

export interface AirportFlattenSearchResult {
  icao: string
  airportName: string
  hasDefaultSource: boolean
  customSourceCount: number
}

export interface SetAirportFlattenRequest {
  xplanePath: string
  icao: string
  sourceKind: AirportFlattenSourceKind
  folderName?: string
  sourcePath?: string
  enabled: boolean
}

export type AirportFlattenOverrideStatus = 'inSync' | 'drifted' | 'sourceMissing'

export interface AirportFlattenOverride {
  icao: string
  airportName: string
  sourceKind: AirportFlattenSourceKind
  sourceLabel: string
  sourcePath: string
  folderName?: string
  desiredFlattened: boolean
  currentFlattened: boolean | null
  status: AirportFlattenOverrideStatus
  updatedAt: number
}

export interface AirportFlattenApplyFailure {
  icao: string
  sourcePath: string
  error: string
}

export interface AirportFlattenApplyAllResult {
  applied: number
  skipped: number
  failed: AirportFlattenApplyFailure[]
}

export interface SceneryPackageInfo {
  folderName: string
  category: SceneryCategory
  subPriority: number
  lastModified: number
  hasAptDat: boolean
  airportId?: string
  hasDsf: boolean
  hasLibraryTxt: boolean
  hasTextures: boolean
  hasObjects: boolean
  textureCount: number
  indexedAt: number
  requiredLibraries: string[]
  missingLibraries: string[]
  enabled: boolean
  sortOrder: number
}

export interface SceneryIndexStats {
  totalPackages: number
  byCategory: Record<string, number>
  lastUpdated: number
}

export interface SceneryIndexStatus {
  indexExists: boolean
  totalPackages: number
}

export interface SceneryIndexScanResult {
  indexExists: boolean
  added: string[]
  removed: string[]
  updated: string[]
}

export interface SceneryManagerEntry {
  cfgDisabled?: boolean
  updateCheckFailed?: boolean
  folderName: string
  category: SceneryCategory
  subPriority: number
  enabled: boolean
  sortOrder: number
  updateUrl?: string
  updateProvider?: 'skunkcrafts'
  version?: string
  latestVersion?: string
  manualUpdateUrl?: string
  hasUpdate: boolean
  missingLibraries: string[]
  requiredLibraries: string[]
  continent?: string
  duplicateTiles: string[]
  duplicateAirports: string[]
  airportId?: string
  originalCategory?: SceneryCategory
  flattenAvailable: boolean
  flattened: boolean
}

export interface SceneryManagerData {
  entries: SceneryManagerEntry[]
  totalCount: number
  enabledCount: number
  missingDepsCount: number
  duplicateTilesCount: number
  duplicateAirportsCount: number
  needsSync: boolean
  /** Raw tile overlap data (all overlaps, before XPME filtering) for real-time recalculation */
  tileOverlaps: Record<string, string[]>
}

// ========== Management Types ==========

export interface AircraftInfo {
  updateCheckFailed?: boolean
  folderName: string
  displayName: string
  acfFile: string
  acfFiles: AircraftAcfFileInfo[]
  enabled: boolean
  hasMixedAcfStates: boolean
  hasLiveries: boolean
  liveryCount: number
  version?: string
  updateUrl?: string
  updateProvider?: 'skunkcrafts' | 'x-updater' | 'zibo'
  latestVersion?: string
  hasUpdate: boolean
  cfgDisabled?: boolean
}

export interface AircraftAcfFileInfo {
  fileName: string
  enabled: boolean
}

export interface LiveryInfo {
  folderName: string
  displayName: string
  iconPath: string | null
}

export interface PluginInfo {
  updateCheckFailed?: boolean
  folderName: string
  displayName: string
  xplFiles: string[]
  enabled: boolean
  platform: string
  version?: string
  updateUrl?: string
  updateProvider?: 'skunkcrafts' | 'x-updater'
  latestVersion?: string
  manualUpdateUrl?: string
  hasUpdate: boolean
  cfgDisabled?: boolean
  hasScripts: boolean
  scriptCount: number
}

export type AddonUpdatableItemType =
  | 'aircraft'
  | 'plugin'
  | 'scenery'
  | 'livery'
  | 'other'
  | 'custom'

export interface SkunkProduct {
  itemType: Exclude<AddonUpdatableItemType, 'livery'>
  folderName: string
  displayName: string
  version: string | null
  disabled: boolean
  channel: string
  selectedChannel?: string
  pack: string | null
  member: string | null
  configError?: string
}

export interface SkunkMember {
  id: string
  folder: string
  depot: string
}

export interface SkunkPack {
  id: string
  name: string
  missing: SkunkMember[]
}

export interface SkunkInventory {
  addons: SkunkProduct[]
  packs: SkunkPack[]
  customFolders: string[]
  warnings: string[]
}

export interface AddonUpdateDrawerTask {
  itemType: AddonUpdatableItemType
  folderName: string
  displayName: string
  initialLocalVersion?: string
  initialTargetVersion?: string
  updateProvider?: string
}

export interface AddonUpdateOptions {
  useBeta?: boolean
  includeLiveries: boolean
  /** Explicit choice for this item. Otherwise SkunkCrafts can use its aircraft cfg. */
  itemLiveries?: boolean
  applyBlacklist: boolean
  preserveInstalledPatches: boolean
  rollbackOnFailure: boolean
  parallelDownloads?: number
  crcWorkers?: number
  channel?: 'stable' | 'beta' | 'alpha'
  freshInstall?: boolean
  preserveLiveries?: boolean
  preserveConfigFiles?: boolean
  chunkedDownloadEnabled?: boolean
  threadsPerTask?: number
  totalThreads?: number
  runningAction?: 'wait' | 'force'
  fullCheck?: boolean
  expectedSkunkModule?: string
}

export interface AddonUpdatePreview {
  provider?: string
  itemType: string
  folderName: string
  localVersion?: string
  targetVersion?: string
  selectedChannel: 'stable' | 'beta' | 'alpha' | string
  availableChannels: string[]
  changelog?: string
}

export type AddonManualDownloadReason = 'drive-limit' | 'release-page'

export type ZiboInstallMode = 'patch' | 'major-clean'

export interface SkunkChannelChoices {
  selected: string | null
  mainLabel: string
  channels: string[]
}

export interface AddonUpdatePlan {
  provider?: string
  itemType: string
  folderName: string
  localVersion?: string
  remoteVersion?: string
  remoteModule?: string
  manualDownloadUrl?: string
  manualDownloadReason?: AddonManualDownloadReason
  ziboInstallMode?: ZiboInstallMode
  remoteLocked: boolean
  hasUpdate: boolean
  estimatedDownloadBytes: number
  addFiles: string[]
  replaceFiles: string[]
  deleteFiles: string[]
  skipFiles: string[]
  ignoredFiles?: string[]
  warnings: string[]
  hasBetaConfig: boolean
  activeChannel?: string
  productName?: string
  liveryUpdates?: boolean
  notes?: { changelog?: string | null; readme?: string | null }
  skunkChannels?: SkunkChannelChoices
  legacyBetaEnabled?: boolean
}

export interface AddonUpdateProgressEvent {
  xplanePath: string
  rootGeneration?: number
  itemType: string
  folderName: string
  stage: string
  status: string
  percentage: number
  processedBytes: number
  totalBytes: number
  processedUnits: number
  totalUnits: number
  currentFile?: string | null
  speedBytesPerSec: number
  message?: string | null
}

export interface AddonUpdateResult {
  provider?: string
  success: boolean
  message: string
  itemType: string
  folderName: string
  localVersion?: string
  remoteVersion?: string
  updatedFiles: number
  deletedFiles: number
  skippedFiles: number
  rollbackUsed: boolean
}

export interface AddonUpdaterCredentials {
  login: string
  licenseKey: string
}

export interface AddonDiskSpaceInfo {
  freeBytes: number
  totalBytes: number
}

export interface LuaScriptInfo {
  fileName: string
  displayName: string
  enabled: boolean
}

export interface NavdataManagerInfo {
  folderName: string
  providerName: string
  cycle?: string
  airac?: string
  enabled: boolean
}

export interface BackupFileEntry {
  relativePath: string
  checksum: string
  size: number
}

export interface NavdataBackupVerification {
  providerName: string
  cycle?: string
  airac?: string
  backupTime: string
  files: BackupFileEntry[]
  fileCount: number
}

export interface NavdataBackupInfo {
  folderName: string
  verification: NavdataBackupVerification
}

export interface ManagementData<T> {
  entries: T[]
  totalCount: number
  enabledCount: number
}

export type ManagementTab = 'aircraft' | 'plugin' | 'navdata' | 'scenery' | 'skunkcrafts'

export type ManagementItemType = 'aircraft' | 'plugin' | 'navdata'

export type ScreenshotMediaType = 'image' | 'video'

export interface ScreenshotMediaItem {
  id: string
  name: string
  fileName: string
  path: string
  mediaType: ScreenshotMediaType
  ext: string
  size: number
  modifiedAt: number
  width?: number | null
  height?: number | null
  duration?: number | null
  editable: boolean
  previewable: boolean
}

export interface ScreenshotCrop {
  x: number
  y: number
  width: number
  height: number
}

export interface ScreenshotEditParams {
  crop: ScreenshotCrop | null
  rotate: number
  exposure: number
  contrast: number
  saturation: number
  temperature: number
  highlights: number
  shadows: number
  sharpness: number
  denoise: number
}

// ========== CSL Management Types ==========

export type CslPackageStatus = 'checking' | 'not_installed' | 'needs_update' | 'up_to_date'

export interface CslPackageInfo {
  name: string
  total_size_bytes: number
  file_count: number
  description: string
  status: CslPackageStatus
  files_to_update: number
  update_size_bytes: number
  last_updated: string
}

export interface CslPath {
  path: string
  source: string
  plugin_name: string | null
}

export interface CslScanResult {
  packages: CslPackageInfo[]
  paths: CslPath[]
  server_version: string
  index_warning?: string | null
}

export interface CslProgress {
  request_id: string
  package_name: string
  current_file: number
  total_files: number
  current_file_name: string
  bytes_downloaded: number
  total_bytes: number
}

export interface CslLinkSyncProgress {
  request_id: string
  phase: 'preparing' | 'syncing' | 'completed' | 'failed'
  current_target_path: string
  current_package_name: string
  current_file_name: string
  processed_files: number
  total_files: number
  completed_targets: number
  total_targets: number
  message?: string | null
}

// ========== Gateway Management Types ==========

export interface GatewayAirportSearchResult {
  icao: string
  airportName: string | null
  sceneryCount: number | null
  recommendedSceneryId: number | null
  recommendedArtist: string | null
  recommendedAcceptedAt: string | null
  aheadOfCurrentXplane?: boolean | null
}

export interface GatewayScenerySummary {
  sceneryId: number
  artist: string | null
  status: string | null
  approvedDate: string | null
  comment: string | null
  recommended: boolean
}

export interface GatewayAirportDetail {
  icao: string
  airportName: string | null
  sceneryCount: number | null
  recommendedSceneryId: number | null
  recommendedArtist: string | null
  recommendedAcceptedAt: string | null
  sceneries: GatewayScenerySummary[]
  aheadOfCurrentXplane?: boolean | null
  currentXplaneReleaseVersion?: string | null
  currentXplaneReleaseDate?: string | null
  currentXplaneSceneryId?: number | null
  currentXplaneArtist?: string | null
  currentXplaneApprovedDate?: string | null
}

export interface GatewaySceneryDetail {
  sceneryId: number
  icao: string | null
  airportName: string | null
  status: string | null
  artist: string | null
  approvedDate: string | null
  comment: string | null
  features: string[]
}

export interface GatewayInstalledAirport {
  id: number
  airportIcao: string
  airportName: string
  sceneryId: number
  folderName: string
  artist: string | null
  approvedDate: string | null
  installedAt: number
  updateAvailable: boolean | null
  latestSceneryId: number | null
  latestArtist: string | null
  latestApprovedDate: string | null
  aheadOfCurrentXplane?: boolean | null
  currentXplaneReleaseVersion?: string | null
  currentXplaneReleaseDate?: string | null
  currentXplaneSceneryId?: number | null
  currentXplaneArtist?: string | null
  currentXplaneApprovedDate?: string | null
}

export interface GatewayInstallWarning {
  kind: string
  message: string
}

export interface GatewayReleaseContext {
  detectedVersionRaw: string | null
  matchedReleaseVersion: string | null
  matchedReleaseDate: string | null
  comparisonAvailable: boolean
}

// ============================================================================
// Doctor — diagnostic reports (mirrors src-tauri/src/analysis/doctor.rs)
// ============================================================================

export interface DetectedInjector {
  id: string
  evidence: string
}

export interface CompetingOrganizer {
  id: string
  evidence: string
}

export interface DoctorFileFindings {
  problems: string[]
  errors: string[]
}

export interface DoctorVolumeSpace {
  availableBytes: number | null
  totalBytes: number | null
  error: string | null
}

export type DoctorVulkanRuntime =
  | { state: 'available'; version: string; meetsMinimum: boolean }
  | { state: 'missing' | 'unavailable'; detail: string }

export interface DoctorEnvironmentReport {
  installationId: string
  installation: {
    rootUsable: boolean
    core: DoctorFileFindings
    aircraft: DoctorFileFindings
    airfoils: DoctorFileFindings
  }
  diskSpace: DoctorVolumeSpace
  directoryAccess: { blocked: string[]; errors: string[] }
  vulkanRuntime: DoctorVulkanRuntime | null
  inProgramFiles: boolean
  isSteamInstall: boolean
  readonlyCount: number
  readonlyScanCapped: boolean
  readonlyScanErrors: string[]
  readonlyScanPerformed: boolean
  injectors: DetectedInjector[]
  competingOrganizers: CompetingOrganizer[]
  system: DoctorHostSystemSnapshot
}

export interface DoctorHostSystemSnapshot {
  os: string
  osVersion: string | null
  architecture: string
  cpuModel: string | null
  logicalCores: number
  physicalCores: number | null
  totalMemoryBytes: number
  availableMemoryBytes: number
}

export interface DoctorSceneryIndexHealth {
  indexExists: boolean
  indexedCount: number
  filesystemCount: number
  missingFromIndex: string[]
  missingFromDisk: string[]
}

export interface DoctorXfastHealthReport {
  appDataDir: string
  appDataWritable: boolean
  appDataWriteError: string | null
  diskSpace: DoctorVolumeSpace
  databaseOk: boolean | null
  databaseDetails: string[]
  schemaCompatible: boolean | null
  sceneryIndex: DoctorSceneryIndexHealth | null
  sceneryIndexError: string | null
}

export type NavdataStatus = 'expired' | 'expiring_soon' | 'not_yet_effective' | 'ok' | 'unknown'

export interface NavdataCycleReport {
  folderName: string
  providerName: string
  cycle: string | null
  airac: string | null
  effectiveDate: string | null
  expiryDate: string | null
  daysRemaining: number | null
  status: NavdataStatus
  metadataConflict?: string | null
  source: string
}

export interface DoctorNavdataLayer {
  present: boolean
  problems: string[]
  errors: string[]
  headers: string[]
}

export interface DoctorNavdataReport {
  bundled: DoctorNavdataLayer
  overrideData: DoctorNavdataLayer
  supplemental: DoctorNavdataLayer
  cycles: NavdataCycleReport[]
  metadataErrors: string[]
}
