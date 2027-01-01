// SPDX-License-Identifier: GPL-2.0-only
// Typed wrappers for the Tauri v2 IPC contract (SPEC §3.4). Inside Tauri every
// call goes straight to @tauri-apps/api; outside it (the headless snapshot
// harness, or `vite dev` in a browser) commands reject with TauriUnavailableError
// and events come only from the local bus, which the harness feeds through
// window.__ndRenderSnapshot / window.__ndEmit.

import { invoke as tauriInvoke } from '@tauri-apps/api/core';
import { listen as tauriListen, type UnlistenFn } from '@tauri-apps/api/event';
import type {
  AppleIdStatusDto,
  BootstrapPayloadDto,
  DefaultTargetDto,
  DeviceView,
  MacImportCandidateDto,
  MtaDiagReportDto,
  NdEventMap,
  NdEventName,
  OpenWindowKind,
  QuickMode,
  RadioCardDto,
  ReceiveMode,
  ReleaseDto,
  RelayRuleDto,
  SaveSettingsResultDto,
  SettingsBundleDto,
  SnapshotPayloadDto,
  StoreCatalogDto,
  StoreEntryDto,
  ThemeEntryDto,
  UpdateCheckDto,
  WindowAction,
  XiaomiLyraStatusDto,
  XiaomiPairingDto,
} from '../types/ipc';
import { ND_EVENTS } from '../types/ipc';

export type { UnlistenFn };

declare global {
  // __TAURI_INTERNALS__ is probed with `in` only, so it is not redeclared here
  // (@tauri-apps/api owns that declaration).
  interface Window {
    /** Snapshot harness entry: renders a view from a full payload. */
    __ndRenderSnapshot?: (payload: SnapshotPayloadDto) => void;
    /** Snapshot harness / tests: deliver any nd:// event locally. */
    __ndEmit?: <E extends NdEventName>(event: E, payload: NdEventMap[E]) => void;
  }
}

export class TauriUnavailableError extends Error {
  constructor(readonly command: string) {
    super(`Tauri IPC is unavailable (command "${command}")`);
    this.name = 'TauriUnavailableError';
  }
}

/** True when running inside a Tauri v2 WebView. */
export function isTauri(): boolean {
  if (location.search === '?snapshot') return false;
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

/** Invokes a backend command. Rejects with TauriUnavailableError outside Tauri. */
export function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri()) return Promise.reject(new TauriUnavailableError(command));
  return tauriInvoke<T>('dispatch', { command, args: args ?? {} });
}

/** Fire-and-forget command: failures are logged, never thrown. */
function fire(command: string, args?: Record<string, unknown>): Promise<void> {
  return invoke<void>(command, args).catch((err: unknown) => {
    if (!(err instanceof TauriUnavailableError)) console.warn(`[nd] ${command} failed`, err);
  });
}

// ------------------------------------------------------------------ events

type LocalHandler = (payload: unknown) => void;
const localBus = new Map<string, Set<LocalHandler>>();

/** Delivers an event to local listeners only (snapshot harness, tests, in-page echoes). */
export function emitLocal<E extends NdEventName>(event: E, payload: NdEventMap[E]): void {
  const handlers = localBus.get(event);
  if (!handlers) return;
  for (const h of [...handlers]) {
    try {
      h(payload);
    } catch (err) {
      console.error(`[nd] ${event} handler failed`, err);
    }
  }
}

/**
 * Subscribes to an nd:// event. Listens on the Tauri event bus when available
 * and always on the local bus, so harness-injected payloads reach the same code.
 */
export async function listen<E extends NdEventName>(
  event: E,
  handler: (payload: NdEventMap[E]) => void,
): Promise<UnlistenFn> {
  const local: LocalHandler = (p) => handler(p as NdEventMap[E]);
  let set = localBus.get(event);
  if (!set) localBus.set(event, (set = new Set()));
  set.add(local);

  let remote: UnlistenFn | null = null;
  if (isTauri()) {
    try {
      remote = await tauriListen<NdEventMap[E]>(event, (e) => handler(e.payload));
    } catch (err) {
      console.warn(`[nd] listen ${event} failed`, err);
    }
  }
  return () => {
    set.delete(local);
    remote?.();
  };
}

