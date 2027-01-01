import { invoke as capture } from '@tauri-apps/api/core';
// SPDX-License-Identifier: GPL-2.0-only
// Entry point & view router for all 13 Windrop WebView2 windows.
// Routes by ?view=<name> (or Tauri window label), wires Tauri nd:// events,
// handles global drop-hover hit-testing & Ctrl+V paste, and exposes the
// deterministic --snapshot hooks (window.__ndRenderSnapshot, window.__ndSnapshotSeek).

import './styles/base.css';
import './styles/views.css';
import './styles/windows.css';

import { clearSeek, seekAnimations } from './lib/anim';
import { setLocale } from './lib/i18n';
import {
  addStagedFiles,
  installThemeFile,
  sendToDevices,
  appReady,
  installHarnessHooks,
  invoke,
  isTauri,
  listen,
  openWindow,
  pasteFromClipboard,
} from './lib/tauri';
import { applyDefaultTheme, applyTheme } from './lib/theme';
import {
  ND_EVENTS,
  VIEW_KINDS,
  type AppStateDto,
  type DialogInitDto,
  type DropHoverDto,
  type SnapshotPayloadDto,
  type ViewKind,
  type WifiStateDto,
} from './types/ipc';
import { DialogsView, mountDialogView, type DialogViewKind } from './views/DialogsView';
import { FinderView, mountFinderView } from './views/FinderView';
import { HistoryView, mountHistoryView } from './views/HistoryView';
import { MainView, mountMainView } from './views/MainView';
import { SendView, mountSendView, type DefaultAutoStatus } from './views/SendView';
import { mountSettingsView, SettingsView } from './views/SettingsView';
import { mountWifiView, WifiView } from './views/WifiView';

declare global {
  interface Window {
    __ndSnapshotSeek?: (ms: number) => void;
  }
}

type ActiveView =
  | { kind: 'main'; view: MainView }
  | { kind: 'finder'; view: FinderView }
  | { kind: 'send'; view: SendView }
  | { kind: 'settings'; view: SettingsView }
  | { kind: 'wifi'; view: WifiView }
  | { kind: 'history'; view: HistoryView }
  | { kind: 'dialog'; dialogKind: DialogViewKind; view: DialogsView };

let active: ActiveView | null = null;
let latestState: AppStateDto = defaultAppState();
let latestWifi: WifiStateDto | null = null;
let latestDialog: DialogInitDto | null = null;

function isDialogKind(kind: ViewKind): kind is DialogViewKind {
  return (
    kind === 'confirm' ||
    kind === 'warning' ||
    kind === 'module-dialog' ||
    kind === 'appleid' ||
    kind === 'mac-import' ||
    kind === 'xiaomi-pair' ||
    kind === 'xiaomi-login'
  );
}

function viewFromLocation(): { view: ViewKind; tab?: string } {
  const params = new URLSearchParams(location.search);
  const rawView = params.get('view') ?? '';
  const tab = params.get('tab') ?? undefined;
  if (VIEW_KINDS.includes(rawView as ViewKind)) {
    return { view: rawView as ViewKind, tab };
  }
  return { view: 'main', tab };
}

function parseSnapshotView(
  name: string,
  state: AppStateDto,
): { view: ViewKind; tab?: string; state: AppStateDto } {
  if (name.startsWith('settings-')) {
    const rest = name.slice('settings-'.length);
    const tab = rest.split('-')[0] || 'general';
    return { view: 'settings', tab, state };
  }
  if (name === 'wifi' || name === 'wifi-windows') {
    return { view: 'wifi', state };
  }
  if (name === 'main-list') {
    return {
      view: 'main',
      state: {
        ...state,
        settings: { ...state.settings, deviceView: 'list' },
      },
    };
  }
  if (name.startsWith('main-')) {
    return { view: 'main', state };
  }
  if (VIEW_KINDS.includes(name as ViewKind)) {
    return { view: name as ViewKind, state };
  }
  return { view: 'main', state };
}

