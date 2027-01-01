// SPDX-License-Identifier: GPL-2.0-only
// The Tauri v2 IPC contract between ui/ and windrop-desktop (SPEC §3.4, §3.5).
// Field names are the camelCase serde projection of the Rust DTOs; keep the two
// sides in step when either changes.

// ------------------------------------------------------------------ routing

/** Every WebView2 window loads the same bundle and routes on this name. */
export type ViewKind =
  | 'main'
  | 'finder'
  | 'send'
  | 'settings'
  | 'wifi'
  | 'history'
  | 'confirm'
  | 'warning'
  | 'module-dialog'
  | 'appleid'
  | 'mac-import'
  | 'xiaomi-pair'
  | 'xiaomi-login';

export const VIEW_KINDS: readonly ViewKind[] = [
  'main',
  'finder',
  'send',
  'settings',
  'wifi',
  'history',
  'confirm',
  'warning',
  'module-dialog',
  'appleid',
  'mac-import',
  'xiaomi-pair',
  'xiaomi-login',
];

/** Settings window tabs (`--settings <tab>`, `open_window('settings', tab)`). */
export type SettingsTab =
  | 'general'
  | 'network'
  | 'appleid'
  | 'plugins'
  | 'mta'
  | 'hardware'
  | 'updates'
  | 'about';

/** Kinds accepted by `open_window`. */
export type OpenWindowKind =
  | 'main'
  | 'finder'
  | 'send'
  | 'settings'
  | 'wifi'
  | 'history'
  | 'mac_import'
  | 'appleid'
  | 'xiaomi_pair'
  | 'xiaomi_login';

export type WindowAction = 'close' | 'hide' | 'minimize' | 'toggle_maximize' | 'start_drag';

// ------------------------------------------------------------------ model / devices

/** What AirDrop is doing, as the design's states. */
export type AirState =
  | 'ready'
  | 'starting'
  | 'standby'
  | 'off'
  | 'error'
  | 'service_stopped'
  | 'no_adapter';

export type QuickMode = 'concurrent' | 'dedicated' | 'ondemand' | 'off';
export type ReceiveMode = 'off' | 'contacts' | 'everyone';
export type DeviceView = 'radar' | 'list' | 'grid';
export type DeviceKind = 'camera' | 'phone' | 'tablet' | 'laptop' | 'desktop';

/** What became of the last send to a device ("" when idle). */
export type DeviceSendState = '' | 'asking' | 'sending' | 'finishing' | 'sent' | 'declined' | 'failed';

export interface AppModelDto {
  status: string;
  detail: string;
  looking: boolean;
  discoveryBeaconUnavailable: boolean;
  /** Apple devices that answered as Contacts Only and are therefore hidden. */
  contactsOnly: number;
  radioOn: boolean;
  air: AirState | string;
  mode: QuickMode | '';
  modeChanging: boolean;
  modeNotice: string;
  radioDeaf: boolean;
  channel: number;
  ssid: string;
  /** Newer version found, "" if none. */
  update: string;
  updatePreview: boolean;
  /** Receiving allowed (visible to others). */
  allow: boolean;
  mtaOn: boolean;
  localSendOn: boolean;
  quickShareOn: boolean;
  huaweiShareOn: boolean;
  xiaomiOn: boolean;
  relayOn: boolean;
  otherProtocolOn: boolean;
  /** Bumped each time received files are stored (radar hub pulses green). */
  savedPulseSeq: number;
}

/** Someone asking to send to this PC. */
export interface RequestDto {
  id: string;
  sender: string;
  model: string;
  /** "3 photos", already localized. */
  what: string;
  /** "wants to send 3 photos", already localized. */
  wants: string;
  peerId?: string | null;
  peerAddress?: string | null;
  status: string;
  /** 0..1 */
  progress: number;
  receiving: boolean;
  receiveProgressKnown?: boolean;
  /** Optional thumbnail (nd-theme:// or data URL produced by the backend). */
  thumbnailUrl?: string | null;
  fileCount?: number;
  totalBytes?: number;
}