/** Installs the window hooks the headless snapshot harness drives. Idempotent. */
export function installHarnessHooks(): void {
  if (typeof window === 'undefined') return;
  window.__ndEmit ??= (event, payload) => emitLocal(event, payload);
  window.__ndRenderSnapshot ??= (payload) => emitLocal(ND_EVENTS.snapshotRender, payload);
}

// ------------------------------------------------------------------ lifecycle & chrome

export const appReady = (windowLabel: string) =>
  invoke<BootstrapPayloadDto>('app_ready', { windowLabel });

export const windowAction = (windowLabel: string, action: WindowAction) =>
  fire('window_action', { windowLabel, action });

export const openWindow = (kind: OpenWindowKind, tab?: string) =>
  fire('open_window', { kind, tab: tab ?? null });

export const setFinderRect = (left: number, top: number, width: number, height: number) =>
  fire('set_finder_rect', { left, top, width, height });

// ------------------------------------------------------------------ main / send / finder / transfers

export const setReceiveMode = (mode: ReceiveMode) => fire('set_receive_mode', { mode });
export const setDiscoverable = (on: boolean) => fire('set_discoverable', { on });
export const setDeviceView = (view: DeviceView) => fire('set_device_view', { view });
export const selectQuickMode = (mode: QuickMode) => fire('select_quick_mode', { mode });

export const pickFilesToSend = () => invoke<string[]>('pick_files_to_send');
export const addStagedFiles = (paths: string[]) => fire('add_staged_files', { paths });
export const clearStagedFiles = () => fire('clear_staged_files');
export const removeStagedFile = (index: number) => fire('remove_staged_file', { index });

export const canPasteClipboard = () => invoke<boolean>('can_paste_clipboard');
export const pasteFromClipboard = () => invoke<string[]>('paste_from_clipboard');

export const sendToDevices = (deviceIds: string[], files?: string[]) =>
  invoke<void>('send_to_devices', { deviceIds, files: files ?? null });

export const armOrCancelTransfer = (deviceId: string) => fire('arm_or_cancel_transfer', { deviceId });
export const disarmAllCancels = () => fire('disarm_all_cancels');

export const answerRequest = (requestId: string, accept: boolean, alwaysAccept?: boolean) =>
  fire('answer_request', { requestId, accept, alwaysAccept: alwaysAccept ?? null });

export const toggleDefaultDevice = (deviceId: string) =>
  invoke<boolean>('toggle_default_device', { deviceId });

export const openSaveFolder = () => fire('open_save_folder');
export const openHistoryItem = (id: string) => fire('open_history_item', { id });
export const copyHistoryItem = (id: string) => fire('copy_history_item', { id });
export const removeHistoryItem = (id: string) => fire('remove_history_item', { id });
export const clearHistory = () => fire('clear_history');

export const pluginUiAction = (
  pluginId: string,
  source: 'bar' | 'peer',
  actionId: string,
  peerId?: string,
) => fire('plugin_ui_action', { pluginId, source, actionId, peerId: peerId ?? null });

// ------------------------------------------------------------------ settings / hardware / network / relay

export const getSettingsBundle = () => invoke<SettingsBundleDto>('get_settings_bundle');
export const saveSettingsPatch = (patch: Record<string, unknown>) =>
  invoke<SaveSettingsResultDto>('save_settings_patch', { patch });
export const browseSaveFolder = () => invoke<string | null>('browse_save_folder');

export const selectLanguage = (code: string) => fire('select_language', { code });
export const selectTheme = (id: string) => fire('select_theme', { id });
export const importThemeDialog = () => fire('import_theme_dialog');
export const installThemeFile = (path: string, confirm: boolean) =>
  invoke<void>('install_theme_file', { path, confirm });
export const removeCustomTheme = (id: string) => invoke<void>('remove_custom_theme', { id });
export const openThemesFolder = () => fire('open_themes_folder');

export const getCards = () => invoke<RadioCardDto[]>('get_cards');
export const selectManualCard = (id: string) => invoke<void>('select_manual_card', { id });

export const setRelayRules = (rules: RelayRuleDto[]) => invoke<void>('set_relay_rules', { rules });
export const setDefaultTargets = (targets: DefaultTargetDto[]) =>
  invoke<void>('set_default_targets', { targets });

export const mtaBluetoothDiagnostics = () => invoke<MtaDiagReportDto>('mta_bluetooth_diagnostics');
export const saveMtaDiagnostics = (report: string) =>
  invoke<string | null>('save_mta_diagnostics', { report });