function mountView(
  kind: ViewKind,
  opts: {
    tab?: string;
    extra?: Record<string, unknown> | null;
  } = {},
): void {
  const app = document.getElementById('app');
  if (!app) return;

  // Each view builds its own `.nd-window` root; keep #app as a transparent layout host.
  app.className = 'nd-app-host';
  app.style.display = 'contents';
  document.documentElement.dataset.view = kind;

  active?.view.destroy();
  active = null;

  switch (kind) {
    case 'main': {
      const view = mountMainView(app, latestState, {
        onOpenSettings: (tab) => void openWindow('settings', tab),
      });
      active = { kind: 'main', view };
      break;
    }
    case 'finder': {
      const view = mountFinderView(app, latestState, {
        onOpenSettings: (tab) => void openWindow('settings', tab),
      });
      active = { kind: 'finder', view };
      break;
    }
    case 'send': {
      const view = mountSendView(app, latestState, {
        defaultAuto: (opts.extra?.defaultAuto as DefaultAutoStatus | null) ?? latestState.defaultAuto ?? null,
        onDefaultAutoAction: () => void invoke('dismiss_default_dispatch'),
      });
      active = { kind: 'send', view };
      break;
    }
    case 'settings': {
      const view = mountSettingsView(app, latestState, {
        tab: opts.tab,
        extra: opts.extra,
      });
      active = { kind: 'settings', view };
      break;
    }
    case 'wifi': {
      const wifi = (opts.extra?.wifi as WifiStateDto | undefined) ?? latestWifi;
      const view = mountWifiView(app, latestState, { wifi, extra: opts.extra });
      active = { kind: 'wifi', view };
      break;
    }
    case 'history': {
      const view = mountHistoryView(app, latestState);
      active = { kind: 'history', view };
      break;
    }
    default: {
      if (isDialogKind(kind)) {
        const dialog = (opts.extra?.dialog as DialogInitDto | undefined) ?? latestDialog;
        const view = mountDialogView(app, {
          kind,
          init: dialog,
          extra: opts.extra,
        });
        active = { kind: 'dialog', dialogKind: kind, view };
      }
      break;
    }
  }
}

function handleStateUpdate(state: AppStateDto): void {
  latestState = state;
  if (active?.kind === 'send') active.view.setDefaultAuto(state.defaultAuto ?? null);
  if (!active) return;
  switch (active.kind) {
    case 'main':
    case 'finder':
    case 'send':
    case 'settings':
    case 'history':
      active.view.update(state);
      break;
    case 'wifi':
      active.view.updateAppState(state);
      break;
  }
}

function handleWifiUpdate(wifi: WifiStateDto): void {
  latestWifi = wifi;
  if (active?.kind === 'wifi') {
    active.view.updateWifi(wifi);
  }
}

function handleDialogInit(init: DialogInitDto): void {
  latestDialog = init;
  if (active?.kind === 'dialog') {
    active.view.updateDialog(init);
  }
}

function handleDropHover(payload: DropHoverDto): void {
  for (const prev of document.querySelectorAll('[data-drop-hover="true"]')) {
    prev.removeAttribute('data-drop-hover');
  }
  if (!payload.active) return;
  const hit = document.elementsFromPoint(payload.x, payload.y);
  for (const el of hit) {
    const target = el.closest<HTMLElement>('[data-drop-device-id], [data-drop-zone]');
    if (target) {
      target.setAttribute('data-drop-hover', 'true');
      return;
    }
  }
}

function renderSnapshot(payload: SnapshotPayloadDto): void {
  document.documentElement.dataset.snapshot = 'true';
  clearSeek();
  applyTheme(payload.theme);
  setLocale(payload.locale);
  const parsed = parseSnapshotView(payload.view, payload.state);
  latestState = parsed.state;
  if (payload.extra && 'wifi' in payload.extra) {
    latestWifi = (payload.extra.wifi as WifiStateDto) ?? null;
  }
  if (payload.extra && 'dialog' in payload.extra) {
    latestDialog = (payload.extra.dialog as DialogInitDto) ?? null;
  }
  mountView(parsed.view, { tab: parsed.tab, extra: payload.extra });
  if (payload.view === 'main-done' && active?.kind === 'main') {
    latestState = {
      ...latestState,
      model: { ...latestState.model, savedPulseSeq: (latestState.model.savedPulseSeq || 0) + 1 },
    };
    active.view.update(latestState);
  }
}

function installGlobalShortcuts(): void {
  document.addEventListener('keydown', (ev) => {
    if (ev.defaultPrevented) return;
    if (!(ev.ctrlKey || ev.metaKey) || ev.altKey || ev.shiftKey) return;
    if (ev.key.toLowerCase() !== 'v') return;
    if (active?.kind !== 'main' && active?.kind !== 'send' && active?.kind !== 'finder') return;
    const tgt = ev.target as HTMLElement | null;
    if (tgt?.closest('input, textarea, select, [contenteditable="true"]')) return;
    ev.preventDefault();
    void pasteFromClipboard()
      .then((items) => {
        if (items.length) return addStagedFiles(items);
      })
      .catch(() => undefined);
  });
}

