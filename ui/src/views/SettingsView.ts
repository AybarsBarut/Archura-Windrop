// SPDX-License-Identifier: GPL-2.0-only
// The Settings window (SettingsWindow.xaml, 560 px wide): a 40 px title bar,
// the pivot of eight tabs, the page in a scroll area and a 56 px footer with
// Cancel, Save and what the last save said. Edits stay in a draft until Save
// sends them with save_settings_patch (relay rules, default devices and the
// service's tuning switches go along); the plugin, store, theme and identity
// actions apply at once, as in the WPF window.

import { showContextMenu } from '../components/contextMenu';
import { iconSvg } from '../components/icons';
import { currentWindowAction, h, isSnapshot, setText, show, svgEl } from '../lib/dom';
import { f, fileNameFromPath, formatBytes, onLocaleChange, t } from '../lib/i18n';
import {
  appleIdExportLog,
  appleIdImportContactsVcf,
  appleIdSignOut,
  browseSaveFolder,
  checkForUpdates,
  downloadAndInstallUpdate,
  fetchStoreCatalog,
  getPluginSettings,
  getSettingsBundle,
  importThemeDialog,
  installPluginFile,
  installStorePlugin,
  installStoreTheme,
  invoke,
  isTauri,
  mtaBluetoothDiagnostics,
  openThemesFolder,
  openWindow,
  pickFilesToSend,
  removeCustomTheme,
  removePlugin,
  runDiagnosticReport,
  saveMtaDiagnostics,
  savePluginSetting,
  saveSettingsPatch,
  selectManualCard,
  selectQuickMode,
  selectTheme,
  sendToDevices,
  setBuiltinModules,
  setDefaultTargets,
  setPluginPermission,
  setRelayRules,
  togglePluginEnabled,
  updateAllPlugins,
} from '../lib/tauri';
import { onThemeChange } from '../lib/theme';
import type {
  AppStateDto,
  BuiltInModuleDto,
  DefaultTargetDto,
  PluginInfoDto,
  PluginSettingDefDto,
  QuickMode,
  ReleaseDto,
  RelayRuleDto,
  SettingsBundleDto,
  SettingsDto,
  StoreCatalogDto,
  StoreEntryDto,
  ThemeEntryDto,
  ThemeListItemDto,
} from '../types/ipc';
import {
  card,
  checkModeCards,
  closeOnEscape,
  errorText,
  experimentalBadge,
  fillSelect,
  modeCard,
  row,
  rule,
  segments,
  select,
  setEnabled,
  titlebar,
  titleWithBadge,
  toggle,
  tr,
  type SegmentGroup,
} from './common';

// ------------------------------------------------------------------ constants

export const SETTINGS_TABS = ['general', 'network', 'appleid', 'mta', 'plugins', 'store', 'hardware', 'updates'] as const;
export type SettingsPage = (typeof SETTINGS_TABS)[number];

export function isSettingsTab(v: unknown): v is SettingsPage {
  return typeof v === 'string' && (SETTINGS_TABS as readonly string[]).includes(v);
}

const LANGUAGES: readonly (readonly [string, string])[] = [
  ['auto', ''],
  ['zh', '简体中文'],
  ['en', 'English'],
  ['tr', 'Türkçe'],
  ['zh-Hant', '繁體中文'],
  ['fr', 'Français'],
  ['es', 'Español'],
  ['ko', '한국어'],
  ['ja', '日本語'],
  ['ru', 'Русский'],
  ['uk', 'Українська'],
  ['th', 'ไทย'],
  ['ar', 'العربية'],
];

const STORE_CATEGORIES = ['all', 'ui', 'protocol', 'account', 'integration', 'tool'] as const;
const ONLINE_CATEGORIES = [...STORE_CATEGORIES, 'theme'] as const;

/** Modules.Views: at least one device view must stay installed. */
const VIEW_MODULES = ['radar', 'list', 'grid'];
const MODULE_CATEGORY: Record<string, string> = {
  radar: 'ui',
  list: 'ui',
  grid: 'ui',
  finder: 'ui',
  dragfloat: 'ui',
  themes: 'ui',
  mta: 'protocol',
  localsend: 'protocol',
  quickshare: 'protocol',
  huaweishare: 'protocol',
  xiaomi: 'protocol',
  relay: 'protocol',
  appleid: 'account',
  clash: 'integration',
};

const UPDATE_MIRRORS = ['https://gh-proxy.com/', 'https://ghfast.top/'];
const RELEASES_PAGE = 'https://github.com/zhezhu25325/windrop/releases';
const DEFAULT_HOTKEY = 'Win+Shift+D';
const OPTIONAL_PERMISSIONS = new Set(['network', 'clipboard', 'notifications', 'ui-bar', 'ui-menu', 'files-read', 'dialogs']);

/** The built-in themes when the bundle is not there (snapshot harness, first paint). */
const FALLBACK_THEMES: readonly [string, string, string][] = [
  ['colourful', 'Colourful', 'conic-gradient(#FF5F57, #FEBC2E, #28C840, #0A84FF, #BF5AF2, #FF5F57)'],
  ['blue', 'Blue', '#0067C0'],
  ['indigo', 'Indigo', '#4F46E5'],
  ['teal', 'Teal', '#0F8A8A'],
  ['rose', 'Rose', '#D6336C'],
  ['ink', 'Ink', 'linear-gradient(135deg, #111111 0 50%, #F4F1EA 50% 100%)'],
  ['comic', 'Comic', 'radial-gradient(circle at 30% 30%, #FFD400 0 30%, #E4002B 31% 100%)'],
  ['macos', 'macOS', 'linear-gradient(180deg, #0A84FF, #5E5CE6)'],
];

/** Service tuning the WPF window read from the service's last state (A.Service.Last). */
interface ServiceFlags {
  mode: QuickMode;
  keepWindowsMac: boolean;
  quickReleaseOnDemand: boolean;
  idleSeconds: number;
  fastUnlock: boolean;
  coexPlan: boolean;
  highThroughput: boolean;
  dataPlaneAccel: boolean;
  stationWifi6: boolean;
  pinChannel: number;
  supportedOptions: string[] | null;
  card: string;
  manualCard: string;
  manualModel: string;
}

/** Fields newer backends add to the bundle; all optional. */
interface BundleExtras {
  service?: Partial<ServiceFlags>;
  warmStandby?: boolean;
  machineName?: string;
  mtaShortName?: string;
  updateMirrors?: string[];
  appleIdCanSignIn?: boolean;
  appleIdHasLog?: boolean;
  appleIdHasLocalState?: boolean;
  appleIdDefaultUserAgent?: string;
  appleIdSuggestedClientInfo?: string;
  brokenPlugins?: { folder: string; error: string }[];
  recentSenders?: string[];
}

type Loose = Record<string, unknown>;
const str = (o: unknown, k: string, d = ''): string => {
  const v = (o as Loose | null | undefined)?.[k];
  return typeof v === 'string' ? v : d;
};
const num = (o: unknown, k: string): number | null => {
  const v = (o as Loose | null | undefined)?.[k];
  return typeof v === 'number' && Number.isFinite(v) ? v : null;
};

// ------------------------------------------------------------------ relay ends ("protocol\nkey\nname")

const RELAY_PROTOCOLS = new Set(['airdrop', 'mta2', 'localsend', 'xiaomi']);

interface RelayEnd {
  protocol: string;
  key: string;
  name: string;
}

function parseEnd(s: string): RelayEnd | null {
  const p = (s ?? '').split('\n');
  if (p.length !== 3 || !RELAY_PROTOCOLS.has(p[0]!) || !p[1]) return null;
  return { protocol: p[0]!, key: p[1]!, name: p[2] || p[1]! };
}

const serializeEnd = (e: RelayEnd) => `${e.protocol}\n${e.key}\n${e.name}`;

function sameEnd(a: RelayEnd, b: RelayEnd): boolean {
  if (a.protocol !== b.protocol) return false;
  return a.protocol === 'localsend' ? a.key === b.key : a.key.toLowerCase() === b.key.toLowerCase();
}

function relayProtocolOf(protocol: string): string | null {
  const p = protocol.toLowerCase();
  if (p.startsWith('xiaomi')) return 'xiaomi';
  return RELAY_PROTOCOLS.has(p) ? p : null;
}

function protocolLabel(protocol: string): string {
  switch (protocol) {
    case 'mta2':
      return t('mta.tag');
    case 'localsend':
      return 'LocalSend';
    case 'xiaomi':
      return t('mx.tag');
    default:
      return 'AirDrop';
  }
}

const endLabel = (e: RelayEnd) => `${e.name} · ${protocolLabel(e.protocol)}`;

/** Hotkey.Show: "Win + Shift + D", digits without their "D". */
export function showHotkey(combo: string): string {
  return combo
    .split('+')
    .map((p) => p.trim())
    .filter(Boolean)
    .map((p) => (p.length === 2 && p[0] === 'D' && /\d/.test(p[1]!) ? p[1]! : p))
    .join(' + ');
}

/** Hotkey.FromKeys for a DOM key event: null while only modifiers are down or none is. */
function comboFromEvent(ev: KeyboardEvent): string | null {
  const code = ev.code;
  if (/^(Control|Alt|Shift|Meta|OS)(Left|Right)?$/.test(code) || !code) return null;
  let key: string;
  if (/^Key[A-Z]$/.test(code)) key = code.slice(3);
  else if (/^Digit\d$/.test(code)) key = `D${code.slice(5)}`;
  else if (/^Numpad\d$/.test(code)) key = `NumPad${code.slice(6)}`;
  else if (/^F\d{1,2}$/.test(code)) key = code;
  else if (code.startsWith('Arrow')) key = code.slice(5);
  else
    key =
      {
        Space: 'Space',
        Enter: 'Return',
        Tab: 'Tab',
        Backspace: 'Back',
        Insert: 'Insert',
        Delete: 'Delete',
        Home: 'Home',
        End: 'End',
        PageUp: 'PageUp',
        PageDown: 'Next',
        Backquote: 'OemTilde',
        Minus: 'OemMinus',
        Equal: 'OemPlus',
        Comma: 'OemComma',
        Period: 'OemPeriod',
        Slash: 'OemQuestion',
        Semicolon: 'OemSemicolon',
        Quote: 'OemQuotes',
        BracketLeft: 'OemOpenBrackets',
        BracketRight: 'OemCloseBrackets',
        Backslash: 'OemPipe',
        PrintScreen: 'PrintScreen',
        Pause: 'Pause',
      }[code] ?? '';
  if (!key) return null;
  const parts: string[] = [];
  if (ev.ctrlKey) parts.push('Ctrl');
  if (ev.altKey) parts.push('Alt');
  if (ev.shiftKey) parts.push('Shift');
  if (ev.metaKey) parts.push('Win');
  if (!parts.length) return null;
  parts.push(key);
  return parts.join('+');
}

/** "1.2.10" vs "1.2.9" → 1. */
function compareVersions(a: string, b: string): number {
  const pa = a.replace(/^v/i, '').split(/[.+-]/);
  const pb = b.replace(/^v/i, '').split(/[.+-]/);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const x = Number(pa[i] ?? 0);
    const y = Number(pb[i] ?? 0);
    if (Number.isNaN(x) || Number.isNaN(y)) {
      const c = (pa[i] ?? '').localeCompare(pb[i] ?? '');
      if (c) return c;
      continue;
    }
    if (x !== y) return x < y ? -1 : 1;
  }
  return 0;
}

/** A bundle from the app state alone (snapshot harness, or before get_settings_bundle answers). */
export function fallbackBundle(state: AppStateDto): SettingsBundleDto {
  const themes: ThemeListItemDto[] = [
    {
      id: '',
      name: 'System',
      description: '',
      kind: 'accent',
      order: 0,
      isBuiltIn: true,
      baseSkin: 'fluent',
      mode: 'auto',
      author: '',
      version: '',
      swatch: { type: 'solid', color: '#0067C0' },
      swatchCss: 'var(--nd-accent)',
    },
    ...FALLBACK_THEMES.map(
      ([id, name, css], i): ThemeListItemDto => ({
        id,
        name,
        description: '',
        kind: i < 6 ? 'accent' : 'theme',
        order: i + 1,
        isBuiltIn: true,
        baseSkin: id === 'ink' || id === 'comic' ? 'framed' : 'fluent',
        mode: 'auto',
        author: '',
        version: '',
        swatch: { type: 'solid', color: '#0067C0' },
        swatchCss: css,
      }),
    ),
  ];
  const all = ['radar', 'list', 'grid', 'finder', 'dragfloat', 'themes', 'mta', 'localsend', 'quickshare', 'huaweishare', 'xiaomi', 'relay', 'clash'];
  const enabled = state.modules?.enabled ?? [];
  return {
    settings: state.settings,
    themes,
    plugins: [],
    builtInModules: all.map((id) => ({
      id,
      name: id,
      description: '',
      enabled: !state.modules?.managed || enabled.includes(id),
      installed: !state.modules?.managed || enabled.includes(id),
      experimental: false,
    })),
    relayRules: state.settings.relayRules ?? [],
    defaultTargets: [],
    hardwareCards: [],
    hardwareModels: [],
    appleIdentity: { signedIn: false, email: '', name: '', contactsCount: 0, validationRecordExpires: null },
    xiaomiAccount: { signedIn: false, userId: '', nickname: '', avatarUrl: null },
    version: '',
    platform: 'Windows 10 / 11 x64',
    hotkeyDisplay: state.settings.hotkeyKeys || DEFAULT_HOTKEY,
  };
}

function serviceFrom(bundle: SettingsBundleDto, state: AppStateDto): ServiceFlags {
  const s = (bundle as SettingsBundleDto & BundleExtras).service ?? {};
  const mode = (s.mode || state.model.mode || 'concurrent') as QuickMode;
  return {
    mode,
    keepWindowsMac: s.keepWindowsMac ?? true,
    quickReleaseOnDemand: s.quickReleaseOnDemand ?? false,
    idleSeconds: s.idleSeconds ?? 90,
    fastUnlock: s.fastUnlock ?? false,
    coexPlan: s.coexPlan ?? false,
    highThroughput: s.highThroughput ?? false,
    dataPlaneAccel: s.dataPlaneAccel ?? false,
    stationWifi6: s.stationWifi6 ?? false,
    pinChannel: s.pinChannel ?? 0,
    supportedOptions: s.supportedOptions ?? null,
    card: s.card ?? '',
    manualCard: s.manualCard ?? '',
    manualModel: s.manualModel ?? '',
  };
}