export interface DeviceDto {
  id: string;
  name: string;
  model: string;
  address: string;
  protocol: string;
  /** "AirDrop", "LocalSend", "OPPO Share", … */
  protocolLabel: string;
  isMta: boolean;
  unsupported: boolean;
  deviceKind: DeviceKind;
  /** Theme device icon (nd-theme://assets/...), null when the theme has none. */
  artIconUrl: string | null;
  status: string;
  /** 0..1 */
  progress: number;
  busy: boolean;
  stale: boolean;
  confirmCancel: boolean;
  isDefault: boolean;
  canCancel: boolean;
  state: DeviceSendState | string;
  ask?: RequestDto | null;
  forAsk?: boolean;
}

export type TransferDirection = 'received' | 'sent';
export type TransferStatus = 'done' | 'failed' | 'declined' | 'cancelled' | string;

export interface TransferRecordDto {
  id: string;
  direction: TransferDirection;
  peer: string;
  name: string;
  paths: string[];
  url: string;
  bytes: number;
  status: TransferStatus;
  error: string;
  livePhoto: boolean;
  /** ISO-8601 local time. */
  when: string;
}

export type PluginTone = 'neutral' | 'ok' | 'warn' | 'error';

export interface PluginBarActionDto {
  id: string;
  label: string;
  primary: boolean;
  enabled: boolean;
}

export interface PluginBarDto {
  pluginId: string;
  pluginName: string;
  text: string;
  tone: PluginTone;
  actions: PluginBarActionDto[];
}

export interface PluginMenuItemDto {
  id: string;
  label: string;
  checked: boolean;
  enabled: boolean;
}

// ------------------------------------------------------------------ settings

export interface RelayRuleDto {
  from: string;
  to: string;
}

export type AutoAcceptMode = 'off' | 'contacts' | 'everyone';

/** Typed projection of Windrop.Core Settings. */
export interface SettingsDto {
  deviceName: string;
  deviceNameFromPc: string | null;
  saveFolder: string;
  customSaveFolder: string | null;
  ask: boolean;
  autoAcceptMode: AutoAcceptMode;
  mediaFormat: 'compatible' | 'original' | string;
  autoConvertHeic: boolean;
  autoCopyReceivedText: boolean;
  sortFolderLanguage: string;
  sortReceivedFiles: boolean;
  preserveTimestamps: boolean;
  alwaysAccept: string[];
  recentSenders: string[];
  startWithWindows: boolean;
  discoverable: boolean;
  language: string;
  serviceId: string;
  checkUpdates: boolean;
  previewUpdates: boolean;
  deleteInstallerAfterInstall: boolean;
  updateLaunch: string;
  updateSource: string;
  hubIcon: string;
  trayIcon: string;
  hotkey: boolean;
  hotkeyKeys: string;
  showTransferSpeed: boolean;
  dragFloatWindow: boolean;
  dragFloatDock: 'left' | 'right' | string;
  dragFloatAnchor: number;
  dragFloatX: number;
  dragFloatY: number;
  dragFloatPinned: boolean;
  finderLook: boolean;
  finderLeft: number;
  finderTop: number;
  finderWidth: number;
  finderHeight: number;
  defaultDevices: string[];
  appleIdOn: boolean;
  appleIdClientInfo: string;
  appleIdUserAgent: string;
  receive: ReceiveMode;
  deviceView: DeviceView;
  /** Chosen theme id ("" = follow system). */
  accent: string;
  mtaOn: boolean;
  localSendOn: boolean;
  quickShareOn: boolean;
  huaweiShareOn: boolean;
  xiaomiShareOn: boolean;
  xiaomiMode: 'account' | 'everyone';
  relayOn: boolean;
  relayRules: RelayRuleDto[];
  pluginsOff: string[];
  clashLink: string;
  storeSources: string[];
  mtaRelayKeepLocal: boolean;
  skipVersion: string;
}

export interface ModulesStateDto {
  managed: boolean;
  clashAuto: boolean;
  enabled: string[];
  installedViews: string[];
}

export interface AppStateDto {
  defaultAuto?: {phase: 'waiting' | 'timeout' | 'blocked'; pendingNames?: string[]; pendingCount?: number; seconds?: number; dispatchedCount?: number; reasons?: string[]} | null;
  model: AppModelDto;
  devices: DeviceDto[];
  /** Staged send paths / URLs. */
  files: string[];
  history: TransferRecordDto[];
  pluginBars: PluginBarDto[];
  /** Keyed by pluginId, at most 4 items each. */
  pluginPeerMenus: Record<string, PluginMenuItemDto[]>;
  settings: SettingsDto;
  modules: ModulesStateDto;
  isElevated: boolean;
}

