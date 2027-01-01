// SPDX-License-Identifier: GPL-2.0-only
// The main window (MainWindow.xaml, 420 px wide): its own title bar (AirDrop
// mark with who may send, status pill with the quick controls, Wi-Fi,
// settings), a newer-version bar and plugin bars, nearby devices, the files to
// send, what came in lately, and where it is saved.

import '../styles/views.css';
import { airDropMarkSvg, catMarkSvg, iconSvg } from '../components/icons';
import { RadarView } from '../components/RadarView';
import { currentWindowAction, h, setText, show, svgEl } from '../lib/dom';
import { f, fileNameFromPath, localeCode, onLocaleChange, t } from '../lib/i18n';
import {
  addStagedFiles,
  browseSaveFolder,
  canPasteClipboard,
  checkForUpdates,
  clearStagedFiles,
  copyHistoryItem,
  downloadAndInstallUpdate,
  listen,
  openHistoryItem,
  openSaveFolder,
  openWindow,
  pasteFromClipboard,
  pickFilesToSend,
  pluginUiAction,
  removeStagedFile,
  runDiagnosticReport,
  saveSettingsPatch,
  selectQuickMode,
  setDiscoverable,
  setReceiveMode,
  skipVersion,
  type UnlistenFn,
} from '../lib/tauri';
import { onThemeChange } from '../lib/theme';
import { ND_EVENTS, type AppStateDto, type DropHoverDto, type QuickMode, type ReceiveMode, type TransferRecordDto } from '../types/ipc';

export interface MainViewOptions {
  onOpenSettings?: (tab: string) => void;
}

/** The words and dot colour of a state (the design's status pill). */
export function statusOf(air: string): { label: string; dot: string } {
  switch (air) {
    case 'ready':
      return { label: t('pill.ready'), dot: '--nd-success' };
    case 'starting':
      return { label: t('status.starting'), dot: '--nd-warn' };
    case 'standby':
      return { label: t('pill.standby'), dot: '--nd-text-3' };
    case 'off':
      return { label: t('pill.off'), dot: '--nd-text-3' };
    case 'error':
      return { label: t('status.error'), dot: '--nd-error' };
    case 'no_adapter':
      return { label: t('radar.noCard'), dot: '--nd-warn' };
    default:
      return { label: t('status.noService'), dot: '--nd-error' };
  }
}

/** Who may send to this PC: off, Contacts Only or everyone (AppleIdentity.Receiving). */
export function receivingMode(s: AppStateDto): ReceiveMode {
  if (!s.model.allow || s.settings.receive === 'off') return 'off';
  return s.settings.receive === 'contacts' && s.settings.appleIdOn ? 'contacts' : 'everyone';
}

const FAILED = new Set(['failed', 'declined', 'cancelled']);

// ------------------------------------------------------------------ popups

interface Popup {
  el: HTMLDivElement;
  close(): void;
}

/** A `.nd-popup` under an anchor (WPF Popup, StaysOpen=False). */
function openPopup(anchor: HTMLElement, content: HTMLElement, onClose: () => void): Popup {
  const el = h('div.nd-popup.nd-main-popup', { role: 'dialog' });
  el.append(content);
  document.body.append(el);
  const r = anchor.getBoundingClientRect();
  const vw = document.documentElement.clientWidth;
  const vh = document.documentElement.clientHeight;
  const left = Math.max(8, Math.min(r.left, vw - el.offsetWidth - 8));
  let top = r.bottom + 6;
  if (top + el.offsetHeight > vh - 8) top = Math.max(8, vh - el.offsetHeight - 8);
  el.style.left = `${Math.round(left)}px`;
  el.style.top = `${Math.round(top)}px`;

  const onDown = (ev: PointerEvent) => {
    const target = ev.target as Node;
    if (!el.contains(target) && !anchor.contains(target)) close();
  };
  const onKey = (ev: KeyboardEvent) => {
    if (ev.key === 'Escape') {
      ev.preventDefault();
      close();
    }
  };
  document.addEventListener('pointerdown', onDown, true);
  document.addEventListener('keydown', onKey, true);
  window.addEventListener('blur', close);
  let closed = false;
  function close() {
    if (closed) return;
    closed = true;
    document.removeEventListener('pointerdown', onDown, true);
    document.removeEventListener('keydown', onKey, true);
    window.removeEventListener('blur', close);
    el.remove();
    onClose();
  }
  return { el, close };
}