export const setBuiltinModules = (modules: string[]) => invoke<void>('set_builtin_modules', { modules });
export const togglePluginEnabled = (id: string, enabled: boolean) =>
  invoke<void>('toggle_plugin_enabled', { id, enabled });
export const getPluginSettings = (id: string) =>
  invoke<Record<string, string>>('get_plugin_settings', { id });
export const savePluginSetting = (id: string, key: string, value: string, secret: boolean) =>
  invoke<void>('save_plugin_setting', { id, key, value, secret });
export const setPluginPermission = (id: string, perm: string, allowed: boolean) =>
  invoke<void>('set_plugin_permission', { id, perm, allowed });

export const runDiagnosticReport = () => fire('run_diagnostic_report');
export const startWindowsService = () => invoke<void>('start_windows_service');

// ------------------------------------------------------------------ store & updater

export const fetchStoreCatalog = (sources: string[]) =>
  invoke<StoreCatalogDto>('fetch_store_catalog', { sources });
export const installStorePlugin = (entry: StoreEntryDto) =>
  invoke<string>('install_store_plugin', { entry });
export const installPluginFile = (path: string) => invoke<string>('install_plugin_file', { path });
export const updateAllPlugins = (entries: StoreEntryDto[]) =>
  invoke<string>('update_all_plugins', { entries });
export const removePlugin = (id: string) => invoke<string>('remove_plugin', { id });
export const installStoreTheme = (entry: ThemeEntryDto) =>
  invoke<string>('install_store_theme', { entry });

export const checkForUpdates = (manual: boolean) => invoke<UpdateCheckDto>('check_for_updates', { manual });
export const skipVersion = (version: string) => fire('skip_version', { version });
export const downloadAndInstallUpdate = (release: ReleaseDto) =>
  invoke<void>('download_and_install_update', { release });

// ------------------------------------------------------------------ Wi-Fi

export const wifiScan = () => fire('wifi_scan');
export const wifiConnect = (ssid: string, password?: string) =>
  invoke<void>('wifi_connect', { ssid, password: password ?? null });
export const wifiDisconnect = () => fire('wifi_disconnect');
export const wifiForget = (ssid: string) => fire('wifi_forget', { ssid });
export const wifiSetAuto = (ssid: string, auto: boolean) => fire('wifi_set_auto', { ssid, auto });

// ------------------------------------------------------------------ Apple ID

export const appleIdStatus = () => invoke<AppleIdStatusDto>('appleid_status');
export const appleIdSignIn = (email: string, password: string) =>
  invoke<AppleIdStatusDto>('appleid_sign_in', { email, password });
export const appleIdSubmit2fa = (code: string) => invoke<AppleIdStatusDto>('appleid_submit_2fa', { code });
export const appleIdSignOut = () => invoke<void>('appleid_sign_out');
export const appleIdResetAdi = () => invoke<void>('appleid_reset_adi');
export const appleIdRefresh = () => invoke<AppleIdStatusDto>('appleid_refresh');
export const appleIdImportContactsVcf = () => invoke<number>('appleid_import_contacts_vcf');
export const appleIdExportLog = () => invoke<string | null>('appleid_export_log');

// ------------------------------------------------------------------ Mac import / Xiaomi / dialogs

export const macImportScan = () => invoke<MacImportCandidateDto[]>('mac_import_scan');
export const macImportApply = (path: string, passphrase: string, contacts: string) => invoke<void>('mac_import_apply', { path, passphrase, contacts });

export const xiaomiPairingInfo = () => invoke<XiaomiPairingDto>('xiaomi_pairing_info');
export const xiaomiLyraStartQrLogin = () => invoke<XiaomiLyraStatusDto>('xiaomi_lyra_start_qr_login');
export const xiaomiLyraPollLogin = () => invoke<XiaomiLyraStatusDto>('xiaomi_lyra_poll_login');
export const xiaomiLyraStatus = () => invoke<XiaomiLyraStatusDto>('xiaomi_lyra_status');
export const xiaomiLyraLogout = () => invoke<void>('xiaomi_lyra_logout');

export const submitDialogResult = (
  dialogId: string,
  buttonIndex: number,
  inputValue?: string,
  blocked?: boolean,
) =>
  fire('submit_dialog_result', {
    dialogId,
    buttonIndex,
    inputValue: inputValue ?? null,
    blocked: blocked ?? null,
  });