// ------------------------------------------------------------------ theme (§3.5)

export type ThemeBaseSkin = 'fluent' | 'framed';
export type TitleBarStyle = 'windows' | 'macos';
export type BackdropMode = 'mica' | 'acrylic' | 'tabbed' | 'solid' | string;
export type WindowCorners = 'round' | 'small' | 'square' | string;
export type BrandMark = 'airdrop' | 'cat' | string;
export type ArtStretch = 'none' | 'fill' | 'uniform' | 'uniformToFill' | string;

export interface ThemeArtUrlsDto {
  brandMark?: string | null;
  hubIcon?: string | null;
  windowBackground?: string | null;
  windowBackgroundStretch?: ArtStretch | null;
  windowBackgroundOpacity?: number | null;
  windowBackgroundTile?: boolean | null;
  radarOverlay?: string | null;
  radarOverlayStretch?: ArtStretch | null;
  radarOverlayOpacity?: number | null;
  radarOverlayTile?: boolean | null;
  /** Keyed by DeviceKind. */
  deviceIcons?: Record<string, string>;
}

export interface ThemePayloadDto {
  /** Resolved `--nd-*` custom properties (name includes the leading `--`). */
  cssVars: Record<string, string>;
  themeId: string;
  baseSkin: ThemeBaseSkin;
  dark: boolean;
  titleBarStyle: TitleBarStyle;
  backdropMode: BackdropMode;
  corners: WindowCorners;
  brandMark: BrandMark;
  skinStep: boolean;
  framedCards: boolean;
  dialogAccentBar: boolean;
  shadowScale: number;
  useCatMark?: boolean;
  artUrls: ThemeArtUrlsDto;
  uiFontFamily: string;
  /** Sandboxed `styles.css` (built-in skin CSS + theme pack CSS). */
  sanitizedCss: string;
  /** Theme default device view, "" if none. */
  defaultView?: DeviceView | '';
}

export interface LocalePayloadDto {
  code: string;
  strings: Record<string, string>;
}

// ------------------------------------------------------------------ Wi-Fi

export type WifiSecurity = 'open' | 'wep' | 'wpa' | 'wpa2' | 'wpa3' | 'enterprise' | string;

export interface WifiNetworkDto {
  dbm?: number;
  ssid: string;
  bssid?: string;
  /** 0..100 */
  signal: number;
  secure: boolean;
  security?: WifiSecurity;
  channel?: number;
  band?: '2.4' | '5' | '6' | string;
  known: boolean;
  connected: boolean;
}

export interface WifiKnownDto {
  ssid: string;
  auto: boolean;
  secure: boolean;
}

export type WifiConnectPhase = '' | 'connecting' | 'connected' | 'failed' | 'portal' | 'disconnected';

export interface WifiStateDto {
  ip?: string;
  gateway?: string;
  cardCannot?: boolean;
  /** Raw service state ("on", "off", "no_adapter", …). */
  state: string;
  connected: string;
  scanning: boolean;
  connect: {
    ssid: string;
    phase: WifiConnectPhase | string;
    error: string;
  };
  networks: WifiNetworkDto[];
  known: WifiKnownDto[];
  /** Captive portal URL, "" if none. */
  portalUrl?: string;
}

// ------------------------------------------------------------------ dialogs

export interface DialogButtonDto {
  label: string;
  primary?: boolean;
  destructive?: boolean;
}

export interface DialogInitBase {
  dialogId: string;
  title: string;
}

export interface ConfirmDialogInitDto extends DialogInitBase {
  kind: 'confirm';
  message: string;
  detail?: string;
  buttons: DialogButtonDto[];
  /** Optional text box (e.g. rename). */
  input?: { value: string; placeholder?: string } | null;
  /** "Don't ask again" style checkbox label. */
  checkLabel?: string | null;
}

export interface WarningDialogInitDto extends DialogInitBase {
  kind: 'warning';
  message: string;
  detail?: string;
  buttons: DialogButtonDto[];
}

export interface ModuleDialogPermissionDto {
  id: string;
  label: string;
  detail: string;
  risky: boolean;
}