function radioRow(label: string, checked: boolean, onPick: () => void, chosenBg = false): HTMLButtonElement {
  const b = h('button.nd-radio-row', { type: 'button', role: 'radio', 'aria-checked': String(checked) }, h('span', null, label));
  b.classList.toggle('is-checked', checked);
  b.classList.toggle('is-chosen-bg', chosenBg);
  b.addEventListener('click', onPick);
  return b;
}

function toggle(checked: boolean, onChange: (on: boolean) => void, label: string): HTMLInputElement {
  const input = h('input.nd-toggle', { type: 'checkbox', role: 'switch', 'aria-label': label });
  input.checked = checked;
  input.addEventListener('change', () => onChange(input.checked));
  return input;
}

// ------------------------------------------------------------------ the view

export class MainView {
  readonly el: HTMLDivElement;
  readonly radar: RadarView;
  private state: AppStateDto;
  private readonly opts: MainViewOptions;

  // title bar
  private readonly markButton: HTMLButtonElement;
  private readonly mark: HTMLSpanElement;
  private readonly pill: HTMLButtonElement;
  private readonly pillDot: HTMLSpanElement;
  private readonly pillText: HTMLSpanElement;
  private readonly wifiText: HTMLSpanElement;
  private readonly settingsButton: HTMLButtonElement;
  private readonly closeButton: HTMLButtonElement;
  // bars
  private readonly updateBar: HTMLDivElement;
  private readonly updateText: HTMLDivElement;
  private readonly updateNow: HTMLButtonElement;
  private readonly updateLater: HTMLButtonElement;
  private readonly pluginBars: HTMLDivElement;
  private updateError = '';
  // files
  private readonly well: HTMLDivElement;
  private readonly dropHint: HTMLDivElement;
  private readonly addButton: HTMLButtonElement;
  private readonly pasteButton: HTMLButtonElement;
  private readonly clearButton: HTMLButtonElement;
  private readonly filesRow: HTMLDivElement;
  private readonly chips: HTMLDivElement;
  private readonly filesCount: HTMLDivElement;
  // recent
  private readonly recentTabs: { received: HTMLButtonElement; sent: HTMLButtonElement };
  private readonly allHistory: HTMLButtonElement;
  private readonly recentNone: HTMLDivElement;
  private readonly recentList: HTMLDivElement;
  private recentSent = false;
  // footer
  private readonly folderText: HTMLSpanElement;
  private readonly changeLink: HTMLButtonElement;
  private readonly openFolderLink: HTMLButtonElement;

  private popup: Popup | null = null;
  private popupKind: 'receive' | 'status' | null = null;
  private filesKey = '';
  private readonly cleanups: (() => void)[] = [];