// Offline motion probe: exercise the live update path at 20 Hz, not the seek harness.
async function measureMotion(): Promise<void> {
  const shot = await capture<SnapshotPayloadDto>('motion_model');
  renderSnapshot(shot);
  delete document.documentElement.dataset.snapshot;
  await document.fonts.ready;
  const frame = () => new Promise<number>(resolve => requestAnimationFrame(resolve));
  const base = shot.state;
  const samples: number[][] = [[], [], []];
  const warm = await frame();
  let last = warm;
  while (last - warm < 750) last = await frame();
  const start = last;
  let tick = -1, observed = 0, check = false, pulse = false, hidden = false;
  while (last - start < 8400) {
    const now = await frame();
    const elapsed = now - start;
    const step = Math.floor(elapsed / 50);
    const phase = elapsed < 1400 ? 0 : elapsed < 5400 ? 1 : 2;
    samples[phase].push(now - last);
    last = now;
    hidden ||= document.hidden;
    if (tick === step) continue;
    tick = step;
    const progress = Math.min(1, Math.max(0, (elapsed - 1400) / 4000));
    const sent = elapsed >= 5400;
    const stored = elapsed >= 6700;
    if (phase === 1 || (sent && !check) || (stored && !pulse)) {
      handleStateUpdate({ ...base, model: { ...base.model, savedPulseSeq: base.model.savedPulseSeq + Number(stored) },
        devices: base.devices.map((d, i) => i === 0 && d.ask ? { ...d,
          ask: stored ? null : { ...d.ask, progress, status: '接收中 ' + Math.round(progress * 100) + '%' } }
          : i === 1 ? { ...d, busy: !sent, state: sent ? 'sent' : 'sending', progress,
            status: sent ? '已发送' : '发送中 ' + Math.round(progress * 100) + '%' } : d) });
    }
    const running = document.getAnimations().filter(a => a.playState === 'running');
    observed = Math.max(observed, running.length);
    for (const a of running) {
      const el = (a.effect as KeyframeEffect | null)?.target;
      if (sent && el?.closest('.nd-peer-node[data-state="sent"]')) check = true;
      if (stored && el?.closest('.nd-radar-hub.is-saved')) pulse = true;
    }
  }
  await capture('motion_result', {report: {hidden, observed, check, pulse, samples}});
}

async function boot(): Promise<void> {
  applyDefaultTheme();
  installHarnessHooks();
  installGlobalShortcuts();

  window.__ndRenderSnapshot = (payload: SnapshotPayloadDto) => renderSnapshot(payload);
  window.__ndSnapshotSeek = (ms: number) => seekAnimations(ms);

  if (location.search === '?snapshot') {
    const { getCurrentWindow } = await import('@tauri-apps/api/window');
    if (getCurrentWindow().label === 'motion') return measureMotion();
    const frame = () => new Promise<void>(done => requestAnimationFrame(() => done()));
    let shot = await capture<SnapshotPayloadDto | null>('next_frame');
    while (shot) {
      renderSnapshot(shot);
      await document.fonts.ready;
      await frame();
      const time = Number(shot.extra?.time ?? 1100);
      if (shot.extra?.motion && time >= 360 && active?.kind === 'main') {
        latestState = { ...latestState,
          model: { ...latestState.model, savedPulseSeq: shot.extra.motion === 'receive' ? 1 : 0 },
          devices: latestState.devices.map(d => d.busy ? { ...d, busy: false, state: 'sent' as const, progress: 1, status: '✓' } : d)
        };
        active.view.update(latestState);
      }
      seekAnimations(time >= 360 && shot.extra?.motion ? time - 360 : time);
      await frame(); await frame();
      shot = await capture<SnapshotPayloadDto | null>('next_frame');
    }
    return;
  }

  await Promise.all([
    listen(ND_EVENTS.tab, (tab) => {
      if (active?.kind === 'settings') mountView('settings', { tab });
    }),
    listen(ND_EVENTS.state, handleStateUpdate),
    listen(ND_EVENTS.theme, applyTheme),
    listen(ND_EVENTS.locale, setLocale),
    listen(ND_EVENTS.wifi, handleWifiUpdate),
    listen(ND_EVENTS.dialogInit, handleDialogInit),
    listen(ND_EVENTS.dropHover, handleDropHover),
    listen(ND_EVENTS.drop, ({ x, y, items }) => {
      handleDropHover({ x, y, active: false });
      if (!items.length) return;
      if (active?.kind === 'settings') {
        const path = items.find((v) => /\.windroptheme(?:\.json)?$/i.test(v));
        if (path) void installThemeFile(path, true).then(() => mountView('settings', { tab: 'general' })).catch((e) => window.alert(String(e)));
        return;
      }
      const target = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-drop-device-id]');
      const id = target?.dataset.dropDeviceId;
      void (id ? sendToDevices([id], items) : addStagedFiles(items)).catch((e) => window.alert(String(e)));
    }),
    listen(ND_EVENTS.snapshotRender, renderSnapshot),
  ]);

  const initial = viewFromLocation();
  if (!isTauri()) {
    mountView(initial.view, { tab: initial.tab });
    return;
  }

  const { getCurrentWindow } = await import('@tauri-apps/api/window');
  const label = getCurrentWindow().label;
  const payload = await appReady(label);
  applyTheme(payload.theme);
  setLocale(payload.locale);
  latestState = payload.state;
  latestWifi = payload.wifi ?? null;
  latestDialog = payload.dialog ?? null;

  const targetView = VIEW_KINDS.includes(payload.view) ? payload.view : initial.view;
  const targetTab = payload.tab ?? initial.tab;
  mountView(targetView, { tab: targetTab });
  if (isDialogKind(targetView)) {
    const host = document.querySelector<HTMLElement>('.nd-window');
    if (host) {
      const observer = new ResizeObserver(() => {
        const wrap = host.querySelector<HTMLElement>('.nd-dlg-wrap');
        const height = wrap?.offsetHeight ?? Array.from(host.children).reduce(
          (sum, node) => sum + Math.max(node.scrollHeight, node.getBoundingClientRect().height), 0);
        if (height > 0) void invoke('fit_dialog', { height: Math.ceil(height) });
      });
      const observe = () => {
        observer.disconnect();
        for (const node of host.children) observer.observe(node);
      };
      observe();
      new MutationObserver(observe).observe(host, { childList: true });
    }
  }
}