export interface ModuleDialogInitDto extends DialogInitBase {
  kind: 'module-dialog';
  pluginId: string;
  pluginName: string;
  version: string;
  author: string;
  message: string;
  permissions: ModuleDialogPermissionDto[];
  /** Unsigned / sideloaded package: the "block" choice is offered. */
  canBlock: boolean;
  buttons: DialogButtonDto[];
}

export interface AppleIdDialogInitDto extends DialogInitBase {
  kind: 'appleid';
  status: AppleIdStatusDto;
}

export interface MacImportDialogInitDto extends DialogInitBase {
  kind: 'mac-import';
  candidates: MacImportCandidateDto[];
}

export interface XiaomiPairDialogInitDto extends DialogInitBase {
  kind: 'xiaomi-pair';
  pairing: XiaomiPairingDto;
}

export interface XiaomiLoginDialogInitDto extends DialogInitBase {
  kind: 'xiaomi-login';
  status: XiaomiLyraStatusDto;
}

export type DialogInitDto =
  | ConfirmDialogInitDto
  | WarningDialogInitDto
  | ModuleDialogInitDto
  | AppleIdDialogInitDto
  | MacImportDialogInitDto
  | XiaomiPairDialogInitDto
  | XiaomiLoginDialogInitDto;

// ------------------------------------------------------------------ drop / snapshot / bootstrap

export interface DropHoverDto {
  x: number;
  y: number;
  active: boolean;
}

export interface SnapshotPayloadDto {
  /** Snapshot view name, e.g. "main-list", "settings-network". */
  view: string;
  state: AppStateDto;
  theme: ThemePayloadDto;
  locale: LocalePayloadDto;
  extra?: Record<string, unknown> | null;
}

export interface BootstrapPayloadDto {
  view: ViewKind;
  tab?: SettingsTab | string | null;
  state: AppStateDto;
  theme: ThemePayloadDto;
  locale: LocalePayloadDto;
  wifi?: WifiStateDto | null;
  dialog?: DialogInitDto | null;
}

// ------------------------------------------------------------------ settings bundle

export type ThemeKind = 'theme' | 'accent';

/** How the Settings swatch is painted (mirrors Theme.Swatch). */
export type ThemeSwatchDto =
  | { type: 'solid'; color: string }
  | { type: 'linear'; angle: number; stops: { color: string; offset: number }[] }
  | { type: 'bands'; stops: { color: string; end: number }[] }
  | { type: 'image'; url: string };

export interface ThemeListItemDto {
  id: string;
  name: string;
  description: string;
  kind: ThemeKind;
  order: number;
  isBuiltIn: boolean;
  baseSkin: ThemeBaseSkin;
  mode: 'auto' | 'light' | 'dark';
  author: string;
  version: string;
  swatch: ThemeSwatchDto;
  /** CSS paint ready to drop into `background:` for the swatch dot. */
  swatchCss: string;
}

export interface PluginSettingDefDto {
  key: string;
  label: string;
  type: 'text' | 'secret' | 'bool' | 'choice' | 'number' | string;
  description?: string;
  default?: string;
  choices?: { value: string; label: string }[];
  placeholder?: string;
}

export interface PluginInfoDto {
  id: string;
  name: string;
  description: string;
  version: string;
  author: string;
  enabled: boolean;
  /** "dotnet", "python", "native", … */
  runtime: string;
  homepage?: string;
  permissions: string[];
  grantedPermissions: string[];
  settings: PluginSettingDefDto[];
  hasUpdate?: boolean;
  latestVersion?: string;
  error?: string;
}

export interface BuiltInModuleDto {
  id: string;
  name: string;
  description: string;
  enabled: boolean;
  installed: boolean;
  experimental: boolean;
}

export interface DefaultTargetDto {
  id: string;
  name: string;
  protocol: string;
  /** Currently seen nearby. */
  present: boolean;
}

export interface RadioCardDto {
  id: string;
  name: string;
  vendorId: string;
  deviceId: string;
  driver: string;
  backend: string;
  supported: boolean;
  selected: boolean;
  concurrent: boolean;
  status: string;
}

export interface RadioModelDto {
  id: string;
  name: string;
  backend: string;
  concurrent: boolean;
  notes?: string;
}

export interface AppleIdentityDto {
  signedIn: boolean;
  email: string;
  name: string;
  contactsCount: number;
  validationRecordExpires?: string | null;
}