  constructor(state: AppStateDto, opts: MainViewOptions = {}) {
    this.state = state;
    this.opts = opts;
    this.el = h('div.nd-window');
    const view = h('div.nd-view', { 'data-view': 'main' });
    this.el.append(view);

    // ---- title bar
    const macDots = h('div.nd-mac-dots');
    const dot = (cls: string, label: string, action: () => void, enabled = true) => {
      const b = h(`button.nd-mac-dot.${cls}`, { type: 'button', 'aria-label': label, disabled: !enabled });
      b.addEventListener('click', action);
      return b;
    };
    macDots.append(
      dot('is-close', 'Close', () => this.shut()),
      dot('is-min', 'Minimize', () => this.shut()),
      dot('is-max', 'Zoom', () => undefined, false),
    );

    // The AirDrop mark: who can send to this PC (off, contacts, everyone), as on an iPhone.
    this.mark = h('span.nd-brand-mark.nd-center');
    this.mark.append(svgEl(airDropMarkSvg('currentColor', 17)));
    this.markButton = h('button.nd-btn-title.nd-main-mark', { type: 'button', 'aria-haspopup': 'dialog' }, this.mark);
    this.markButton.addEventListener('click', () => this.toggleReceivePopup());
    const cat = h('span.nd-main-cat.nd-cat-only');
    cat.append(svgEl(catMarkSvg(18)));
    const brand = h('span.nd-main-brand', null, 'windrop');

    this.pillDot = h('span.nd-status-dot');
    this.pillText = h('span.nd-ellipsis');
    this.pill = h('button.nd-status-pill', { type: 'button', 'aria-haspopup': 'dialog' }, this.pillDot, this.pillText);
    this.pill.append(svgEl(iconSvg('chevron-down', 8)));
    this.pill.addEventListener('click', () => this.toggleStatusPopup());

    this.wifiText = h('span.nd-wifi-ssid');
    const wifiButton = h('button.nd-btn-title.nd-wifi-btn', { type: 'button', title: 'Wi-Fi' });
    wifiButton.append(svgEl(iconSvg('wifi', 13)), this.wifiText);
    wifiButton.addEventListener('click', () => void openWindow('wifi'));
    this.settingsButton = h('button.nd-btn-title', { type: 'button' });
    this.settingsButton.append(svgEl(iconSvg('settings', 14)));
    this.settingsButton.addEventListener('click', () => this.openSettings('general'));
    this.closeButton = h('button.nd-btn-title.is-close.nd-win-caption', { type: 'button', 'aria-label': 'Close' });
    this.closeButton.append(svgEl(iconSvg('close', 10)));
    this.closeButton.addEventListener('click', () => this.shut());

    const titlebar = h(
      'header.nd-titlebar',
      { 'data-tauri-drag-region': '' },
      macDots,
      h('div.nd-main-left', { 'data-tauri-drag-region': '' }, this.markButton, cat, brand, this.pill),
      h(
        'div.nd-main-right',
        null,
        wifiButton,
        this.settingsButton,
        h('span.nd-title-sep.nd-win-caption'),
        this.closeButton,
      ),
    );

    // ---- update bar + plugin bars
    this.updateText = h('div.nd-update-text.nd-ellipsis');
    this.updateNow = h('button.nd-btn-primary', { type: 'button' });
    this.updateNow.addEventListener('click', () => void this.installUpdate());
    this.updateLater = h('button.nd-btn', { type: 'button' });
    this.updateLater.addEventListener('click', () => {
      if (this.state.model.update) void skipVersion(this.state.model.update);
      show(this.updateBar, false);
    });
    this.updateBar = h(
      'div.nd-update-bar',
      { hidden: true },
      this.updateText,
      h('div.nd-row.nd-gap-6.nd-none', null, this.updateNow, this.updateLater),
    );
    this.pluginBars = h('div.nd-col', { hidden: true });
    const bars = h('div.nd-main-bars', null, this.updateBar, this.pluginBars);

    // ---- content
    this.radar = new RadarView(state, { onOpenSettings: (tab) => this.openSettings(tab) });

    // Files to send: dashed while empty.
    this.dropHint = h('div.nd-files-hint.nd-wrap');
    this.addButton = h('button.nd-btn', { type: 'button' });
    this.addButton.addEventListener('click', () => void this.addFiles());
    this.pasteButton = h('button.nd-btn', { type: 'button', title: 'Ctrl+V', disabled: true });
    this.pasteButton.addEventListener('click', () => void this.paste());
    this.clearButton = h('button.nd-btn-quiet', { type: 'button' });
    this.clearButton.addEventListener('click', () => void clearStagedFiles());
    this.chips = h('div.nd-files-chips');
    this.filesCount = h('div.nd-dim11');
    this.filesRow = h('div.nd-files-row', null, this.chips, this.filesCount);
    this.well = h(
      'div.nd-drop-well.nd-main-files',
      { 'data-drop-zone': 'files' },
      h(
        'div.nd-files-head',
        null,
        svgEl(iconSvg('file', 16)),
        this.dropHint,
        h('div.nd-files-actions', null, this.addButton, this.pasteButton, this.clearButton),
      ),
      this.filesRow,
    );

    // Recent transfers: received / sent switcher + all history link.
    const seg = (sent: boolean) => {
      const b = h('button.nd-segment', { type: 'button', role: 'radio' });
      b.addEventListener('click', () => {
        this.recentSent = sent;
        this.renderRecent();
      });
      return b;
    };
    this.recentTabs = { received: seg(false), sent: seg(true) };
    this.allHistory = h('button.nd-btn-link', { type: 'button' });
    this.allHistory.addEventListener('click', () => void openWindow('history'));
    this.recentNone = h('div.nd-dim11.nd-recent-none.nd-wrap');
    this.recentList = h('div.nd-recent-list');
    const recentHead = h(
      'div.nd-recent-head',
      null,
      h('div.nd-segment-box', { role: 'radiogroup' }, this.recentTabs.received, this.recentTabs.sent),
      this.allHistory,
    );

    const content = h('div.nd-main-content', null, this.radar.el, this.well, recentHead, this.recentNone, this.recentList);
    const scroll = h('div.nd-main-scroll.nd-scroll', null, content);

    // ---- footer: where received files go
    this.folderText = h('span.nd-ellipsis');
    this.folderText.style.maxWidth = '200px';
    this.changeLink = h('button.nd-btn-link', { type: 'button' });
    this.changeLink.addEventListener('click', () => void this.changeFolder());
    this.openFolderLink = h('button.nd-btn-link', { type: 'button' });
    this.openFolderLink.addEventListener('click', () => void openSaveFolder());
    const footer = h(
      'footer.nd-view-footer.nd-main-footer',
      null,
      h('div.nd-footer-folder', null, svgEl(iconSvg('folder', 13)), this.folderText),
      h('div.nd-footer-links', null, this.changeLink, this.openFolderLink),
    );

    view.append(titlebar, bars, scroll, footer);

    // ---- wiring
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key !== 'v' && ev.key !== 'V') return;
      if (!ev.ctrlKey || ev.altKey || ev.shiftKey || ev.metaKey) return;
      const tgt = ev.target as HTMLElement | null;
      if (tgt?.closest('input, textarea, [contenteditable="true"]')) return;
      ev.preventDefault();
      void this.paste();
    };
    const onFocus = () => this.refreshPaste();
    document.addEventListener('keydown', onKey);
    window.addEventListener('focus', onFocus);
    this.cleanups.push(
      () => document.removeEventListener('keydown', onKey),
      () => window.removeEventListener('focus', onFocus),
      onLocaleChange(() => this.update(this.state)),
      onThemeChange(() => this.update(this.state)),
    );
    let unlisten: UnlistenFn | null = null;
    let gone = false;
    void listen(ND_EVENTS.dropHover, (p) => this.handleDropHover(p)).then((u) => {
      if (gone) u();
      else unlisten = u;
    });
    this.cleanups.push(() => {
      gone = true;
      unlisten?.();
    });

    this.refreshPaste();
    this.update(state);
  }

  // ---------------------------------------------------------------- public

  update(state: AppStateDto): void {
    this.state = state;
    const m = state.model;

    // Title bar.
    const { label, dot } = statusOf(String(m.air));
    setText(this.pillText, label);
    this.pillDot.style.setProperty('--dot', `var(${dot})`);
    this.pill.title = m.air === 'ready' ? f('status.on', m.channel) : label;
    setText(this.wifiText, m.ssid || 'Wi-Fi');
    const mode = receivingMode(state);
    this.markButton.classList.toggle('is-off', mode === 'off');
    this.markButton.title = `${t('recv.title')}: ${t(mode === 'off' ? 'recv.off' : mode === 'contacts' ? 'aid.contacts' : 'recv.everyone')}`;
    this.markButton.setAttribute('aria-label', t('recv.title'));
    // Theme brand art: base.css paints it into .nd-brand-mark and hides the drawn mark.
    this.settingsButton.title = t('main.settings');
    this.settingsButton.setAttribute('aria-label', t('main.settings'));

    // Update bar.
    show(this.updateBar, !!m.update);
    setText(
      this.updateText,
      this.updateError || f(m.updatePreview ? 'update.barPreview' : 'update.bar', m.update),
    );
    this.updateText.title = this.updateText.textContent ?? '';
    setText(this.updateNow, t('update.now'));
    setText(this.updateLater, t('update.later'));

    this.renderPluginBars();
    this.radar.update(state);
    this.renderFiles();
    this.renderRecent();

    setText(this.folderText, `${t('main.saveTo')} ${state.settings.saveFolder}`);
    this.folderText.title = state.settings.saveFolder;
    setText(this.changeLink, t('main.change'));
    setText(this.openFolderLink, t('main.openFolder'));

    // Keep an open popup in step.
    if (this.popupKind === 'status') this.fillStatusPopup();
    else if (this.popupKind === 'receive') this.fillReceivePopup();
  }

  /** nd://drop-hover: a device under the pointer, else the files well. */
  handleDropHover(p: DropHoverDto): void {
    const device = this.radar.setDropHover(p.x, p.y, p.active);
    let overWell = false;
    if (p.active && !device) {
      const hit = document.elementFromPoint(p.x, p.y);
      overWell = !!hit && this.el.contains(hit);
    }
    if (overWell) this.well.setAttribute('data-drop-hover', 'true');
    else this.well.removeAttribute('data-drop-hover');
  }

  destroy(): void {
    this.popup?.close();
    for (const c of this.cleanups) c();
    this.radar.destroy();
    this.el.remove();
  }

  // ---------------------------------------------------------------- title bar actions

  private openSettings(tab: string): void {
    if (this.opts.onOpenSettings) this.opts.onOpenSettings(tab);
    else void openWindow('settings', tab);
  }

  /** The panel goes away (it is kept, with what it shows). */
  private shut(): void {
    this.popup?.close();
    void currentWindowAction('hide');
  }

  private toggleReceivePopup(): void {
    if (this.popupKind === 'receive') {
      this.popup?.close();
      return;
    }
    this.popup?.close();
    const box = h('div');
    this.popupKind = 'receive';
    this.popup = openPopup(this.markButton, box, () => {
      this.popup = null;
      this.popupKind = null;
    });
    this.fillReceivePopup();
  }

  private fillReceivePopup(): void {
    const box = this.popup?.el.firstElementChild as HTMLElement | null;
    if (!box) return;
    const s = this.state.settings;
    const mode = receivingMode(this.state);
    // Contacts Only shows once the experimental Apple ID switch is on.
    const choices: [ReceiveMode, string][] = s.appleIdOn
      ? [
          ['off', t('recv.off')],
          ['contacts', t('aid.contacts')],
          ['everyone', t('recv.everyone')],
        ]
      : [
          ['off', t('recv.off')],
          ['everyone', t('recv.everyone')],
        ];
    const list = h('div.nd-col');
    for (const [key, text] of choices) {
      list.append(
        radioRow(
          text,
          mode === key,
          () => {
            this.popup?.close();
            if (key === 'off') void setReceiveMode('off');
            else {
              if (!this.state.model.allow) void setDiscoverable(true);
              void setReceiveMode(key);
            }
          },
          true,
        ),
      );
    }
    const tip = s.appleIdOn ? '' : t('recv.enableHint');
    const tipEl = h('div.nd-dim11.nd-wrap', { style: 'margin-top:6px' }, tip);
    show(tipEl, !!tip);
    box.replaceChildren(h('div.nd-popup-title', null, t('recv.title')), list, tipEl);
  }

  private toggleStatusPopup(): void {
    if (this.popupKind === 'status') {
      this.popup?.close();
      return;
    }
    this.popup?.close();
    const box = h('div');
    this.popupKind = 'status';
    this.pill.setAttribute('aria-expanded', 'true');
    this.popup = openPopup(this.pill, box, () => {
      this.popup = null;
      this.popupKind = null;
      this.pill.setAttribute('aria-expanded', 'false');
    });
    this.fillStatusPopup();
  }

  /** Allow receiving, auto-accept, relay, the network mode and the channel. */
  private fillStatusPopup(): void {
    const box = this.popup?.el.firstElementChild as HTMLElement | null;
    if (!box) return;
    const s = this.state.settings;
    const m = this.state.model;

    const allow = h(
      'div.nd-popup-row',
      null,
      h('div.nd-popup-text', null, h('span.nd-popup-label', null, t('tray.receive'))),
      toggle(m.allow, (on) => void setDiscoverable(on), t('tray.receive')),
    );

    const autoMode = s.autoAcceptMode;
    const autoSub = t(
      autoMode === 'everyone' ? 'set.autoAccept.everyone' : autoMode === 'contacts' ? 'set.autoAccept.contacts' : 'set.autoAccept.off',
    );
    const auto = h(
      'div.nd-popup-row',
      null,
      h(
        'div.nd-popup-text',
        null,
        h('span.nd-popup-label', null, t('tray.autoAccept')),
        h('span.nd-dim11.nd-ellipsis', { title: autoSub }, autoSub),
      ),
      toggle(autoMode !== 'off', (on) => void saveSettingsPatch({ autoAcceptMode: on ? 'everyone' : 'off' }).catch(() => undefined), t('tray.autoAccept')),
    );

    const rows: HTMLElement[] = [allow, auto];
    const rules = s.relayRules ?? [];
    if (rules.length > 0) {
      const first = rules[0]!;
      const pair = rules.length === 1 ? `${first.from} → ${first.to}` : f('relay.rulesCount', rules.length);
      rows.push(
        h(
          'div.nd-popup-row',
          null,
          h(
            'div.nd-popup-text',
            null,
            h('span.nd-popup-label', null, t('tray.mtaRelay')),
            h('span.nd-dim11.nd-ellipsis', { title: pair }, pair),
          ),
          toggle(s.relayOn, (on) => void saveSettingsPatch({ relayOn: on }).catch(() => undefined), t('tray.mtaRelay')),
        ),
      );
    }

    const modes = h('div.nd-col', { role: 'radiogroup' });
    const shown = m.mode;
    for (const [key, label] of [
      ['concurrent', 'mode.concurrent.short'],
      ['dedicated', 'mode.dedicated.short'],
      ['ondemand', 'mode.ondemand.short'],
      ['off', 'mode.off.short'],
    ] as [QuickMode, string][]) {
      modes.append(radioRow(t(label), shown === key, () => void selectQuickMode(key)));
    }

    const channel = m.modeChanging
      ? t('mode.switching')
      : m.modeNotice
        ? m.modeNotice
        : m.air === 'ready'
          ? f('status.on', m.channel)
          : statusOf(String(m.air)).label;
    const report = h('button.nd-btn-link', { type: 'button' }, t('tray.report'));
    report.addEventListener('click', () => {
      this.popup?.close();
      void runDiagnosticReport();
    });

    box.replaceChildren(
      ...rows,
      h('hr.nd-rule'),
      h('div.nd-dim11', { style: 'margin-bottom:4px' }, t('tray.mode')),
      modes,
      h('hr.nd-rule'),
      h('div.nd-popup-foot', null, h('div.nd-dim11.nd-wrap', null, channel), report),
    );
  }

  // ---------------------------------------------------------------- bars

  private async installUpdate(): Promise<void> {
    this.updateNow.disabled = true;
    this.updateLater.disabled = true;
    this.updateError = '';
    try {
      const check = await checkForUpdates(false);
      if (!check.release) throw new Error(check.error || t('update.none'));
      await downloadAndInstallUpdate(check.release);
    } catch (err) {
      this.updateError = `${t('update.failed')}: ${err instanceof Error ? err.message : String(err)}`;
    } finally {
      this.updateNow.disabled = false;
      this.updateLater.disabled = false;
      this.update(this.state);
    }
  }

  /** Each plugin's interactive status/action bar (permission "ui-bar"). */
  private renderPluginBars(): void {
    const bars = this.state.pluginBars ?? [];
    show(this.pluginBars, bars.length > 0);
    this.pluginBars.replaceChildren(
      ...bars.map((bar) => {
        const text = h('div.nd-plugin-bar-text.nd-ellipsis', null, h('b', null, bar.pluginName));
        if (bar.text) text.append(h('span.nd-text-3', null, ' · '), h('span.nd-text-2', null, bar.text));
        text.title = bar.text ? `${bar.pluginName} — ${bar.text}` : bar.pluginName;
        const actions = h('div.nd-plugin-bar-actions');
        for (const a of bar.actions) {
          const b = h(a.primary ? 'button.nd-btn-primary' : 'button.nd-btn', { type: 'button', disabled: !a.enabled }, a.label);
          b.addEventListener('click', () => void pluginUiAction(bar.pluginId, 'bar', a.id));
          actions.append(b);
        }
        const row = h('div.nd-plugin-bar', { 'data-tone': bar.tone || 'neutral' }, h('span.nd-plugin-dot'), text);
        if (bar.actions.length) row.append(actions);
        return row;
      }),
    );
  }

  // ---------------------------------------------------------------- files

  private renderFiles(): void {
    const files = this.state.files ?? [];
    const n = files.length;
    this.well.classList.toggle('has-files', n > 0);
    setText(this.dropHint, t('main.dropHint'));
    setText(this.addButton, t('main.add'));
    setText(this.pasteButton, t('main.paste'));
    setText(this.clearButton, t('main.clear'));
    show(this.clearButton, n > 0);
    show(this.filesRow, n > 0);
    setText(this.filesCount, f('main.count', n));
    const key = files.join('\n');
    if (key === this.filesKey) return;
    this.filesKey = key;
    this.chips.replaceChildren(
      ...files.map((path, i) => {
        const remove = h('button.nd-btn-title', { type: 'button', 'aria-label': 'Remove' });
        remove.append(svgEl(iconSvg('dismiss', 9)));
        remove.addEventListener('click', () => void removeStagedFile(i));
        return h('div.nd-file-chip', { title: path }, h('span.nd-file-name', null, fileNameFromPath(path)), remove);
      }),
    );
  }

  private async addFiles(): Promise<void> {
    try {
      const picked = await pickFilesToSend();
      if (picked.length) await addStagedFiles(picked);
    } catch {
      /* outside Tauri, or the dialog failed */
    }
  }

  private refreshPaste(): void {
    canPasteClipboard()
      .then((ok) => (this.pasteButton.disabled = !ok))
      .catch(() => (this.pasteButton.disabled = true));
  }

  private async paste(): Promise<void> {
    try {
      const items = await pasteFromClipboard();
      if (items.length) await addStagedFiles(items);
    } catch {
      /* nothing to paste */
    }
    this.refreshPaste();
  }

  private async changeFolder(): Promise<void> {
    try {
      const folder = await browseSaveFolder();
      if (folder) await saveSettingsPatch({ saveFolder: folder });
    } catch {
      /* cancelled */
    }
  }

  // ---------------------------------------------------------------- recent transfers

  private renderRecent(): void {
    const sent = this.recentSent;
    setText(this.recentTabs.received, t('main.received'));
    setText(this.recentTabs.sent, t('main.sent'));
    for (const [b, on] of [
      [this.recentTabs.received, !sent],
      [this.recentTabs.sent, sent],
    ] as const) {
      b.classList.toggle('is-checked', on);
      b.setAttribute('aria-checked', String(on));
    }
    setText(this.allHistory, t('main.allHistory'));
    const shown = (this.state.history ?? []).filter((r) => r.direction === (sent ? 'sent' : 'received')).slice(0, 3);
    setText(this.recentNone, t(sent ? 'main.sentNone' : 'main.receivedNone'));
    show(this.recentNone, shown.length === 0);
    this.recentList.replaceChildren(...shown.map((r) => this.recentCard(r)));
  }

  private recentCard(r: TransferRecordDto): HTMLElement {
    const failed = FAILED.has(r.status);
    const isLink = !!r.url && r.paths.length === 0;
    const canAct = !failed && (r.paths.length > 0 || !!r.url);
    const glyph = failed ? 'error' : isLink ? 'link' : r.direction === 'sent' ? 'sent' : 'received';
    const peer = r.peer || t('dev.someone');
    const tail = failed ? t('main.incomplete') : whenText(r.when);

    const card = h('div.nd-card.nd-recent-card');
    card.classList.toggle('is-failed', failed);
    card.title = [peer, r.name, tail, failed ? r.error : ''].filter(Boolean).join(' · ');
    const icon = svgEl(iconSvg(glyph, 14));
    icon.classList.add('nd-recent-glyph');
    const text = h(
      'div.nd-recent-text.nd-ellipsis',
      null,
      h('b', null, peer),
      h('span.nd-sep', null, ' · '),
      h('span.nd-recent-name', null, r.name),
      h('span.nd-sep', null, ' · '),
      h('span.nd-recent-tail', null, tail),
    );
    card.append(icon, text);
    if (canAct) {
      const copy = h('button.nd-btn-title', { type: 'button', title: t(isLink ? 'hist.copyLink' : 'hist.copy') });
      copy.append(svgEl(iconSvg('copy', 12)));
      copy.addEventListener('click', () => {
        void copyHistoryItem(r.id);
        copy.replaceChildren(svgEl(iconSvg('check', 12)));
        window.setTimeout(() => copy.replaceChildren(svgEl(iconSvg('copy', 12))), 1200);
      });
      const open = h('button.nd-btn', { type: 'button' }, t(isLink ? 'hist.openLink' : 'main.open'));
      open.addEventListener('click', () => void openHistoryItem(r.id));
      card.append(h('div.nd-recent-actions', null, copy, open));
    }
    return card;
  }
}

/** "14:05" today, "Mon 14:05" this week, else a short date. */
export function whenText(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const loc = (() => {
    try {
      return Intl.getCanonicalLocales(localeCode())[0] ?? 'en';
    } catch {
      return 'en';
    }
  })();
  const now = new Date();
  const time = new Intl.DateTimeFormat(loc, { hour: '2-digit', minute: '2-digit' }).format(d);
  if (d.toDateString() === now.toDateString()) return time;
  const days = (now.getTime() - d.getTime()) / 86_400_000;
  if (days >= 0 && days < 6) return `${new Intl.DateTimeFormat(loc, { weekday: 'short' }).format(d)} ${time}`;
  return new Intl.DateTimeFormat(loc, { month: 'short', day: 'numeric' }).format(d);
}

/** Mounts the main view into `root` (replacing its content). */
export function mountMainView(root: HTMLElement, state: AppStateDto, opts?: MainViewOptions): MainView {
  const v = new MainView(state, opts);
  root.replaceChildren(v.el);
  return v;
}