function defaultAppState(): AppStateDto {
  return {
    model: {
      status: '',
      detail: '',
      looking: true,
      discoveryBeaconUnavailable: false,
      contactsOnly: 0,
      radioOn: true,
      air: 'ready',
      mode: 'concurrent',
      modeChanging: false,
      modeNotice: '',
      radioDeaf: false,
      channel: 149,
      ssid: '',
      update: '',
      updatePreview: false,
      allow: true,
      mtaOn: false,
      localSendOn: false,
      quickShareOn: false,
      huaweiShareOn: false,
      xiaomiOn: false,
      relayOn: false,
      otherProtocolOn: false,
      savedPulseSeq: 0,
    },
    devices: [],
    files: [],
    history: [],
    pluginBars: [],
    pluginPeerMenus: {},
    settings: {
      deviceName: '',
      deviceNameFromPc: null,
      saveFolder: '',
      customSaveFolder: null,
      ask: true,
      autoAcceptMode: 'off',
      mediaFormat: 'compatible',
      autoConvertHeic: true,
      autoCopyReceivedText: false,
      sortFolderLanguage: 'auto',
      sortReceivedFiles: false,
      preserveTimestamps: true,
      alwaysAccept: [],
      recentSenders: [],
      startWithWindows: false,
      discoverable: true,
      language: 'auto',
      serviceId: '',
      checkUpdates: true,
      previewUpdates: false,
      deleteInstallerAfterInstall: true,
      updateLaunch: 'window',
      updateSource: 'auto',
      hubIcon: 'auto',
      trayIcon: 'auto',
      hotkey: true,
      hotkeyKeys: 'Ctrl+Alt+N',
      showTransferSpeed: true,
      dragFloatWindow: true,
      dragFloatDock: 'right',
      dragFloatAnchor: -1,
      dragFloatX: -1,
      dragFloatY: -1,
      dragFloatPinned: false,
      finderLook: false,
      finderLeft: -1,
      finderTop: -1,
      finderWidth: 0,
      finderHeight: 0,
      defaultDevices: [],
      appleIdOn: false,
      appleIdClientInfo: '',
      appleIdUserAgent: '',
      receive: 'everyone',
      deviceView: 'radar',
      accent: '',
      mtaOn: false,
      localSendOn: false,
      quickShareOn: false,
      huaweiShareOn: false,
      xiaomiShareOn: false,
      xiaomiMode: 'account',
      relayOn: false,
      relayRules: [],
      pluginsOff: [],
      clashLink: '',
      storeSources: [],
      mtaRelayKeepLocal: false,
      skipVersion: '',
    },
    modules: {
      managed: false,
      clashAuto: false,
      enabled: [],
      installedViews: ['radar', 'list', 'grid'],
    },
    isElevated: false,
  };
}

void boot().catch((err: unknown) => console.error('[nd] boot failed', err));