export interface XiaomiAccountDto {
  signedIn: boolean;
  userId: string;
  nickname: string;
  avatarUrl?: string | null;
}

export interface SettingsBundleDto {
  settings: SettingsDto;
  themes: ThemeListItemDto[];
  plugins: PluginInfoDto[];
  builtInModules: BuiltInModuleDto[];
  relayRules: RelayRuleDto[];
  defaultTargets: DefaultTargetDto[];
  hardwareCards: RadioCardDto[];
  hardwareModels: RadioModelDto[];
  appleIdentity: AppleIdentityDto;
  xiaomiAccount: XiaomiAccountDto;
  version: string;
  platform: string;
  hotkeyDisplay: string;
}

export interface SaveSettingsResultDto {
  saved: boolean;
  hotkeyTaken: boolean;
}

// ------------------------------------------------------------------ store / updater

export interface StoreEntryDto {
  id: string;
  name: string;
  description: string;
  version: string;
  author: string;
  url: string;
  sha256: string;
  size: number;
  homepage?: string;
  permissions: string[];
  runtime?: string;
  source: string;
  installedVersion?: string | null;
}

export interface ThemeEntryDto {
  id: string;
  name: string;
  description: string;
  version: string;
  author: string;
  url: string;
  sha256: string;
  size: number;
  swatchCss?: string;
  previewUrl?: string | null;
  source: string;
  installed: boolean;
}

export interface StoreCatalogDto {
  plugins: StoreEntryDto[];
  themes: ThemeEntryDto[];
  /** Per-source fetch errors, keyed by source URL. */
  errors: Record<string, string>;
}

export interface ReleaseDto {
  version: string;
  tag: string;
  preview: boolean;
  notes: string;
  url: string;
  installerUrl: string;
  sha256: string;
  size: number;
  publishedAt: string;
}

export interface UpdateCheckDto {
  available: boolean;
  release: ReleaseDto | null;
  current: string;
  error?: string | null;
}

// ------------------------------------------------------------------ diagnostics / identity

export interface MtaDiagReportDto {
  ok: boolean;
  summary: string;
  lines: { label: string; value: string; ok: boolean | null }[];
  /** The full text, as saved by `save_mta_diagnostics`. */
  report: string;
}

export interface MacImportCandidateDto {
  path: string;
  name: string;
  source: string;
  modified: string;
  contacts: number;
  valid: boolean;
}

export interface XiaomiPairingDto {
  ip: string;
  port: number;
  ssid: string;
  /** SVG or PNG data URL produced by the backend. */
  qrDataUrl: string;
  ready: boolean;
  error?: string | null;
}

export type AppleIdPhase = 'signed_out' | 'signing_in' | 'needs_2fa' | 'signed_in' | 'error';

export interface AppleIdStatusDto {
  phase: AppleIdPhase | string;
  email: string;
  name: string;
  contactsCount: number;
  error: string;
  busy: boolean;
  adiProvisioned: boolean;
}

export type XiaomiLyraPhase = 'idle' | 'waiting_scan' | 'scanned' | 'signed_in' | 'expired' | 'error';

export interface XiaomiLyraStatusDto {
  phase: XiaomiLyraPhase | string;
  qrDataUrl: string | null;
  userId: string;
  nickname: string;
  error: string;
}

// ------------------------------------------------------------------ events

export const ND_EVENTS = {
  tab: 'nd://tab',
  state: 'nd://state',
  theme: 'nd://theme',
  locale: 'nd://locale',
  wifi: 'nd://wifi',
  dialogInit: 'nd://dialog-init',
  drop: 'nd://drop',
  dropHover: 'nd://drop-hover',
  snapshotRender: 'nd://snapshot-render',
} as const;

export interface NdEventMap {
  'nd://tab': string;
  'nd://state': AppStateDto;
  'nd://theme': ThemePayloadDto;
  'nd://locale': LocalePayloadDto;
  'nd://wifi': WifiStateDto;
  'nd://dialog-init': DialogInitDto;
  'nd://drop': { x: number; y: number; items: string[] };
  'nd://drop-hover': DropHoverDto;
  'nd://snapshot-render': SnapshotPayloadDto;
}

export type NdEventName = keyof NdEventMap;