// ------------------------------------------------------------------ the view

export interface SettingsViewOptions {
  tab?: string | null;
  bundle?: SettingsBundleDto | null;
  /** Snapshot extras: `dropHover` lights the theme drop zone (settings-general-drag). */
  extra?: Record<string, unknown> | null;
}

export class SettingsView {
  readonly el: HTMLDivElement;
  private state: AppStateDto;
  private bundle: SettingsBundleDto;
  private draft: SettingsDto;
  private saved: SettingsDto;
  private svc: ServiceFlags;
  private svcSaved: ServiceFlags;
  private warmStandby: boolean;
  private tab: SettingsPage;
  private readonly extra: Record<string, unknown>;

  private readonly titleText: HTMLSpanElement;
  private readonly pivot: HTMLDivElement;
  private readonly pivots = new Map<SettingsPage, HTMLButtonElement>();
  private readonly pageHost: HTMLDivElement;
  private readonly scroller: HTMLDivElement;
  private readonly savedText: HTMLDivElement;
  private readonly cancelButton: HTMLButtonElement;
  private readonly saveButton: HTMLButtonElement;
  private savedTimer = 0;

  // edit state
  private trusted: string[];
  private defaultTargets: DefaultTargetDto[];
  private relayRules: { from: RelayEnd; to: RelayEnd }[];
  private hotkeyKeys: string;
  private recording = false;
  private modeEdited = false;
  private dockEdited = false;
  private relayStatus = '';
  private themeHint: { text: string; tone: '' | 'success' | 'error' } = { text: '', tone: '' };
  private mtaDiagStatus = '';
  private xiaomiSendHint: { text: string; tone: '' | 'warn' | 'error' } | null = null;
  private cardError = '';
  private updateStatus: { text: string; warn: boolean; progress: number | null; releases: string | null } | null = null;
  private checking = false;

  // plugins & store
  private storeCategory = 'all';
  private onlineCategory = 'all';
  private storeWant: Set<string> | null = null;
  private storeBusy = false;
  private pluginStatus = '';
  private onlineStatus = '';
  private catalog: StoreCatalogDto | null = null;
  private onlineLoading = false;
  private pluginValues = new Map<string, Record<string, string>>();
  private sourceInput = '';

  // live refs refreshed without a page rebuild
  private defaultAddBox: HTMLSelectElement | null = null;
  private defaultAddButton: HTMLButtonElement | null = null;
  private relayFrom: HTMLSelectElement | null = null;
  private relayTo: HTMLSelectElement | null = null;
  private themeCard: HTMLDivElement | null = null;

  private readonly cleanups: (() => void)[] = [];
  private gone = false;

  constructor(state: AppStateDto, opts: SettingsViewOptions = {}) {
    this.state = state;
    this.extra = opts.extra ?? {};
    this.bundle = opts.bundle ?? fallbackBundle(state);
    this.saved = structuredClone(this.bundle.settings ?? state.settings);
    this.draft = structuredClone(this.saved);
    this.svc = serviceFrom(this.bundle, state);
    this.svcSaved = { ...this.svc };
    this.warmStandby = this.readWarmStandby();
    this.trusted = [...(this.draft.alwaysAccept ?? [])];
    this.defaultTargets = [...(this.bundle.defaultTargets ?? [])];
    this.relayRules = this.loadRules(this.bundle.relayRules ?? this.draft.relayRules ?? []);
    this.hotkeyKeys = this.draft.hotkeyKeys || DEFAULT_HOTKEY;
    this.tab = isSettingsTab(opts.tab) ? opts.tab : 'general';
    if (!this.tabVisible(this.tab)) this.tab = 'general';

    this.el = h('div.nd-window');
    const view = h('div.nd-view', { 'data-view': 'settings' });
    this.el.append(view);

    const bar = titlebar({ icon: 'settings', title: t('set.heading'), macLights: true, onClose: () => this.close() });
    this.titleText = bar.titleText;

    this.pivot = h('div.nd-pivot-bar', { role: 'tablist' });
    for (const tab of SETTINGS_TABS) {
      const b = h('button.nd-pivot', { type: 'button', role: 'tab', 'data-tab': tab });
      b.addEventListener('click', () => this.selectTab(tab));
      this.pivots.set(tab, b);
      this.pivot.append(b);
    }

    this.pageHost = h('div.nd-settings-page');
    this.scroller = h('div.nd-view-scroll.nd-settings-pages', null, this.pageHost);

    this.savedText = h('div.nd-saved-text', { role: 'status' });
    this.cancelButton = h('button.nd-btn', { type: 'button' });
    this.cancelButton.addEventListener('click', () => this.close());
    this.saveButton = h('button.nd-btn-primary', { type: 'button' });
    this.saveButton.addEventListener('click', () => void this.save());
    const footer = h(
      'footer.nd-view-footer.nd-settings-footer',
      null,
      this.savedText,
      h('div.nd-row.nd-gap-8.nd-none', null, this.cancelButton, this.saveButton),
    );

    view.append(bar.el, this.pivot, this.scroller, footer);

    this.cleanups.push(
      onLocaleChange(() => this.render()),
      onThemeChange(() => this.render()),
      closeOnEscape(() => {
        if (!this.recording) this.close();
      }),
    );
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key !== 'Enter' || ev.defaultPrevented || this.recording) return;
      const tgt = ev.target as HTMLElement | null;
      if (tgt?.closest('textarea, button, select, .nd-context-menu')) return;
      if (tgt?.closest('input[data-enter]')) return;
      ev.preventDefault();
      void this.save(); // IsDefault
    };
    document.addEventListener('keydown', onKey);
    this.cleanups.push(() => document.removeEventListener('keydown', onKey));

    this.render();
    if (!opts.bundle) void this.loadBundle();
  }

  // ---------------------------------------------------------------- public

  update(state: AppStateDto): void {
    this.state = state;
    if (!this.dirty()) {
      // Nothing edited: follow outside changes (tray, AirDrop mark, another window).
      this.saved = structuredClone(state.settings);
      this.draft = structuredClone(state.settings);
      this.trusted = [...(this.draft.alwaysAccept ?? [])];
      this.hotkeyKeys = this.draft.hotkeyKeys || DEFAULT_HOTKEY;
    }
    this.fillDefaultChoices();
    this.fillRelayChoices();
    this.pivotsVisible();
  }

  selectTab(tab: string): void {
    if (!isSettingsTab(tab) || !this.tabVisible(tab)) return;
    this.tab = tab;
    this.renderPage();
    this.scroller.scrollTop = 0;
  }

  /** nd://drop-hover over the theme card (a single .windroptheme). */
  setThemeDropHover(on: boolean): void {
    this.themeCard?.classList.toggle('is-drop-hot', on);
  }

  destroy(): void {
    this.gone = true;
    window.clearTimeout(this.savedTimer);
    for (const c of this.cleanups) c();
    this.el.remove();
  }

  // ---------------------------------------------------------------- frame

  private async loadBundle(): Promise<void> {
    if (!isTauri()) return;
    try {
      const b = await getSettingsBundle();
      if (this.gone) return;
      this.bundle = b;
      this.saved = structuredClone(b.settings);
      this.draft = structuredClone(b.settings);
      this.svc = serviceFrom(b, this.state);
      this.svcSaved = { ...this.svc };
      this.warmStandby = this.readWarmStandby();
      this.trusted = [...(this.draft.alwaysAccept ?? [])];
      this.defaultTargets = [...(b.defaultTargets ?? [])];
      this.relayRules = this.loadRules(b.relayRules ?? []);
      this.hotkeyKeys = this.draft.hotkeyKeys || DEFAULT_HOTKEY;
      this.storeWant = null;
      if (!this.tabVisible(this.tab)) this.tab = 'general';
      this.render();
    } catch (err) {
      console.warn('[nd] get_settings_bundle failed', err);
    }
  }

  private readWarmStandby(): boolean {
    const fromSettings = (this.draft as unknown as Loose).warmStandby;
    if (typeof fromSettings === 'boolean') return fromSettings;
    return (this.bundle as SettingsBundleDto & BundleExtras).warmStandby ?? false;
  }

  private extras(): BundleExtras {
    return this.bundle as SettingsBundleDto & BundleExtras;
  }

  private has(module: string): boolean {
    const m = this.state.modules;
    if (!m || !m.managed) return true;
    return (m.enabled ?? []).includes(module);
  }

  private tabVisible(tab: SettingsPage): boolean {
    if (tab !== 'mta') return true;
    return ['mta', 'localsend', 'quickshare', 'huaweishare', 'xiaomi', 'relay'].some((m) => this.has(m)) ||
      this.bundle.plugins.some((p) => str(p, 'category') === 'protocol');
  }

  private pivotsVisible(): void {
    for (const [tab, b] of this.pivots) show(b, this.tabVisible(tab));
  }

  private render(): void {
    setText(this.titleText, t('set.heading'));
    for (const [tab, b] of this.pivots) {
      const label = t(`set.tab.${tab}`);
      setText(b, label);
      b.dataset.label = label;
    }
    this.pivotsVisible();
    setText(this.cancelButton, t('set.cancel'));
    setText(this.saveButton, t('set.save'));
    this.renderPage();
  }

  private renderPage(): void {
    for (const [tab, b] of this.pivots) {
      const on = tab === this.tab;
      b.classList.toggle('is-checked', on);
      b.setAttribute('aria-selected', String(on));
    }
    this.defaultAddBox = this.defaultAddButton = this.relayFrom = this.relayTo = null;
    this.themeCard = null;
    const build: Record<SettingsPage, () => HTMLElement[]> = {
      general: () => this.pageGeneral(),
      network: () => this.pageNetwork(),
      appleid: () => this.pageAppleId(),
      mta: () => this.pageMta(),
      plugins: () => this.pagePlugins(),
      store: () => this.pageStore(),
      hardware: () => this.pageHardware(),
      updates: () => this.pageUpdates(),
    };
    this.pageHost.dataset.page = this.tab;
    this.pageHost.replaceChildren(...build[this.tab]());
  }

  private close(): void {
    void currentWindowAction('close');
  }

  private say(text: string, tone: '' | 'warn' | 'error' = '', ms = 2000): void {
    setText(this.savedText, text);
    this.savedText.classList.toggle('is-warn', tone === 'warn');
    this.savedText.classList.toggle('is-error', tone === 'error');
    window.clearTimeout(this.savedTimer);
    if (text && ms > 0 && !isSnapshot()) this.savedTimer = window.setTimeout(() => this.say(''), ms);
  }

  private dirty(): boolean {
    return (
      JSON.stringify(this.patch()) !== JSON.stringify(this.patchOf(this.saved)) ||
      JSON.stringify(this.svc) !== JSON.stringify(this.svcSaved) ||
      this.modeEdited
    );
  }

  // ---------------------------------------------------------------- general

  private pageGeneral(): HTMLElement[] {
    const d = this.draft;
    const out: HTMLElement[] = [];

    // Elevated: Windows refuses Explorer drags (UIPI).
    if (this.state.isElevated) {
      const warn = svgEl(iconSvg('warning', 14));
      warn.classList.add('nd-set-warn', 'nd-none');
      out.push(card(h('div.nd-row.nd-gap-8.nd-start', null, warn, h('div.nd-sub12.nd-wrap', null, t('set.adminDrag')))));
    }

    // Device name.
    const name = h('input.nd-input', { type: 'text', maxlength: 40, value: d.deviceName, 'aria-label': t('set.name') });
    name.value = d.deviceName;
    name.addEventListener('input', () => (d.deviceName = name.value));
    out.push(card(h('div.nd-t13s', null, t('set.name')), h('div.nd-sub12', { style: 'margin:2px 0 8px' }, t('set.nameHint')), name));

    // Save folder.
    const folderText = h('div.nd-ellipsis.nd-text-2', { style: 'font-size:12px;margin-top:2px' }, d.customSaveFolder || d.saveFolder);
    folderText.title = d.customSaveFolder || d.saveFolder;
    const change = h('button.nd-btn', { type: 'button' }, t('main.change'));
    change.addEventListener('click', async () => {
      try {
        const folder = await browseSaveFolder();
        if (!folder) return;
        d.customSaveFolder = folder;
        setText(folderText, folder);
        folderText.title = folder;
      } catch {
        /* cancelled, or outside Tauri */
      }
    });
    out.push(card(row(t('set.folder'), folderText, change, { strong: true })));

    // Sort received files (#498) and the language of the sort folders.
    const sortCard = card(
      row(
        t('set.sortFolderLanguage'),
        null,
        select(
          LANGUAGES.map(([code, label]) => [code, code === 'auto' ? t('set.followApp') : label] as const),
          d.sortFolderLanguage || 'auto',
          (v) => (d.sortFolderLanguage = v),
        ),
        { strong: true },
      ),
    );
    show(sortCard, d.sortReceivedFiles);
    out.push(
      card(
        row(
          t('set.sortReceivedFiles'),
          null,
          toggle(d.sortReceivedFiles, (on) => {
            d.sortReceivedFiles = on;
            show(sortCard, on);
          }, t('set.sortReceivedFiles')),
          { strong: true },
        ),
      ),
      sortCard,
    );

    // App language.
    out.push(
      card(
        row(
          t('set.language'),
          null,
          select(
            LANGUAGES.map(([code, label]) => [code, code === 'auto' ? t('lang.auto') : label] as const),
            d.language || 'auto',
            (v) => (d.language = v),
          ),
          { strong: true },
        ),
      ),
    );

    // Theme & accent.
    if (this.has('themes')) out.push(this.themeCardEl());

    // Hub icon and tray icon.
    out.push(
      card(
        row(
          t('set.hubIcon'),
          null,
          segments(
            [
              ['auto', t('set.hubIcon.auto')],
              ['desktop', t('set.hubIcon.desktop')],
              ['laptop', t('set.hubIcon.laptop')],
            ],
            (['auto', 'desktop', 'laptop'].includes(d.hubIcon) ? d.hubIcon : 'auto') as 'auto' | 'desktop' | 'laptop',
            (v) => (d.hubIcon = v),
          ).el,
          { strong: true },
        ),
      ),
      card(
        row(
          t('set.trayIcon'),
          t('set.trayIconHint'),
          segments(
            [
              ['colour', t('set.trayIcon.colour')],
              ['mono', t('set.trayIcon.mono')],
            ],
            d.trayIcon === 'mono' ? 'mono' : 'colour',
            (v) => (d.trayIcon = v),
          ).el,
          { strong: true },
        ),
      ),
    );

    // Startup, shortcut, speed, floating window, Finder look, warm standby.
    const hotkeyText = h('span.nd-set-mono');
    const recorder = h('button.nd-btn.nd-hotkey-button', { type: 'button', title: t('set.hotkeyRecordTip') }, hotkeyText);
    const showKeys = () => {
      setText(hotkeyText, this.recording ? t('set.hotkeyPress') : showHotkey(this.hotkeyKeys));
      recorder.classList.toggle('is-recording', this.recording);
    };
    recorder.addEventListener('click', () => {
      this.recording = !this.recording;
      showKeys();
    });
    recorder.addEventListener('keydown', (ev) => {
      if (!this.recording) return;
      ev.preventDefault();
      ev.stopPropagation();
      if (ev.key === 'Escape') {
        this.recording = false;
        showKeys();
        return;
      }
      const combo = comboFromEvent(ev);
      if (!combo) return;
      this.hotkeyKeys = combo;
      this.recording = false;
      showKeys();
    });
    recorder.addEventListener('blur', () => {
      if (!this.recording) return;
      this.recording = false;
      showKeys();
    });
    const reset = h('button.nd-btn-quiet', { type: 'button', style: 'padding:2px 6px;margin-left:4px' }, t('set.hotkeyReset'));
    reset.addEventListener('click', () => {
      this.recording = false;
      this.hotkeyKeys = DEFAULT_HOTKEY;
      showKeys();
    });
    showKeys();
    const hotkeyTitle = h(
      'div.nd-text',
      null,
      h('div.nd-row.nd-wrap-row', { style: 'align-items:center' }, h('span.nd-set-label', null, t('set.hotkey')), recorder, reset),
      h('div.nd-sub12', { style: 'margin-top:2px' }, t('set.hotkeyHint')),
    );

    const dockRow = row(
      t('set.dragFloatDock'),
      t('set.dragFloatDockHint'),
      segments(
        [
          ['right', t('set.dragFloatDock.right')],
          ['left', t('set.dragFloatDock.left')],
          ['top', t('set.dragFloatDock.top')],
          ['bottom', t('set.dragFloatDock.bottom')],
        ],
        (['left', 'top', 'bottom'].includes(d.dragFloatDock) ? d.dragFloatDock : 'right') as 'right' | 'left' | 'top' | 'bottom',
        (v) => {
          d.dragFloatDock = v;
          this.dockEdited = true;
        },
      ).el,
      { small: true },
    );
    dockRow.style.marginTop = '10px';
    setEnabled(dockRow, d.dragFloatWindow, 0.45);

    const behaviour: (HTMLElement | null)[] = [
      row(t('set.startup'), null, toggle(d.startWithWindows, (on) => (d.startWithWindows = on), t('set.startup'))),
      rule(),
      h('div.nd-set-row', null, h('div.nd-set-text', null, hotkeyTitle), h('div.nd-set-control', null, toggle(d.hotkey, (on) => (d.hotkey = on), t('set.hotkey')))),
      rule(),
      row(t('set.showSpeed'), t('set.showSpeedHint'), toggle(d.showTransferSpeed, (on) => (d.showTransferSpeed = on), t('set.showSpeed'))),
    ];
    if (this.has('dragfloat')) {
      behaviour.push(
        rule(),
        row(
          t('set.dragFloat'),
          t('set.dragFloatHint'),
          toggle(d.dragFloatWindow, (on) => {
            d.dragFloatWindow = on;
            setEnabled(dockRow, on, 0.45);
          }, t('set.dragFloat')),
        ),
        dockRow,
      );
    }
    if (this.has('finder')) {
      behaviour.push(rule(), row(t('set.finderLook'), t('set.finderLookHint'), toggle(d.finderLook, (on) => (d.finderLook = on), t('set.finderLook'))));
    }
    behaviour.push(
      rule(),
      row(
        tr('set.warmStandby', 'Keep the panel warm in the background'),
        tr(
          'set.warmStandbyHint',
          'The panel stays loaded in the background so it opens instantly, instead of being released 30–60 seconds after it closes. Uses a little more memory.',
        ),
        toggle(this.warmStandby, (on) => (this.warmStandby = on), tr('set.warmStandby', 'Warm standby')),
      ),
    );
    out.push(card(...behaviour));

    out.push(this.defaultDevicesCard());
    return out;
  }

  private themeCardEl(): HTMLDivElement {
    const d = this.draft;
    const themes = [...(this.bundle.themes ?? [])].sort((a, b) => a.order - b.order);
    const chosen = themes.find((x) => x.id.toLowerCase() === (d.accent ?? '').toLowerCase())?.id ?? '';
    const panel = h('div.nd-accent-panel', { role: 'radiogroup' });
    const remove = h('button.nd-btn', { type: 'button', style: 'padding:4px 8px' }, t('set.themeRemove'));
    const swatches: { id: string; el: HTMLElement }[] = [];
    let systemSeg: SegmentGroup<'system'> | null = null;
    const pick = (id: string) => {
      d.accent = id;
      for (const s of swatches) {
        s.el.classList.toggle('is-checked', s.id === id);
        s.el.setAttribute('aria-checked', String(s.id === id));
      }
      systemSeg?.el.querySelector('.nd-segment')?.classList.toggle('is-checked', id === '');
      const sel = themes.find((x) => x.id === id);
      show(remove, !!sel && !sel.isBuiltIn);
    };

    for (const theme of themes) {
      if (theme.id === '') {
        systemSeg = segments([['system', t('set.accent.system')]], 'system', () => pick(''));
        panel.append(systemSeg.el);
        continue;
      }
      let tip = theme.name;
      if (theme.description) tip += ` · ${theme.description}`;
      if (!theme.isBuiltIn && theme.author) tip += ` (${theme.author})`;
      const sw = h('button.nd-swatch', { type: 'button', role: 'radio', title: tip, 'aria-label': theme.name, 'data-theme-id': theme.id });
      sw.style.setProperty('--swatch', theme.swatchCss || 'var(--nd-accent)');
      if (theme.id === 'colourful') sw.classList.add('is-colourful');
      sw.addEventListener('click', () => pick(theme.id));
      if (!theme.isBuiltIn) {
        sw.addEventListener('contextmenu', (ev) => {
          ev.preventDefault();
          showContextMenu([{ label: t('set.themeRemove'), danger: true, onClick: () => void this.removeTheme(theme) }], { x: ev.clientX, y: ev.clientY });
        });
      }
      swatches.push({ id: theme.id, el: sw });
      panel.append(sw);
    }
    remove.addEventListener('click', () => {
      const sel = themes.find((x) => x.id === d.accent);
      if (sel && !sel.isBuiltIn) void this.removeTheme(sel);
    });

    const imp = h('button.nd-btn', { type: 'button', style: 'padding:4px 8px' }, t('set.themeImport'));
    imp.addEventListener('click', () => void importThemeDialog());
    const folder = h('button.nd-btn-quiet', { type: 'button', style: 'padding:4px 6px' }, t('set.themeFolder'));
    folder.addEventListener('click', () => void openThemesFolder());
    const hint = h('div.nd-dim11.nd-wrap', null, this.themeHint.text || t('set.themeDropHint'));
    if (this.themeHint.tone === 'success') hint.classList.add('nd-set-success');
    if (this.themeHint.tone === 'error') hint.classList.add('nd-set-error');

    const c = card(
      h(
        'div.nd-set-row',
        null,
        h('div.nd-set-text', null, h('div.nd-t13s', null, t('set.accent')), h('div.nd-sub12.nd-wrap', null, t('set.accentHint'))),
        panel,
      ),
      rule(),
      h('div.nd-set-row', null, h('div.nd-set-text', null, hint), h('div.nd-set-control', null, remove, imp, folder)),
    );
    c.dataset.dropZone = 'theme';
    this.themeCard = c;
    pick(chosen);
    if (this.extra.dropHover === true || this.extra.themeDrop === true) c.classList.add('is-drop-hot');
    return c;
  }

  private async removeTheme(theme: ThemeListItemDto): Promise<void> {
    if (!window.confirm(f('set.themeRemoveAsk', theme.name))) return;
    try {
      await removeCustomTheme(theme.id);
      this.bundle.themes = this.bundle.themes.filter((x) => x.id !== theme.id);
      if (this.draft.accent === theme.id) this.draft.accent = '';
      this.themeHint = { text: f('set.themeRemoved', theme.name), tone: '' };
    } catch (err) {
      this.themeHint = { text: errorText(err), tone: 'error' };
    }
    this.renderPage();
  }

  // ---- default send devices

  private defaultDevicesCard(): HTMLDivElement {
    const clear = h('button.nd-btn-quiet', { type: 'button', style: 'padding:3px 8px;font-size:11px' }, t('def.clearAll'));
    clear.addEventListener('click', () => {
      this.defaultTargets = [];
      this.renderPage();
    });
    show(clear, this.defaultTargets.length > 0);

    this.defaultAddBox = h('select.nd-select');
    this.defaultAddButton = h('button.nd-btn', { type: 'button', style: 'padding:5px 12px' }, t('def.add'));
    this.defaultAddButton.addEventListener('click', () => {
      const id = this.defaultAddBox?.value;
      const d = this.state.devices.find((x) => x.id === id && !x.forAsk);
      if (!d) return;
      this.defaultTargets.push({ id: d.id, name: d.name, protocol: d.protocol, present: true });
      this.renderPage();
    });
    this.fillDefaultChoices();

    const list = h('div');
    for (const target of this.defaultTargets) {
      const remove = h('button.nd-btn-quiet', { type: 'button', style: 'padding:3px 8px;font-size:11px' }, t('def.remove'));
      remove.addEventListener('click', () => {
        this.defaultTargets = this.defaultTargets.filter((x) => x !== target);
        this.renderPage();
      });
      const star = svgEl(iconSvg('star', 12));
      star.classList.add('nd-default-star');
      const info = h('div.nd-grow', { style: 'min-width:0' }, h('div.nd-default-name', null, `${target.name} · ${this.targetProtocolLabel(target.protocol)}`));
      const blocked = this.protocolBlocked(target);
      if (blocked) info.append(h('div.nd-dim11.nd-wrap.nd-set-warn', { style: 'margin-top:2px' }, blocked));
      list.append(h('div.nd-card.nd-default-card', null, star, info, remove));
    }
    if (!this.defaultTargets.length) list.append(h('div.nd-dim11.nd-wrap', null, t('def.empty')));

    return card(
      h('div.nd-set-row', null, h('div.nd-set-text', null, h('div.nd-t13s', null, t('set.defaultDevices'))), clear),
      h('div.nd-sub12.nd-wrap', { style: 'margin:3px 0 10px' }, t('set.defaultDevicesHint')),
      h('div.nd-set-fill', { style: 'margin-bottom:10px' }, this.defaultAddBox, this.defaultAddButton),
      list,
    );
  }

  private targetProtocolLabel(protocol: string): string {
    const p = protocol.toLowerCase();
    if (p.startsWith('mta')) return t('mta.tag');
    if (p === 'localsend') return 'LocalSend';
    if (p.startsWith('xiaomi')) return t('mx.tag');
    if (p.startsWith('quickshare')) return 'Quick Share';
    if (p.startsWith('huawei')) return 'Huawei Share';
    return 'AirDrop';
  }

  /** DefaultDevices.ProtocolBlockedReason against the switches on this page now. */
  private protocolBlocked(target: DefaultTargetDto): string {
    const d = this.draft;
    const p = target.protocol.toLowerCase();
    const off =
      (p.startsWith('mta') && !d.mtaOn) ||
      (p === 'localsend' && !d.localSendOn) ||
      (p.startsWith('quickshare') && !d.quickShareOn) ||
      (p.startsWith('huawei') && !d.huaweiShareOn) ||
      (p.startsWith('xiaomi') && !d.xiaomiShareOn);
    return off ? f('def.protoOff', target.name, this.targetProtocolLabel(target.protocol)) : '';
  }

  private fillDefaultChoices(): void {
    const box = this.defaultAddBox;
    const btn = this.defaultAddButton;
    if (!box || !btn) return;
    const keep = box.value;
    const seen = new Set<string>();
    const candidates = this.state.devices.filter((d) => {
      if (d.forAsk || !d.id || seen.has(d.id)) return false;
      if (this.defaultTargets.some((x) => x.id === d.id)) return false;
      seen.add(d.id);
      return true;
    });
    if (candidates.length) {
      fillSelect(box, candidates.map((d) => [d.id, `${d.name} · ${d.protocolLabel || this.targetProtocolLabel(d.protocol)}`] as const), keep);
      box.disabled = false;
      btn.disabled = false;
    } else {
      fillSelect(box, [['', t('def.noNearby')]], '');
      box.disabled = true;
      btn.disabled = true;
    }
  }

  // ---------------------------------------------------------------- network

  private pageNetwork(): HTMLElement[] {
    const d = this.draft;
    const svc = this.svc;

    const modes: [QuickMode, string, string][] = [
      ['concurrent', t('mode.concurrent'), t('mode.concurrent.hint')],
      ['dedicated', t('mode.dedicated'), t('mode.dedicated.hint')],
      ['ondemand', t('mode.ondemand'), t('mode.ondemand.hint')],
      ['off', t('mode.off'), t('mode.off.hint')],
    ];
    const cards: HTMLButtonElement[] = [];
    for (const [key, title, hint] of modes) {
      const c = modeCard(title, hint, svc.mode === key, () => {
        svc.mode = key;
        this.modeEdited = true;
        checkModeCards(cards, c);
      });
      cards.push(c);
    }
    const idle = svc.idleSeconds <= 15 ? '15' : svc.idleSeconds <= 30 ? '30' : svc.idleSeconds <= 60 ? '60' : '90';

    const out: HTMLElement[] = [
      card(
        h('div.nd-t13s', { style: 'margin-bottom:2px' }, t('set.network')),
        ...cards,
        rule(),
        row(t('set.keepMac'), t('set.keepMac.short'), toggle(svc.keepWindowsMac, (on) => (svc.keepWindowsMac = on), t('set.keepMac'))),
        rule(),
        row(t('set.quickRelease'), t('set.quickRelease.short'), toggle(svc.quickReleaseOnDemand, (on) => (svc.quickReleaseOnDemand = on), t('set.quickRelease'))),
        rule(),
        row(
          t('set.idleTimeout'),
          t('set.idleTimeout.short'),
          segments(
            [
              ['15', '15s'],
              ['30', '30s'],
              ['60', '60s'],
              ['90', '90s'],
            ],
            idle,
            (v) => (svc.idleSeconds = Number(v)),
          ).el,
        ),
      ),
      card(
        row(
          t('set.autoAccept'),
          null,
          segments(
            [
              ['off', t('set.autoAccept.off')],
              ['contacts', t('set.autoAccept.contacts')],
              ['everyone', t('set.autoAccept.everyone')],
            ],
            d.autoAcceptMode,
            (v) => (d.autoAcceptMode = v),
          ).el,
          { strong: true },
        ),
        h('div.nd-sub12', { style: 'margin-top:6px' }, t('set.autoAcceptHint')),
      ),
      card(
        h('div.nd-t13s', { style: 'margin-bottom:10px' }, t('set.mediaTitle')),
        row(
          t('set.mediaFormat'),
          t('set.mediaFormatHint'),
          segments(
            [
              ['compatible', t('set.media.compatible')],
              ['original', t('set.media.original')],
            ],
            d.mediaFormat === 'original' ? 'original' : 'compatible',
            (v) => (d.mediaFormat = v),
          ).el,
        ),
        rule(),
        row(t('set.autoHeic'), t('set.autoHeicHint'), toggle(d.autoConvertHeic, (on) => (d.autoConvertHeic = on), t('set.autoHeic'))),
        rule(),
        row(t('set.autoCopyText'), t('set.autoCopyTextHint'), toggle(d.autoCopyReceivedText, (on) => (d.autoCopyReceivedText = on), t('set.autoCopyText'))),
        rule(),
        row(t('set.preserveTimestamps'), t('set.preserveTimestampsHint'), toggle(d.preserveTimestamps, (on) => (d.preserveTimestamps = on), t('set.preserveTimestamps'))),
      ),
    ];

    // Always accept from (#45: the list can grow from recent senders).
    const add = h('button.nd-btn', { type: 'button', style: 'padding:4px 10px' }, t('set.trustedAdd'));
    add.addEventListener('click', () => {
      const recent = (d.recentSenders ?? this.extras().recentSenders ?? []).filter((k) => !this.trusted.includes(k));
      showContextMenu(
        recent.length
          ? recent.map((key) => ({
              label: key.replace(/\|/g, ' · '),
              onClick: () => {
                this.trusted.push(key);
                this.renderPage();
              },
            }))
          : [{ label: t('set.trustedAddNone'), enabled: false, onClick: () => undefined }],
        add,
      );
    });
    const list = h('div.nd-set-list');
    for (const key of this.trusted) {
      const remove = h('button.nd-btn', { type: 'button', style: 'padding:4px 10px' }, t('set.remove'));
      remove.addEventListener('click', () => {
        this.trusted = this.trusted.filter((x) => x !== key);
        this.renderPage();
      });
      list.append(h('div.nd-set-list-row', null, h('span.nd-set-list-text', { title: key }, key.replace(/\|/g, ' · ')), remove));
    }
    const empty = h('div.nd-dim11', { style: 'font-size:12px;margin-top:8px' }, t('set.trustedNone'));
    show(empty, this.trusted.length === 0);
    out.push(card(row(f('set.trustedCount', this.trusted.length), null, add, { strong: true }), empty, list));
    return out;
  }

  // ---------------------------------------------------------------- Apple ID

  private pageAppleId(): HTMLElement[] {
    const d = this.draft;
    const x = this.extras();
    const id = this.bundle.appleIdentity;
    const present = !!id?.signedIn;
    const body = h('div');

    const everyone = modeCard(t('aid.everyone'), t('aid.everyoneHint'), d.receive !== 'contacts' || !present, () => {
      d.receive = 'everyone';
      checkModeCards([everyone, contacts], everyone);
    });
    const contacts = modeCard(t('aid.contacts'), t('aid.contactsHint'), d.receive === 'contacts' && present, () => {
      if (!present) return;
      d.receive = 'contacts';
      checkModeCards([everyone, contacts], contacts);
    });
    if (!present) contacts.setAttribute('aria-disabled', 'true');

    let identity: string;
    if (!present) identity = t(x.appleIdHasLocalState ? 'aid.pending' : 'aid.none');
    else {
      const until = id.validationRecordExpires ? id.validationRecordExpires.slice(0, 10) : '?';
      const who = id.email ? f('aid.signedIn', id.email) : t('aid.fromMac');
      identity = `${who} · ${f('aid.until', until)} · ${f('aid.contactCount', id.contactsCount)}`;
    }
    const signIn = h('button.nd-btn-primary', { type: 'button', disabled: x.appleIdCanSignIn === false }, t('aid.signInButton'));
    if (x.appleIdCanSignIn === false) signIn.title = t('aid.noTool');
    signIn.addEventListener('click', () => void openWindow('appleid'));
    const mac = h('button.nd-btn', { type: 'button' }, t('aid.importMac'));
    mac.addEventListener('click', () => void openWindow('mac_import'));
    const vcf = h('button.nd-btn', { type: 'button' }, t('aid.importContacts'));
    vcf.addEventListener('click', async () => {
      try {
        const n = await appleIdImportContactsVcf();
        this.say(`✓ ${f('aid.contactsImported', n)}`);
        void this.loadBundle();
      } catch (err) {
        if (errorText(err)) this.say(t('aid.contactsImportFailed'), 'warn', 4000);
      }
    });
    show(vcf, present);
    const log = h('button.nd-btn-quiet', { type: 'button' }, t('aid.exportLog'));
    log.addEventListener('click', async () => {
      try {
        const path = await appleIdExportLog();
        if (path) this.say(`✓ ${f('aid.logExported', fileNameFromPath(path))}`);
      } catch (err) {
        this.say(errorText(err) || t('aid.noLog'), 'warn', 4000);
      }
    });
    show(log, x.appleIdHasLog !== false);
    const out = h('button.nd-btn-quiet', { type: 'button' }, t('aid.signOut'));
    out.addEventListener('click', async () => {
      if (!window.confirm(t('aid.signOutAsk'))) return;
      try {
        await appleIdSignOut();
        if (d.receive === 'contacts') d.receive = 'everyone';
        void this.loadBundle();
      } catch (err) {
        this.say(errorText(err), 'error', 4000);
      }
    });
    show(out, present || !!x.appleIdHasLocalState);

    const clientInfo = h('input.nd-input', { type: 'text', maxlength: 256, 'aria-label': 'Client Info' });
    clientInfo.value = d.appleIdClientInfo ?? '';
    clientInfo.addEventListener('input', () => (d.appleIdClientInfo = clientInfo.value));
    const userAgent = h('input.nd-input', { type: 'text', maxlength: 256, 'aria-label': 'User-Agent' });
    userAgent.value = d.appleIdUserAgent ?? '';
    userAgent.addEventListener('input', () => (d.appleIdUserAgent = userAgent.value));
    const defaults =
      x.appleIdDefaultUserAgent || x.appleIdSuggestedClientInfo
        ? f('aid.headersDefault', x.appleIdDefaultUserAgent ?? '', x.appleIdSuggestedClientInfo ?? '')
        : '';

    body.append(
      card(h('div.nd-t13s', { style: 'margin-bottom:2px' }, t('aid.who')), everyone, contacts),
      card(
        h('div.nd-t13s', null, t('aid.identity')),
        h('div.nd-sub12.nd-wrap', { style: 'margin:4px 0 10px;white-space:pre-line' }, identity),
        h('div.nd-set-buttons', { style: 'margin-top:0' }, signIn, mac, vcf, log, out),
      ),
      card(
        h('div.nd-t13s', null, t('aid.headers')),
        h('div.nd-sub12.nd-wrap', { style: 'margin:2px 0 8px' }, t('aid.headersHint')),
        h('div.nd-sub12', { style: 'margin-bottom:4px' }, 'Client Info (X-MMe-Client-Info)'),
        clientInfo,
        h('div.nd-sub12', { style: 'margin:8px 0 4px' }, 'User-Agent'),
        userAgent,
        defaults ? h('div.nd-sub12.nd-wrap', { style: 'margin-top:6px' }, defaults) : null,
      ),
      card(
        h('div.nd-t13s', null, t('aid.howTitle')),
        h('div.nd-sub12.nd-wrap', { style: 'margin-top:6px' }, t('aid.howAppleId')),
        h('div.nd-sub12.nd-wrap', { style: 'margin-top:6px' }, t('aid.howMac')),
        h('div.nd-sub12.nd-wrap', { style: 'margin-top:6px' }, t('aid.howNote')),
      ),
    );
    setEnabled(body, d.appleIdOn);

    const result: HTMLElement[] = [
      card(
        row(
          '',
          null,
          toggle(d.appleIdOn, (on) => {
            d.appleIdOn = on;
            setEnabled(body, on);
          }, t('aid.on')),
        ),
      ),
      body,
    ];
    // Put the title + badge + hint into the first row's text column.
    const head = result[0]!.querySelector('.nd-set-text')!;
    head.replaceChildren(titleWithBadge(t('aid.on'), experimentalBadge()), h('div.nd-sub12.nd-wrap', null, t('aid.onHint')));

    if (this.has('xiaomi')) result.push(this.xiaomiAccountCard());
    return result;
  }

  private xiaomiAccountCard(): HTMLDivElement {
    const signedIn = !!this.bundle.xiaomiAccount?.signedIn;
    const btn = h('button.nd-btn', { type: 'button', style: 'height:30px;min-width:110px;padding:0 11px' }, t('mx.lyra.account'));
    btn.addEventListener('click', () => void openWindow('xiaomi_login'));
    return card(
      h(
        'div.nd-set-row',
        null,
        h(
          'div.nd-set-text',
          null,
          titleWithBadge(t('acct.xiaomi'), experimentalBadge()),
          h('div.nd-sub12.nd-wrap', null, t(signedIn ? 'acct.xiaomiIn' : 'acct.xiaomiOut')),
        ),
        h('div.nd-set-control', null, btn),
      ),
    );
  }

  // ---------------------------------------------------------------- Sharing & relay

  private protocolCard(titleKey: string, hintKey: string, checked: boolean, onChange: (on: boolean) => void, ...more: (HTMLElement | null)[]): HTMLDivElement {
    return card(
      h(
        'div.nd-set-row',
        null,
        h('div.nd-set-text', null, titleWithBadge(t(titleKey), experimentalBadge()), h('div.nd-sub12.nd-wrap', null, t(hintKey)), ...more),
        h('div.nd-set-control', null, toggle(checked, onChange, t(titleKey))),
      ),
    );
  }

  private pageMta(): HTMLElement[] {
    const d = this.draft;
    const x = this.extras();
    const out: HTMLElement[] = [];

    // OPPO Share (MTA v2).
    const mtaBody = h('div');
    if (this.has('mta')) {
      const short = x.mtaShortName ? h('div.nd-sub12.nd-wrap.nd-set-warn', { style: 'margin-top:4px' }, f('mta.shortName', x.mtaShortName)) : null;
      out.push(
        this.protocolCard('mta.on', 'mta.onHint', d.mtaOn, (on) => {
          d.mtaOn = on;
          show(mtaBody, on);
          this.refreshRelay();
        }, short),
      );
      const diag = h('button.nd-btn', { type: 'button', style: 'padding:6px 12px' }, t('mta.diagButton'));
      const diagStatus = h('div.nd-sub12.nd-wrap', { style: 'margin-left:10px' }, this.mtaDiagStatus);
      diag.addEventListener('click', async () => {
        diag.disabled = true;
        setText(diagStatus, t('mta.diagScanning'));
        try {
          const report = await mtaBluetoothDiagnostics();
          const path = await saveMtaDiagnostics(report.report);
          this.mtaDiagStatus = path ? `✓ ${f('mta.diagSaved', fileNameFromPath(path))}` : '';
          if (path) this.say(this.mtaDiagStatus);
        } catch (err) {
          this.mtaDiagStatus = errorText(err);
        } finally {
          diag.disabled = false;
          setText(diagStatus, this.mtaDiagStatus);
        }
      });
      mtaBody.append(
        card(
          h('div.nd-t13s', null, t('mta.diagTitle')),
          h('div.nd-sub12.nd-wrap', { style: 'margin:4px 0 10px' }, t('mta.diagHint')),
          h('div.nd-row', { style: 'align-items:center' }, diag, diagStatus),
        ),
        card(h('div.nd-t13s', null, t('mta.howTitle')), h('div.nd-sub12.nd-wrap', { style: 'margin-top:6px' }, t('mta.howBody'))),
      );
      show(mtaBody, d.mtaOn);
      out.push(mtaBody);
    }

    if (this.has('localsend')) {
      out.push(
        this.protocolCard('ls.on', 'ls.onHint', d.localSendOn, (on) => {
          d.localSendOn = on;
          this.refreshRelay();
        }),
      );
    }
    if (this.has('quickshare')) out.push(this.protocolCard('qs.on', 'qs.hint', d.quickShareOn, (on) => (d.quickShareOn = on)));
    if (this.has('huaweishare')) out.push(this.protocolCard('hw.on', 'hw.hint', d.huaweiShareOn, (on) => (d.huaweiShareOn = on)));

    if (this.has('xiaomi')) {
      const signedIn = !!this.bundle.xiaomiAccount?.signedIn;
      const xiaomiEveryone = (d.xiaomiMode || 'account') === 'everyone';
      const hint = this.xiaomiSendHint ?? (
        xiaomiEveryone
          ? { text: '', tone: '' }
          : { text: t(signedIn ? 'mx.lyra.ready' : 'mx.lyra.loginHint'), tone: signedIn ? '' : 'warn' }
      );
      const hintEl = h('div.nd-sub12.nd-wrap', { style: 'margin-top:7px' }, hint.text);
      if (hint.tone === 'warn') hintEl.classList.add('nd-set-warn');
      if (hint.tone === 'error') hintEl.classList.add('nd-set-error');
      const account = h('button.nd-btn', { type: 'button', style: 'height:30px;min-width:132px;padding:0 11px' }, t('mx.lyra.account'));
      account.addEventListener('click', () => void openWindow('xiaomi_login'));
      const qr = h('button.nd-btn', { type: 'button', style: 'height:30px;min-width:132px;padding:0 11px' }, t('mx.showQr'));
      qr.addEventListener('click', () => {
        d.xiaomiShareOn = true;
        void openWindow('xiaomi_pair');
      });
      const send = h('button.nd-btn', { type: 'button', style: 'height:30px;min-width:150px;padding:0 13px' }, t('mx.lyra.send'));
      send.addEventListener('click', () => void this.xiaomiSend(send));
      const c = this.protocolCard(
        'mx.on',
        'mx.onHint',
        d.xiaomiShareOn,
        (on) => {
          d.xiaomiShareOn = on;
          this.refreshRelay();
        },
        h('div.nd-sub12.nd-wrap.nd-set-warn', { style: 'margin-top:6px' }, t('mx.deviceName')),
      );
      const description = c.querySelector<HTMLElement>('.nd-set-text > .nd-sub12');
      const updateModeHint = (mode: string) => {
        const everyone = mode === 'everyone';
        if (description) description.textContent = t(everyone ? 'mx.mode.everyoneHint' : 'mx.onHint');
        if (!this.xiaomiSendHint) {
          hintEl.textContent = everyone ? '' : t(signedIn ? 'mx.lyra.ready' : 'mx.lyra.loginHint');
          hintEl.classList.toggle('nd-set-warn', !everyone && !signedIn);
          hintEl.classList.remove('nd-set-error');
        }
      };
      updateModeHint(xiaomiEveryone ? 'everyone' : 'account');
      const modeSelect = select(
        [
          ['account', t('mx.mode.account')],
          ['everyone', t('mx.mode.everyone')],
        ],
        d.xiaomiMode || 'account',
        (v) => {
          const mode = v === 'everyone' ? 'everyone' : 'account';
          d.xiaomiMode = mode;
          updateModeHint(mode);
        },
      );
      c.append(
        h('div.nd-set-buttons', null, account, qr, send),
        h('div.nd-row', { style: 'margin-top:8px;align-items:center' }, h('div.nd-sub12', null, t('mx.mode')), modeSelect),
        hintEl,
      );
      out.push(c);
    }

    if (this.has('relay')) out.push(this.relayCard());

    // Third-party protocol modules, beside the built-in ones.
    for (const p of this.bundle.plugins.filter((p) => str(p, 'category') === 'protocol')) out.push(this.pluginSettingsCard(p, true));

    if (!out.length) out.push(h('div.nd-sub12', { style: 'margin:6px 0 0 4px' }, t('store.empty')));
    return out;
  }

  private async xiaomiSend(button: HTMLButtonElement): Promise<void> {
    let files: string[];
    try {
      files = await pickFilesToSend();
    } catch {
      return;
    }
    if (!files.length) return;
    // The worker switches mode only after Save; gate on the locally saved copy
    // so an unsaved dropdown cannot bypass the login prompt, and a just-saved
    // mode is honoured before the next app-state update arrives.
    if ((this.saved.xiaomiMode || 'account') !== 'everyone' && !this.bundle.xiaomiAccount?.signedIn) {
      void openWindow('xiaomi_login');
      return;
    }
    button.disabled = true;
    this.xiaomiSendHint = { text: t('mx.lyra.discovering'), tone: '' };
    this.renderPage();
    try {
      let phone = null;
      for (let i = 0; i < 40 && !phone; i++) {
        phone = this.state.devices.find((d) => !d.stale && !d.forAsk && d.protocol.toLowerCase().includes('lyra')) ?? null;
        if (!phone) await new Promise((r) => window.setTimeout(r, 100));
      }
      if (!phone) {
        this.xiaomiSendHint = { text: t('mx.lyra.notFound'), tone: 'warn' };
        return;
      }
      this.xiaomiSendHint = { text: f('mx.lyra.connecting', phone.name), tone: '' };
      this.renderPage();
      await sendToDevices([phone.id], files);
      this.xiaomiSendHint = null;
    } catch (err) {
      this.xiaomiSendHint = { text: f('mx.lyra.failed', errorText(err)), tone: 'error' };
    } finally {
      if (!this.gone) this.renderPage();
    }
  }

  // ---- relay

  private loadRules(rules: RelayRuleDto[]): { from: RelayEnd; to: RelayEnd }[] {
    const out: { from: RelayEnd; to: RelayEnd }[] = [];
    for (const r of rules) {
      const from = parseEnd(r.from);
      const to = parseEnd(r.to);
      if (from && to) out.push({ from, to });
    }
    return out;
  }

  /** Relay.Blocker against the switches on this page now. */
  private blocker(r: { from: RelayEnd; to: RelayEnd }): string {
    const d = this.draft;
    if (sameEnd(r.from, r.to)) return t('relay.samePair');
    if (r.from.protocol === 'localsend') return t('relay.localSendSource');
    for (const end of [r.from, r.to]) {
      if (end.protocol === 'mta2' && !d.mtaOn) return f('relay.needMta', end.name);
      if (end.protocol === 'localsend' && !d.localSendOn) return f('relay.needLocalSend', end.name);
      if (end.protocol === 'xiaomi' && !d.xiaomiShareOn) return f('def.protoOff', end.name, protocolLabel(end.protocol));
      if (end.protocol === 'airdrop' && !this.state.settings.discoverable) return f('relay.needAirDrop', end.name);
    }
    return '';
  }

  private relayEnds(): RelayEnd[] {
    const ends: RelayEnd[] = [];
    const add = (e: RelayEnd) => {
      if (!ends.some((x) => sameEnd(x, e))) ends.push(e);
    };
    for (const r of this.relayRules) {
      add(r.from);
      add(r.to);
    }
    for (const d of this.state.devices) {
      if (d.forAsk) continue;
      const proto = relayProtocolOf(d.protocol);
      if (!proto) continue;
      add({ protocol: proto, key: proto === 'localsend' ? d.id : d.name, name: d.name });
    }
    return ends;
  }

  private fillRelayChoices(): void {
    const ends = this.relayEnds();
    for (const box of [this.relayFrom, this.relayTo]) {
      if (!box) continue;
      const keep = box.value;
      fillSelect(box, [['', ''], ...ends.map((e) => [serializeEnd(e), endLabel(e)] as const)], keep);
    }
  }

  private refreshRelay(): void {
    if (this.tab === 'mta') {
      const top = this.scroller.scrollTop;
      this.renderPage();
      this.scroller.scrollTop = top;
    }
  }

  private relayCard(): HTMLDivElement {
    const d = this.draft;
    const body = h('div', { style: 'margin-top:12px' });

    const flowHost = h('div.nd-relay-flow');
    const drawFlow = () => {
      const w = Math.round(flowHost.clientWidth - 20) || 466;
      flowHost.replaceChildren(this.relayFlowSvg(w));
    };
    drawFlow();
    requestAnimationFrame(drawFlow);
    const ro = new ResizeObserver(() => drawFlow());
    ro.observe(flowHost);
    this.cleanups.push(() => ro.disconnect());

    const list = h('div', { style: 'margin-top:10px' });
    for (const r of this.relayRules) {
      const remove = h('button.nd-btn-quiet', { type: 'button', title: t('relay.remove'), style: 'padding:2px 8px' }, '✕');
      remove.addEventListener('click', () => {
        this.relayRules = this.relayRules.filter((x) => x !== r);
        this.relayStatus = '';
        this.refreshRelay();
      });
      const why = this.blocker(r);
      list.append(
        h(
          'div.nd-set-list-row',
          { style: 'margin-bottom:6px;align-items:flex-start' },
          h(
            'div.nd-grow',
            { style: 'min-width:0' },
            h('div.nd-ellipsis', { style: 'font-size:13px' }, `${endLabel(r.from)}  →  ${endLabel(r.to)}`),
            why ? h('div.nd-sub12.nd-set-warn.nd-wrap', null, `⚠ ${why}`) : null,
          ),
          remove,
        ),
      );
    }
    if (!this.relayRules.length) list.append(h('div.nd-sub12', null, t('relay.noRules')));

    this.relayFrom = h('select.nd-select', { title: t('relay.from'), 'aria-label': t('relay.from') });
    this.relayTo = h('select.nd-select', { title: t('relay.to'), 'aria-label': t('relay.to') });
    this.fillRelayChoices();

    const picked = (): { from: RelayEnd; to: RelayEnd } | null => {
      const from = parseEnd(this.relayFrom?.value ?? '');
      const to = parseEnd(this.relayTo?.value ?? '');
      if (!from || !to) {
        this.relayStatus = t('relay.pickBoth');
        this.refreshRelay();
        return null;
      }
      return { from, to };
    };
    /** Relay.Add: one destination per source; a rule to itself is refused (null). */
    const addRule = (r: { from: RelayEnd; to: RelayEnd }): boolean | null => {
      if (sameEnd(r.from, r.to)) return null;
      const i = this.relayRules.findIndex((x) => sameEnd(x.from, r.from));
      if (i >= 0) {
        this.relayRules[i] = r;
        return true;
      }
      this.relayRules.push(r);
      return false;
    };
    const addBtn = h('button.nd-btn', { type: 'button' }, t('relay.add'));
    addBtn.addEventListener('click', () => {
      const r = picked();
      if (!r) return;
      const replaced = addRule(r);
      this.relayStatus = replaced === null ? t('relay.samePair') : replaced ? f('relay.replaced', r.from.name, r.to.name) : '';
      this.refreshRelay();
    });
    const bothBtn = h('button.nd-btn', { type: 'button' }, t('relay.addBoth'));
    bothBtn.addEventListener('click', () => {
      const r = picked();
      if (!r) return;
      if (sameEnd(r.from, r.to)) {
        this.relayStatus = t('relay.samePair');
        this.refreshRelay();
        return;
      }
      const a = addRule(r);
      const b = addRule({ from: r.to, to: r.from });
      this.relayStatus = a === true || b === true ? t('relay.replacedSome') : '';
      this.refreshRelay();
    });
    const scan = h('button.nd-btn', { type: 'button' }, t('relay.scan'));
    scan.addEventListener('click', async () => {
      scan.disabled = true;
      setText(status, t('relay.scanning'));
      await invoke<void>('relay_scan', { mta: d.mtaOn, localSend: d.localSendOn }).catch(() => undefined);
      await new Promise((r) => window.setTimeout(r, 8000));
      if (this.gone) return;
      this.relayStatus = '';
      scan.disabled = false;
      setText(status, '');
      this.fillRelayChoices();
    });
    const status = h('div.nd-sub12.nd-wrap', { style: 'margin-top:6px' }, this.relayStatus);

    const keepLocal = row(t('mta.keepLocal'), t('mta.keepLocalHint'), toggle(d.mtaRelayKeepLocal, (on) => (d.mtaRelayKeepLocal = on), t('mta.keepLocal')));

    body.append(
      flowHost,
      list,
      h('div.nd-relay-pickers', null, this.relayFrom, h('span.nd-relay-arrow', null, '→'), this.relayTo),
      h('div.nd-set-buttons', { style: 'margin-top:8px' }, addBtn, bothBtn, scan),
      status,
      rule(),
      keepLocal,
    );
    setEnabled(body, d.relayOn);

    return card(
      row(
        t('relay.title'),
        t('relay.hint'),
        toggle(d.relayOn, (on) => {
          d.relayOn = on;
          setEnabled(body, on);
        }, t('relay.title')),
        { strong: true },
      ),
      body,
    );
  }

  /**
   * RenderRelayFlow: each source on the left, this PC in the middle, each
   * destination on the right, a coloured arrow for every rule (one colour per
   * destination); a rule that cannot work now is drawn dashed and grey.
   */
  private relayFlowSvg(width: number): SVGSVGElement {
    const NS = 'http://www.w3.org/2000/svg';
    const el = <K extends keyof SVGElementTagNameMap>(tag: K, attrs: Record<string, string | number>, text?: string) => {
      const e = document.createElementNS(NS, tag);
      for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, String(v));
      if (text !== undefined) e.textContent = text;
      return e;
    };
    const svg = el('svg', { xmlns: NS, width, role: 'img', 'aria-label': t('relay.title') });
    const framed = document.documentElement.dataset.framedCards === 'true';
    const dim = 'var(--nd-text-secondary, var(--nd-text-2))';
    const border = framed ? 'var(--nd-frame)' : 'var(--nd-border)';
    const cardFill = framed ? 'var(--nd-dialog-surface)' : 'var(--nd-card)';
    const palette = ['var(--nd-relay-1)', 'var(--nd-relay-2)', 'var(--nd-relay-3)', 'var(--nd-relay-4)'];
    const ellipsize = (s: string, px: number, size: number) => {
      const max = Math.max(3, Math.floor(px / (size * 0.56)));
      return s.length > max ? `${s.slice(0, max - 1)}…` : s;
    };
    const label = (text: string, x: number, y: number, w: number, size = 11, anchor: 'middle' | 'start' = 'middle', fill = dim, weight = 400) =>
      svg.append(
        el(
          'text',
          { x: anchor === 'middle' ? x + w / 2 : x, y: y + size, 'text-anchor': anchor, 'font-size': size, fill, 'font-weight': weight },
          ellipsize(text, w, size),
        ),
      );

    if (width < 200 || !this.relayRules.length) {
      svg.setAttribute('height', '48');
      svg.setAttribute('viewBox', `0 0 ${Math.max(width, 1)} 48`);
      label(t('relay.noRulesFlow'), 0, 6, width, 13);
      label(t('relay.others'), 0, 28, width, 11);
      return svg;
    }

    const sources: RelayEnd[] = [];
    const targets: RelayEnd[] = [];
    for (const r of this.relayRules) {
      if (!sources.some((x) => sameEnd(x, r.from))) sources.push(r.from);
      if (!targets.some((x) => sameEnd(x, r.to))) targets.push(r.to);
    }
    const boxH = 36;
    const gap = 10;
    const top = 18;
    const pcW = 92;
    const rows = Math.max(1, sources.length, targets.length);
    const height = top + rows * boxH + (rows - 1) * gap + 22;
    svg.setAttribute('height', String(height));
    svg.setAttribute('viewBox', `0 0 ${width} ${height}`);
    const colW = Math.min(170, (width - pcW - 2 * 36) / 2);
    const pcX = (width - pcW) / 2;
    const midY = top + (rows * boxH + (rows - 1) * gap) / 2;
    const rowY = (i: number, count: number) => midY - (count * boxH + (count - 1) * gap) / 2 + i * (boxH + gap);

    label(t('relay.colFrom'), 0, 0, colW);
    label(t('relay.colPc'), pcX, 0, pcW);
    label(t('relay.colTo'), width - colW, 0, colW);

    const box = (e: RelayEnd, x: number, y: number, edge: string | null) => {
      svg.append(
        el('rect', {
          x: x + 0.5,
          y: y + 0.5,
          width: colW - 1,
          height: boxH - 1,
          rx: 7,
          fill: cardFill,
          stroke: edge ?? border,
          'stroke-width': edge ? 1.5 : 1,
        }),
      );
      label(e.name, x + 8, y + 4, colW - 16, 12, 'start', 'var(--nd-text)', framed ? 600 : 400);
      label(protocolLabel(e.protocol), x + 8, y + 20, colW - 16, 10, 'start');
    };
    const arrow = (ax: number, ay: number, bx: number, by: number, working: boolean, color: string) => {
      const stroke = working ? color : dim;
      const dx = (bx - ax) / 2;
      const path = el('path', {
        d: `M${ax} ${ay} C${ax + dx} ${ay} ${bx - dx} ${by} ${bx - 6} ${by}`,
        fill: 'none',
        stroke,
        'stroke-width': working ? 2 : 1.5,
      });
      if (!working) path.setAttribute('stroke-dasharray', '4.5 4.5');
      svg.append(path, el('polygon', { points: `${bx},${by} ${bx - 7},${by - 4} ${bx - 7},${by + 4}`, fill: stroke }));
    };

    sources.forEach((s, i) => box(s, 0, rowY(i, sources.length), null));
    targets.forEach((tg, i) => box(tg, width - colW, rowY(i, targets.length), palette[i % palette.length]!));
    svg.append(
      el('rect', {
        x: pcX + 0.5,
        y: midY - 22 + 0.5,
        width: pcW - 1,
        height: 43,
        rx: 8,
        fill: cardFill,
        stroke: framed ? 'var(--nd-frame)' : 'var(--nd-border-strong)',
        'stroke-width': framed ? 'var(--nd-skin-card-border, 1)' : 1,
      }),
    );
    svg.append(el('text', { x: pcX + pcW / 2, y: midY + 4, 'text-anchor': 'middle', 'font-size': 12, fill: 'var(--nd-text)', 'font-weight': framed ? 600 : 400 }, 'windrop'));

    for (const r of this.relayRules) {
      const working = this.blocker(r) === '';
      const si = sources.findIndex((x) => sameEnd(x, r.from));
      const ti = targets.findIndex((x) => sameEnd(x, r.to));
      const sy = rowY(si, sources.length) + boxH / 2;
      const ty = rowY(ti, targets.length) + boxH / 2;
      const color = palette[ti % palette.length]!;
      arrow(colW, sy, pcX, midY + (sy - midY) * 0.25, working, color);
      arrow(pcX + pcW, midY + (ty - midY) * 0.25, width - colW, ty, working, color);
    }
    label(t('relay.others'), 0, height - 16, width);
    return svg;
  }

  // ---------------------------------------------------------------- plugins (installed modules)

  private categoryBox(order: readonly string[], current: string, pick: (c: string) => void): HTMLElement {
    const seg = segments(order.map((c) => [c, t(`store.cat.${c}`)] as const), current, pick);
    seg.el.classList.add('nd-store-cats');
    return seg.el;
  }

  private builtInInstalled(): Set<string> {
    return new Set(this.bundle.builtInModules.filter((m) => m.installed).map((m) => m.id));
  }

  private pagePlugins(): HTMLElement[] {
    this.storeWant ??= this.builtInInstalled();
    const want = this.storeWant;
    const plugins = this.bundle.plugins;
    const shown = (cat: string) => this.storeCategory === 'all' || this.storeCategory === cat;

    // Header with Update all / Check for updates.
    const updates = this.pluginUpdates();
    const updateAll = h('button.nd-btn-primary', { type: 'button', disabled: this.storeBusy }, f('store.updateAll', updates.length));
    updateAll.addEventListener('click', () => void this.updatePlugins(updates));
    show(updateAll, updates.length > 0);
    const check = h('button.nd-btn', { type: 'button', disabled: this.storeBusy || this.onlineLoading }, t('store.checkUpdates'));
    check.addEventListener('click', async () => {
      this.pluginStatus = t('store.checking');
      this.renderPage();
      await this.loadCatalog(true);
      const n = this.pluginUpdates().length;
      const problems = Object.values(this.catalog?.errors ?? {});
      this.pluginStatus = n > 0 ? f('store.updatesFound', n) : problems.length ? problems.slice(0, 4).join('\n') : t('store.upToDate');
      if (this.tab === 'plugins') this.renderPage();
    });
    const updateRow = h('div.nd-set-buttons', null, updateAll, check);
    show(updateRow, plugins.length > 0);
    const status = h('div.nd-dim11.nd-wrap', { style: 'margin-top:8px;white-space:pre-line' }, this.pluginStatus);
    show(status, !!this.pluginStatus);

    const out: HTMLElement[] = [
      card(h('div.nd-t13s', null, t('store.installedTitle')), h('div.nd-sub12.nd-wrap', { style: 'margin-top:2px' }, t('store.hint')), updateRow, status),
      this.categoryBox(STORE_CATEGORIES, this.storeCategory, (c) => {
        this.storeCategory = c;
        this.renderPage();
      }),
    ];

    // Pending built-in module changes.
    const installed = this.builtInInstalled();
    const adds = [...want].filter((m) => !installed.has(m)).length;
    const removes = [...installed].filter((m) => !want.has(m)).length;
    if (adds + removes > 0) {
      const apply = h('button.nd-btn-primary', { type: 'button', disabled: this.storeBusy }, t('store.apply'));
      apply.addEventListener('click', () => void this.applyModules());
      const discard = h('button.nd-btn', { type: 'button' }, t('store.discard'));
      discard.addEventListener('click', () => {
        this.storeWant = this.builtInInstalled();
        this.renderPage();
      });
      out.push(card(h('div.nd-set-row', null, h('div.nd-set-text.nd-sub12.nd-wrap', null, f('store.pending', adds, removes)), h('div.nd-set-control', null, discard, apply))));
    }

    const list: HTMLElement[] = [];
    for (const m of this.bundle.builtInModules) {
      if (shown(MODULE_CATEGORY[m.id] ?? 'tool')) list.push(this.builtInCard(m));
    }
    if (shown('account')) list.push(this.storeCard(t('store.item.appleid'), t('store.item.appleid.hint'), [t('store.firstParty'), t('store.core')], '', [h('span.nd-sub12', null, t('store.builtIn'))]));
    for (const p of plugins) {
      const cat = str(p, 'category', 'tool');
      if (!shown(cat)) continue;
      if (p.error) {
        list.push(this.brokenCard(p.id, p.error));
        continue;
      }
      list.push(this.pluginCard(p));
      const optional = p.permissions.filter((x) => OPTIONAL_PERMISSIONS.has(x));
      if (optional.length) list.push(this.permissionsCard(p, optional));
      if (cat !== 'protocol' && p.settings.length) list.push(this.pluginSettingsCard(p, false));
    }
    if (this.storeCategory === 'all' || this.storeCategory === 'protocol') {
      for (const b of this.extras().brokenPlugins ?? []) list.push(this.brokenCard(b.folder, b.error));
    }
    if (!list.length) list.push(h('div.nd-sub12', { style: 'margin:6px 0 0 4px' }, t('store.empty')));
    out.push(...list);

    if (!this.catalog && plugins.length && !this.onlineLoading && isTauri()) void this.loadCatalog(false).then(() => this.tab === 'plugins' && this.renderPage());
    return out;
  }

  private storeCard(title: string, desc: string, badges: string[], meta: string, actions: HTMLElement[], lead?: HTMLElement): HTMLDivElement {
    const head = h('div.nd-store-head', null, h('span.nd-t13s', null, title), ...badges.map((b) => h('span.nd-set-badge', null, b)));
    const text = h('div.nd-store-text', null, head);
    if (desc) text.append(h('div.nd-sub12.nd-wrap', null, desc));
    if (meta) text.append(h('div.nd-dim11.nd-wrap.nd-store-meta', null, meta));
    const c = card(h('div.nd-store-card', null, lead ?? null, text, h('div.nd-store-actions', null, ...actions)));
    return c;
  }

  private builtInCard(m: BuiltInModuleDto): HTMLDivElement {
    const want = this.storeWant!;
    const installed = m.installed;
    const wanted = want.has(m.id);
    const state = installed === wanted ? (installed ? t('store.installed') : '') : wanted ? t('store.willAdd') : t('store.willRemove');
    const meta = m.id === 'xiaomi' ? t(this.bundle.xiaomiAccount?.signedIn ? 'store.xiaomiIn' : 'store.xiaomiOut') : '';
    const btn = h(wanted ? 'button.nd-btn' : 'button.nd-btn-primary', { type: 'button', disabled: this.storeBusy }, wanted ? t('store.remove') : t('store.add'));
    btn.addEventListener('click', () => {
      this.pluginStatus = '';
      if (wanted) {
        want.delete(m.id);
        if (!VIEW_MODULES.some((v) => want.has(v))) {
          want.add(m.id);
          this.pluginStatus = t('store.needView');
        }
      } else want.add(m.id);
      this.renderPage();
    });
    const actions: HTMLElement[] = [h('span.nd-sub12', null, state)];
    if (m.id === 'xiaomi' && installed) {
      const acct = h('button.nd-btn', { type: 'button', disabled: this.storeBusy }, t('mx.lyra.account'));
      acct.addEventListener('click', () => void openWindow('xiaomi_login'));
      actions.push(acct);
    }
    actions.push(btn);
    const badges = [t('store.firstParty')];
    if (m.experimental) badges.push(t('aid.experimental'));
    return this.storeCard(m.name || t(`store.item.${m.id}`), m.description || t(`store.item.${m.id}.hint`), badges, meta, actions);
  }

  private sourceBadges(reviewed: boolean, source: string): string[] {
    if (reviewed) return [t('store.thirdParty'), t('store.reviewed')];
    return [t('store.thirdParty'), source && source !== 'official' ? f('store.fromSource', source) : t('store.notReviewed')];
  }

  private permissionText(perms: string[]): string {
    return perms.map((p) => t(`perm.${p}`)).join(t('store.listSep'));
  }

  private pluginCard(p: PluginInfoDto): HTMLDivElement {
    const meta = [p.version ? `v${p.version}` : '', p.author, p.homepage ?? ''].filter(Boolean).join(' · ') +
      (p.permissions.length ? `\n${f('store.detail.permissions', this.permissionText(p.permissions))}` : '');
    const enable = toggle(p.enabled, async (on) => {
      try {
        await togglePluginEnabled(p.id, on);
        p.enabled = on;
      } catch (err) {
        enable.checked = !on;
        this.pluginStatus = errorText(err);
        this.renderPage();
      }
    }, t('store.enable'));
    enable.title = t('store.enable');
    enable.disabled = this.storeBusy;
    const actions: HTMLElement[] = [enable];
    const newer = this.pluginUpdates().find((u) => u.id === p.id);
    if (newer) {
      const up = h('button.nd-btn-primary', { type: 'button', disabled: this.storeBusy }, f('store.update', newer.version));
      up.addEventListener('click', () => void this.updatePlugins([newer]));
      actions.push(up);
    }
    const uninstall = h('button.nd-btn', { type: 'button', disabled: this.storeBusy }, t('store.uninstall'));
    uninstall.addEventListener('click', () => void this.uninstall(p.id, p.name));
    actions.push(uninstall);
    const reviewed = (p as unknown as Loose).reviewed === true;
    return this.storeCard(p.name, p.description, this.sourceBadges(reviewed, str(p, 'source')), meta, actions);
  }

  private brokenCard(folder: string, error: string): HTMLDivElement {
    const uninstall = h('button.nd-btn', { type: 'button', disabled: this.storeBusy }, t('store.uninstall'));
    uninstall.addEventListener('click', () => void this.uninstall(folder, folder));
    return this.storeCard(folder, f('store.broken', error), [t('store.thirdParty')], '', [uninstall]);
  }

  private permissionsCard(p: PluginInfoDto, optional: string[]): HTMLDivElement {
    const c = card(h('div.nd-t13s', null, f('store.permissionsOf', p.name)), h('div.nd-sub12.nd-wrap', { style: 'margin-top:2px' }, t('store.permissionsHint')));
    for (const perm of optional) {
      const name = t(`perm.${perm}`);
      const sw = toggle(p.grantedPermissions.includes(perm), async (on) => {
        try {
          await setPluginPermission(p.id, perm, on);
          p.grantedPermissions = on ? [...p.grantedPermissions, perm] : p.grantedPermissions.filter((x) => x !== perm);
        } catch {
          sw.checked = !on;
        }
      }, name);
      const r = row(name, null, sw);
      r.style.marginTop = '10px';
      c.append(r);
    }
    return c;
  }

  /** A module's own settings (plugin.json "settings"); a change is saved at once and restarts it. */
  private pluginSettingsCard(p: PluginInfoDto, withSwitch: boolean): HTMLDivElement {
    const values = this.pluginValues.get(p.id);
    if (!values && isTauri()) {
      void getPluginSettings(p.id)
        .then((v) => {
          this.pluginValues.set(p.id, v ?? {});
          if (!this.gone && (this.tab === 'plugins' || this.tab === 'mta')) this.renderPage();
        })
        .catch(() => this.pluginValues.set(p.id, {}));
    }
    const current = (s: PluginSettingDefDto) => values?.[s.key] ?? s.default ?? '';
    const saveValue = (s: PluginSettingDefDto, value: string) => {
      const v = this.pluginValues.get(p.id) ?? {};
      v[s.key] = value;
      this.pluginValues.set(p.id, v);
      void savePluginSetting(p.id, s.key, value, s.type === 'secret').catch((err: unknown) => console.warn('[nd] save_plugin_setting failed', err));
    };

    const titles = h(
      'div.nd-set-text',
      null,
      h('div.nd-t13s', null, withSwitch ? p.name : f('store.settingsOf', p.name)),
      withSwitch && p.description ? h('div.nd-sub12.nd-wrap', null, p.description) : null,
    );
    const head = h('div.nd-set-row', null, titles);
    if (withSwitch) {
      head.append(
        h(
          'div.nd-set-control',
          null,
          toggle(p.enabled, (on) => {
            p.enabled = on;
            void togglePluginEnabled(p.id, on).catch(() => undefined);
          }, p.name),
        ),
      );
    }
    const c = card(head);

    for (const s of p.settings) {
      const value = current(s);
      let control: HTMLElement;
      const type = s.type === 'bool' ? 'switch' : s.type;
      const maxLength = num(s, 'maxLength') ?? 256;
      switch (type) {
        case 'switch':
          control = toggle(value === 'true', (on) => saveValue(s, on ? 'true' : 'false'), s.label);
          break;
        case 'choice': {
          const sel = select((s.choices ?? []).map((o) => [o.value, o.label || o.value] as const), value, (v) => saveValue(s, v));
          sel.style.minWidth = '140px';
          control = sel;
          break;
        }
        case 'folder': {
          const path = h('input.nd-input', { type: 'text', readonly: true, value, 'aria-label': s.label });
          path.value = value;
          const pick = h('button.nd-btn', { type: 'button' }, t('store.pickFolder'));
          pick.addEventListener('click', async () => {
            try {
              const folder = await browseSaveFolder();
              if (folder && folder.length <= maxLength) {
                path.value = folder;
                saveValue(s, folder);
              }
            } catch {
              /* cancelled */
            }
          });
          control = h('div.nd-row.nd-gap-8', null, path, pick);
          break;
        }
        case 'secret': {
          const box = h('input.nd-input', { type: 'password', maxlength: maxLength, placeholder: s.placeholder ?? null, 'aria-label': s.label });
          box.value = value;
          box.addEventListener('blur', () => saveValue(s, box.value));
          control = box;
          break;
        }
        default: {
          const isNumber = type === 'number';
          const box = h(isNumber ? 'input.nd-input.is-number' : 'input.nd-input', {
            type: 'text',
            inputmode: isNumber ? 'decimal' : null,
            maxlength: maxLength,
            placeholder: s.placeholder ?? null,
            'aria-label': s.label,
          });
          box.value = value;
          box.addEventListener('blur', () => {
            const text = box.value.trim();
            if (!isNumber) {
              saveValue(s, text);
              return;
            }
            const n = Number(text);
            const min = num(s, 'min');
            const max = num(s, 'max');
            if (text !== '' && Number.isFinite(n) && (min === null || n >= min) && (max === null || n <= max)) {
              box.classList.remove('is-invalid');
              saveValue(s, String(n));
            } else {
              // Not a number in range: show the value in force again.
              box.value = current(s);
            }
          });
          control = box;
        }
      }
      const r = row(s.label, s.description ?? null, control);
      r.classList.add('nd-plugin-setting');
      c.append(r);
    }
    return c;
  }

  private pluginUpdates(): StoreEntryDto[] {
    if (!this.catalog) return [];
    const out: StoreEntryDto[] = [];
    for (const p of this.bundle.plugins) {
      const entry = this.catalog.plugins.find((e) => e.id === p.id);
      if (entry && p.version && compareVersions(entry.version, p.version) > 0 && this.fitsVersion(entry)) out.push(entry);
    }
    return out;
  }

  private fitsVersion(e: StoreEntryDto): boolean {
    const min = str(e, 'minWindrop');
    return !min || !this.bundle.version || compareVersions(this.bundle.version, min) >= 0;
  }

  private async storeWork(work: () => Promise<string | void>): Promise<void> {
    if (this.storeBusy) return;
    this.storeBusy = true;
    this.renderPage();
    try {
      const msg = await work();
      if (typeof msg === 'string') this.storeMessage(msg);
    } catch (err) {
      this.storeMessage(errorText(err) || t('store.failed'));
    } finally {
      this.storeBusy = false;
      if (!this.gone) this.renderPage();
    }
  }

  private storeMessage(text: string): void {
    if (this.tab === 'store') this.onlineStatus = text;
    else this.pluginStatus = text;
  }

  private updatePlugins(entries: StoreEntryDto[]): Promise<void> {
    return this.storeWork(async () => {
      if (!entries.length) return t('store.upToDate');
      if (!window.confirm(`${f('store.updateAsk', entries.length)}\n\n${entries.map((e) => `${e.name}  → ${e.version}`).join('\n')}`)) return '';
      return updateAllPlugins(entries);
    });
  }

  private uninstall(id: string, name: string): Promise<void> {
    return this.storeWork(async () => {
      if (!window.confirm(f('store.uninstallAsk', name))) return '';
      return removePlugin(id);
    });
  }

  private applyModules(): Promise<void> {
    const want = this.storeWant;
    if (!want) return Promise.resolve();
    return this.storeWork(async () => {
      this.pluginStatus = t('store.applying');
      await setBuiltinModules(this.bundle.builtInModules.map((m) => m.id).filter((id) => want.has(id)));
      return '';
    });
  }

  // ---------------------------------------------------------------- store (online)

  private async loadCatalog(reload: boolean): Promise<void> {
    if (this.onlineLoading || (this.catalog && !reload) || !isTauri()) return;
    this.onlineLoading = true;
    this.onlineStatus = t('store.online.loading');
    try {
      this.catalog = await fetchStoreCatalog(this.draft.storeSources ?? []);
    } catch (err) {
      this.onlineStatus = errorText(err);
    } finally {
      this.onlineLoading = false;
    }
  }

  private pageStore(): HTMLElement[] {
    const refresh = h('button.nd-btn', { type: 'button' }, t('store.refresh'));
    refresh.addEventListener('click', () => void this.loadCatalog(true).then(() => this.tab === 'store' && this.renderPage()));
    const fromFile = h('button.nd-btn', { type: 'button', disabled: this.storeBusy }, t('store.fromFile'));
    fromFile.addEventListener('click', () =>
      void this.storeWork(async () => {
        const files = await pickFilesToSend();
        const file = files.find((x) => /\.windropplugin$/i.test(x));
        return file ? installPluginFile(file) : '';
      }),
    );
    const submit = h('button.nd-btn', { type: 'button' }, t('store.submit'));
    submit.addEventListener('click', () => void invoke<string>('store_submit').then((m) => (this.onlineStatus = m ?? '')).catch(() => undefined));

    const cat = this.catalog;
    let status = this.onlineStatus;
    if (cat && !this.onlineLoading && !this.storeBusy) {
      const problems = Object.values(cat.errors ?? {});
      status = problems.length
        ? problems.slice(0, 4).join('\n')
        : cat.themes.length
          ? f('store.online.countThemes', cat.plugins.length, cat.themes.length)
          : f('store.online.count', cat.plugins.length);
      if (this.onlineStatus && this.onlineStatus !== t('store.online.loading')) status = this.onlineStatus;
    }

    // Module sources.
    const source = h('input.nd-input', { type: 'text', maxlength: 200, placeholder: 'owner/repo', 'data-enter': '' });
    source.value = this.sourceInput;
    source.addEventListener('input', () => (this.sourceInput = source.value));
    const addSource = h('button.nd-btn', { type: 'button' }, t('store.source.add'));
    const doAdd = async () => {
      const repo = normalizeRepo(source.value);
      if (!repo) {
        this.onlineStatus = t('store.source.bad');
        this.renderPage();
        return;
      }
      const sources = this.draft.storeSources ?? [];
      if (!sources.some((s) => s.toLowerCase() === repo.toLowerCase())) {
        if (!window.confirm(f('store.source.ask', repo))) return;
        sources.push(repo);
        this.draft.storeSources = this.saved.storeSources = sources;
        await saveSettingsPatch({ storeSources: sources }).catch(() => undefined);
      }
      this.sourceInput = '';
      await this.loadCatalog(true);
      this.renderPage();
    };
    addSource.addEventListener('click', () => void doAdd());
    source.addEventListener('keydown', (ev) => {
      if (ev.key === 'Enter') {
        ev.preventDefault();
        void doAdd();
      }
    });
    const sourceList = h('div.nd-set-list');
    for (const repo of this.draft.storeSources ?? []) {
      const remove = h('button.nd-btn', { type: 'button' }, t('store.source.remove'));
      remove.addEventListener('click', async () => {
        const sources = (this.draft.storeSources ?? []).filter((s) => s !== repo);
        this.draft.storeSources = this.saved.storeSources = sources;
        await saveSettingsPatch({ storeSources: sources }).catch(() => undefined);
        await this.loadCatalog(true);
        this.renderPage();
      });
      sourceList.append(h('div.nd-set-list-row', { style: 'margin-top:6px' }, h('span.nd-set-list-text', null, repo), remove));
    }

    const out: HTMLElement[] = [
      card(
        row(t('store.title'), t('store.online.hint'), refresh, { strong: true }),
        h('div.nd-set-buttons', null, fromFile, submit),
        h('div.nd-dim11.nd-wrap', { style: 'margin-top:8px;white-space:pre-line' }, status),
      ),
      card(
        h('div.nd-t13s', null, t('store.source.title')),
        h('div.nd-sub12.nd-wrap', { style: 'margin-top:2px' }, t('store.source.hint')),
        h('div.nd-set-fill', { style: 'margin-top:8px' }, source, addSource),
        sourceList,
      ),
      this.categoryBox(ONLINE_CATEGORIES, this.onlineCategory, (c) => {
        this.onlineCategory = c;
        this.renderPage();
      }),
    ];

    if (!cat) {
      if (!this.onlineLoading && isTauri()) void this.loadCatalog(false).then(() => this.tab === 'store' && this.renderPage());
      return out;
    }
    const list: HTMLElement[] = [];
    const reviewedFirst = <T extends { name: string }>(a: T, b: T) =>
      Number((b as unknown as Loose).reviewed === true) - Number((a as unknown as Loose).reviewed === true) ||
      a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });
    for (const e of [...cat.plugins].sort(reviewedFirst)) {
      if (this.onlineCategory !== 'all' && str(e, 'category', 'tool') !== this.onlineCategory) continue;
      list.push(this.onlineCard(e));
    }
    if (this.onlineCategory === 'all' || this.onlineCategory === 'theme') {
      for (const th of [...cat.themes].sort(reviewedFirst)) list.push(this.onlineThemeCard(th));
    }
    if (!list.length) list.push(h('div.nd-sub12', { style: 'margin:6px 0 0 4px' }, t('store.online.empty')));
    out.push(...list);
    return out;
  }

  private onlineCard(e: StoreEntryDto): HTMLDivElement {
    const meta = [`v${e.version}`, e.author, e.size > 0 ? formatBytes(e.size) : '', e.source].filter(Boolean).join(' · ') +
      (e.permissions.length ? `\n${f('store.detail.permissions', this.permissionText(e.permissions))}` : '');
    const installed = this.bundle.plugins.find((p) => p.id === e.id);
    let action: HTMLElement;
    if (!this.fitsVersion(e)) action = h('span.nd-sub12', null, f('store.needsVersion', str(e, 'minWindrop')));
    else if (!installed && !e.installedVersion) {
      action = h('button.nd-btn-primary', { type: 'button', disabled: this.storeBusy }, t('store.install'));
      action.addEventListener('click', () =>
        void this.storeWork(async () => {
          if (!window.confirm(`${f('store.installAsk', e.name)} ${t('store.unverified')}`)) return '';
          return installStorePlugin(e);
        }),
      );
    } else {
      const have = installed?.version ?? e.installedVersion ?? '';
      if (have && compareVersions(e.version, have) > 0) {
        action = h('button.nd-btn-primary', { type: 'button', disabled: this.storeBusy }, f('store.update', e.version));
        action.addEventListener('click', () => void this.updatePlugins([e]));
      } else {
        action = h('span.nd-sub12', null, t('store.installed') + (have && compareVersions(e.version, have) !== 0 ? ` v${have}` : ''));
      }
    }
    return this.storeCard(e.name, e.description, this.sourceBadges((e as unknown as Loose).reviewed === true, e.source), meta, [action]);
  }

  private onlineThemeCard(e: ThemeEntryDto): HTMLDivElement {
    const meta = [e.version ? `v${e.version}` : '', e.author, e.size > 0 ? formatBytes(e.size) : ''].filter(Boolean).join(' · ');
    const mine = e.installed || this.bundle.themes.some((x) => x.id === e.id && !x.isBuiltIn);
    let action: HTMLElement;
    if (!mine) {
      action = h('button.nd-btn-primary', { type: 'button', disabled: this.storeBusy }, t('store.install'));
      action.addEventListener('click', () => void this.storeWork(() => installStoreTheme(e)));
    } else if ((this.saved.accent ?? '').toLowerCase() === e.id.toLowerCase()) {
      action = h('span.nd-sub12', null, t('store.theme.inUse'));
    } else {
      action = h('button.nd-btn', { type: 'button' }, t('store.theme.use'));
      action.addEventListener('click', () => {
        this.draft.accent = this.saved.accent = e.id;
        void selectTheme(e.id);
        this.renderPage();
      });
    }
    const badges = this.sourceBadges((e as unknown as Loose).reviewed === true, e.source);
    if (mine) badges.unshift(t('store.installed'));
    const preview = h('div.nd-store-preview');
    if (e.previewUrl) preview.append(h('img', { src: e.previewUrl, alt: '', width: 128, height: 80, loading: 'lazy', draggable: 'false' }));
    else if (e.swatchCss) preview.style.background = e.swatchCss;
    return this.storeCard(e.name, '', badges, meta, [action], preview);
  }

  // ---------------------------------------------------------------- hardware

  private pageHardware(): HTMLElement[] {
    const svc = this.svc;
    const cards = this.bundle.hardwareCards ?? [];
    const models = this.bundle.hardwareModels ?? [];
    const current = cards.find((c) => c.selected) ?? cards.find((c) => c.supported) ?? null;
    const cardName = svc.card || (current?.supported ? current.name : '');
    const found = cardName !== '';
    const manual = svc.manualCard !== '';

    const badge = h('span.nd-set-badge.is-round', null, found ? t('set.card.detectedBadge') : t('set.card.unrecognized'));
    if (found) badge.classList.add('is-success');

    const cardBox = select(
      cards.map((c) => {
        const tag = c.supported ? t('set.card.recognized') : t('set.card.unrecognized');
        const hw = c.id.replace(/^PCI\\/i, '');
        return [c.id, `${c.name || c.id} (${hw}) · ${tag}`] as const;
      }),
      svc.manualCard || current?.id || '',
    );
    cardBox.style.marginTop = '8px';
    const modelBox = select([['', ''], ...models.map((m) => [m.id, m.name] as const)], svc.manualModel);
    modelBox.style.marginTop = '8px';
    const error = h('div.nd-sub12', { style: 'margin-top:6px' }, this.cardError || (cards.length ? '' : t('set.card.nolist')));
    const apply = h('button.nd-btn-primary', { type: 'button' }, t('set.card.apply'));
    apply.addEventListener('click', async () => {
      if (!cardBox.value || !modelBox.value) {
        setText(error, t('set.card.pick'));
        return;
      }
      setText(error, '');
      try {
        await invoke<void>('select_manual_card', { id: cardBox.value, model: modelBox.value });
        this.cardError = t('set.card.applied');
      } catch (err) {
        this.cardError = errorText(err) ? t('set.card.mismatch') : '';
      }
      setText(error, this.cardError);
    });
    const auto = h('button.nd-btn', { type: 'button' }, t('set.card.auto'));
    auto.addEventListener('click', () => {
      setText(error, '');
      void selectManualCard('').catch(() => undefined);
    });
    const manualBox = h(
      'div',
      { style: 'margin-top:10px' },
      h('div.nd-sub12', null, t('set.card.hint')),
      cardBox,
      modelBox,
      h('div.nd-row.nd-gap-8', { style: 'margin-top:10px' }, apply, auto),
      error,
    );
    show(manualBox, !found || manual);

    const statusText = found ? (manual ? f('set.card.manual', cardName) : cardName) : t('set.card.none');

    // Experimental options; ones this service does not support are dimmed.
    const supported = svc.supportedOptions;
    let anyUnsupported = false;
    const option = (key: keyof ServiceFlags & string, label: string): HTMLElement => {
      const r = row(t(label), t(`${label}.short`), toggle(!!svc[key], (on) => ((svc as unknown as Loose)[key] = on), t(label)));
      if (supported && !supported.includes(key)) {
        anyUnsupported = true;
        setEnabled(r, false);
      }
      return r;
    };
    const options = [
      option('dataPlaneAccel', 'set.dataPlaneAccel'),
      rule(),
      option('stationWifi6', 'set.stationWifi6'),
      rule(),
      option('coexPlan', 'set.coexPlan'),
      rule(),
      option('fastUnlock', 'set.fastUnlock'),
      rule(),
      option('highThroughput', 'set.highThroughput'),
      rule(),
      row(
        t('set.pinChannel'),
        t('set.pinChannel.short'),
        select(
          [
            ['0', t('set.pinChannel.auto')],
            ['6', '6'],
            ['44', '44'],
            ['149', '149'],
          ],
          String(svc.pinChannel),
          (v) => (svc.pinChannel = Number(v)),
        ),
      ),
    ];
    const note = h('div.nd-sub12.nd-wrap', { style: 'margin-bottom:10px' }, t('set.optionsUnsupported'));
    show(note, anyUnsupported);

    const report = h('button.nd-btn', { type: 'button' }, t('tray.report'));
    report.addEventListener('click', () => void runDiagnosticReport());

    return [
      card(
        h('div.nd-set-row', null, h('div.nd-set-text', null, h('div.nd-t13s', null, t('set.card'))), badge),
        h('div.nd-wrap.nd-text-2', { style: 'font-size:13px;margin-top:8px' }, statusText),
        manualBox,
      ),
      card(h('div.nd-t13s', { style: 'margin-bottom:10px' }, t('set.experimental')), note, ...options),
      card(row(t('set.diagnostics'), null, report)),
    ];
  }

  // ---------------------------------------------------------------- updates

  private pageUpdates(): HTMLElement[] {
    const d = this.draft;
    const check = h('button.nd-btn', { type: 'button', disabled: this.checking }, t('set.checkNow'));
    check.addEventListener('click', () => void this.checkNow());

    const box = h('div.nd-update-box');
    const u = this.updateStatus;
    if (u) {
      box.classList.toggle('is-warn', u.warn);
      const open = h('button.nd-btn', { type: 'button' }, t('update.openReleases'));
      open.addEventListener('click', () => void openExternal(u.releases ?? RELEASES_PAGE));
      show(open, !!u.releases);
      box.append(h('div.nd-set-row', null, h('div.nd-set-text.nd-update-status', null, u.text), open));
      if (u.progress !== null) {
        const bar = h('div.nd-progress', null, h('div.nd-progress-fill'));
        if (u.progress < 0) bar.classList.add('is-indeterminate');
        else bar.style.setProperty('--p', String(u.progress));
        box.append(bar);
      }
    }
    show(box, !!u);

    const mirrors = this.extras().updateMirrors ?? UPDATE_MIRRORS;
    const sources: [string, string][] = [
      ['auto', t('set.updateSource.auto')],
      ['github', t('set.updateSource.github')],
      ...mirrors.map((m, i): [string, string] => [m, f('set.updateSource.mirror', i + 1)]),
    ];
    if (d.updateSource && !sources.some(([v]) => v === d.updateSource)) sources.push([d.updateSource, d.updateSource]);

    const version = this.bundle.version ? `windrop ${this.bundle.version}` : 'windrop';
    return [
      card(
        h(
          'div.nd-set-row',
          null,
          h('div.nd-set-text', null, h('div', { style: 'font-size:14px;font-weight:600' }, version), h('div.nd-sub12', null, 'Windows 10 / 11 x64')),
          check,
        ),
        box,
        rule(),
        row(t('set.checkUpdates'), null, toggle(d.checkUpdates, (on) => (d.checkUpdates = on), t('set.checkUpdates'))),
        h('div', { style: 'height:12px' }),
        row(t('set.previewUpdates'), t('set.updates.hint'), toggle(d.previewUpdates, (on) => (d.previewUpdates = on), t('set.previewUpdates'))),
        h('div', { style: 'height:12px' }),
        row(t('set.updateSource'), t('set.updateSourceHint'), select(sources, d.updateSource || 'auto', (v) => (d.updateSource = v))),
        rule(),
        row(t('set.deleteInstaller'), t('set.deleteInstallerHint'), toggle(d.deleteInstallerAfterInstall, (on) => (d.deleteInstallerAfterInstall = on), t('set.deleteInstaller'))),
        rule(),
        row(
          t('set.updateLaunch'),
          t('set.updateLaunchHint'),
          segments(
            [
              ['window', t('set.updateLaunch.window')],
              ['background', t('set.updateLaunch.tray')],
            ],
            d.updateLaunch === 'background' ? 'background' : 'window',
            (v) => (d.updateLaunch = v),
          ).el,
        ),
      ),
    ];
  }

  private async checkNow(): Promise<void> {
    this.checking = true;
    this.updateStatus = { text: t('update.checking'), warn: false, progress: null, releases: null };
    this.renderPage();
    try {
      // The choices on this page count for the check, as in the WPF window.
      await saveSettingsPatch({
        previewUpdates: this.draft.previewUpdates,
        deleteInstallerAfterInstall: this.draft.deleteInstallerAfterInstall,
        updateLaunch: this.draft.updateLaunch,
      }).catch(() => undefined);
      const res = await checkForUpdates(true);
      if (res.error) {
        this.updateStatus = {
          text: res.release ? f('update.checkFailedFound', res.release.version) : `${t('update.checkFailed')}: ${res.error}`,
          warn: true,
          progress: null,
          releases: res.release?.url || RELEASES_PAGE,
        };
        return;
      }
      if (!res.available || !res.release) {
        this.updateStatus = { text: t('update.none'), warn: false, progress: null, releases: null };
        return;
      }
      const release: ReleaseDto = res.release;
      this.updateStatus = { text: f('update.found', release.version), warn: false, progress: -1, releases: null };
      this.renderPage();
      try {
        await downloadAndInstallUpdate(release);
      } catch (err) {
        this.updateStatus = { text: `${t('update.failed')}: ${errorText(err)}`, warn: true, progress: null, releases: release.url || RELEASES_PAGE };
      }
    } catch (err) {
      this.updateStatus = { text: `${t('update.checkFailed')}: ${errorText(err)}`, warn: true, progress: null, releases: RELEASES_PAGE };
    } finally {
      this.checking = false;
      if (!this.gone && this.tab === 'updates') this.renderPage();
    }
  }

  // ---------------------------------------------------------------- save

  private patchOf(s: SettingsDto): Record<string, unknown> {
    return {
      deviceName: (s.deviceName ?? '').trim(),
      customSaveFolder: s.customSaveFolder,
      autoAcceptMode: s.autoAcceptMode,
      ask: s.autoAcceptMode !== 'everyone',
      mediaFormat: s.mediaFormat,
      autoConvertHeic: s.autoConvertHeic,
      autoCopyReceivedText: s.autoCopyReceivedText,
      sortFolderLanguage: s.sortFolderLanguage || 'auto',
      sortReceivedFiles: s.sortReceivedFiles,
      preserveTimestamps: s.preserveTimestamps,
      startWithWindows: s.startWithWindows,
      appleIdOn: s.appleIdOn,
      receive: s.receive,
      appleIdClientInfo: (s.appleIdClientInfo ?? '').trim(),
      appleIdUserAgent: (s.appleIdUserAgent ?? '').trim(),
      mtaOn: s.mtaOn,
      localSendOn: s.localSendOn,
      quickShareOn: s.quickShareOn,
      huaweiShareOn: s.huaweiShareOn,
      xiaomiShareOn: s.xiaomiShareOn,
      xiaomiMode: s.xiaomiMode || 'account',
      relayOn: s.relayOn,
      mtaRelayKeepLocal: s.mtaRelayKeepLocal,
      hotkey: s.hotkey,
      hotkeyKeys: s.hotkeyKeys,
      showTransferSpeed: s.showTransferSpeed,
      finderLook: s.finderLook,
      dragFloatWindow: s.dragFloatWindow,
      dragFloatDock: s.dragFloatDock,
      checkUpdates: s.checkUpdates,
      previewUpdates: s.previewUpdates,
      updateSource: s.updateSource || 'auto',
      deleteInstallerAfterInstall: s.deleteInstallerAfterInstall,
      updateLaunch: s.updateLaunch,
      language: s.language || 'auto',
      alwaysAccept: s.alwaysAccept ?? [],
      hubIcon: s.hubIcon,
      trayIcon: s.trayIcon,
      accent: s.accent ?? '',
    };
  }

  private patch(): Record<string, unknown> {
    const d = this.draft;
    d.alwaysAccept = [...this.trusted];
    d.hotkeyKeys = this.hotkeyKeys;
    d.relayRules = this.relayRules.map((r) => ({ from: serializeEnd(r.from), to: serializeEnd(r.to) }));
    // Contacts Only needs an identity (AppleIdentity.Present).
    if (!d.appleIdOn || !this.bundle.appleIdentity?.signedIn) d.receive = d.receive === 'off' ? 'off' : 'everyone';
    return this.patchOf(d);
  }

  private async save(): Promise<void> {
    const patch = this.patch();
    patch.relayRules = this.draft.relayRules;
    patch.warmStandby = this.warmStandby;
    if (this.dockEdited) {
      patch.dragFloatAnchor = -1;
      patch.dragFloatX = -1;
      patch.dragFloatY = -1;
    }
    // The service's tuning switches: only the ones that changed (A.Service.SetX).
    const service: Record<string, unknown> = {};
    for (const key of ['keepWindowsMac', 'quickReleaseOnDemand', 'idleSeconds', 'fastUnlock', 'coexPlan', 'highThroughput', 'dataPlaneAccel', 'stationWifi6', 'pinChannel'] as const) {
      if (this.svc[key] !== this.svcSaved[key]) service[key] = this.svc[key];
    }
    if (Object.keys(service).length) patch.service = service;

    this.saveButton.disabled = true;
    const languageChanged = patch.language !== (this.saved.language || 'auto');
    try {
      const res = await saveSettingsPatch(patch);
      await Promise.all([
        setRelayRules(this.draft.relayRules).catch(() => undefined),
        setDefaultTargets(this.defaultTargets).catch(() => undefined),
      ]);
      if (this.modeEdited && this.svc.mode !== this.svcSaved.mode) await selectQuickMode(this.svc.mode);
      this.modeEdited = false;
      this.dockEdited = false;
      this.svcSaved = { ...this.svc };
      this.saved = structuredClone(this.draft);
      if (languageChanged) {
        this.close();
        return;
      }
      if (!res.saved) this.say(`✕ ${t('store.failed')}`, 'error');
      else if (res.hotkeyTaken) this.say(f('set.hotkeyTaken', showHotkey(this.hotkeyKeys)), 'warn', 4000);
      else this.say(`✓ ${t('set.saved')}`);
    } catch (err) {
      this.say(`✕ ${errorText(err) || t('store.failed')}`, 'error', 4000);
    } finally {
      this.saveButton.disabled = false;
    }
  }
}

/** StoreCatalog.NormalizeRepo: "owner/repo" from a GitHub URL or the bare pair. */
function normalizeRepo(text: string): string | null {
  let s = text.trim().replace(/\.git$/i, '').replace(/\/+$/, '');
  s = s.replace(/^https?:\/\/(www\.)?github\.com\//i, '');
  return /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(s) ? s : null;
}

async function openExternal(url: string): Promise<void> {
  try {
    await invoke<void>('open_url', { url });
  } catch {
    window.open(url, '_blank', 'noopener');
  }
}

/** Mounts the settings view into `root` (replacing its content). */
export function mountSettingsView(root: HTMLElement, state: AppStateDto, opts?: SettingsViewOptions): SettingsView {
  const v = new SettingsView(state, opts);
  root.replaceChildren(v.el);
  return v;
}
