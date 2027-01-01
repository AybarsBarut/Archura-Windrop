// SPDX-License-Identifier: GPL-2.0-only
// The window "Send with windrop" opens (SendWindow.xaml, 440 x 650), like the
// Windows share sheet: the files on top, nearby receivers below; a click
// sends, and each receiver shows its own progress. With default devices set,
// a banner tells how the automatic send to them is going.

import '../styles/views.css';
import { airDropMarkSvg, catMarkSvg, iconSvg } from '../components/icons';
import { RadarView } from '../components/RadarView';
import { currentWindowAction, h, setText, show, svgEl } from '../lib/dom';
import { f, fileNameFromPath, onLocaleChange, t } from '../lib/i18n';
import {
  addStagedFiles,
  canPasteClipboard,
  clearStagedFiles,
  listen,
  openWindow,
  pasteFromClipboard,
  type UnlistenFn,
} from '../lib/tauri';
import { ND_EVENTS, type AppStateDto, type DropHoverDto } from '../types/ipc';

/** Where the automatic send to the default devices stands (SendWindow's DefaultAutoDispatch). */
export interface DefaultAutoStatus {
  /** Waiting for default devices to appear, gave up waiting, or protocols turned off. */
  phase: 'waiting' | 'timeout' | 'blocked';
  pendingNames?: string[];
  pendingCount?: number;
  dispatchedCount?: number;
  /** Seconds left of the 12 s discovery wait. */
  seconds?: number;
  /** Why a default device cannot be reached (phase "blocked"). */
  reasons?: string[];
}

export interface SendViewOptions {
  onOpenSettings?: (tab: string) => void;
  defaultAuto?: DefaultAutoStatus | null;
  /** "Stop waiting" / "Dismiss" on the banner; the banner hides itself either way. */
  onDefaultAutoAction?: (phase: DefaultAutoStatus['phase']) => void;
}

export class SendView {
  readonly el: HTMLDivElement;
  readonly radar: RadarView;
  private state: AppStateDto;
  private defaultAuto: DefaultAutoStatus | null;
  private readonly titleText: HTMLSpanElement;
  private readonly closeButton: HTMLButtonElement;
  private readonly summary: HTMLDivElement;
  private readonly countPill: HTMLSpanElement;
  private readonly pasteButton: HTMLButtonElement;
  private readonly clearButton: HTMLButtonElement;
  private readonly banner: HTMLDivElement;
  private readonly bannerIcon: HTMLSpanElement;
  private readonly bannerText: HTMLDivElement;
  private readonly bannerAction: HTMLButtonElement;
  private readonly hint: HTMLDivElement;
  private readonly moreButton: HTMLButtonElement;
  private readonly footClose: HTMLButtonElement;
  private readonly cleanups: (() => void)[] = [];

  constructor(state: AppStateDto, private readonly opts: SendViewOptions = {}) {
    this.state = state;
    this.defaultAuto = opts.defaultAuto ?? null;
    this.el = h('div.nd-window');
    const view = h('div.nd-view', { 'data-view': 'send' });
    this.el.append(view);

    // ---- title bar
    this.titleText = h('span.nd-send-title');
    const cat = h('span.nd-cat-only');
    cat.append(svgEl(catMarkSvg(20)));
    const mark = svgEl(airDropMarkSvg('currentColor', 18));
    mark.classList.add('nd-airdrop-only');
    this.closeButton = h('button.nd-btn-title.is-close', { type: 'button', 'aria-label': 'Close' });
    this.closeButton.append(svgEl(iconSvg('close', 10)));
    this.closeButton.addEventListener('click', () => void currentWindowAction('close'));
    const titlebar = h(
      'header.nd-titlebar',
      { 'data-tauri-drag-region': '' },
      h('div.nd-send-brand', { 'data-tauri-drag-region': '' }, mark, cat, this.titleText),
      this.closeButton,
    );

    // ---- what is being sent
    this.summary = h('div.nd-send-summary-text.nd-ellipsis');
    this.countPill = h('span.nd-pill.is-accent');
    this.pasteButton = h('button.nd-btn-quiet', { type: 'button', title: 'Ctrl+V', disabled: true });
    this.pasteButton.addEventListener('click', () => void this.paste());
    this.clearButton = h('button.nd-btn-quiet', { type: 'button' });
    this.clearButton.addEventListener('click', () => {
      this.setDefaultAuto(null);
      void clearStagedFiles();
    });
    const summaryCard = h(
      'div.nd-card.nd-send-summary',
      { 'data-drop-zone': 'files' },
      svgEl(iconSvg('file', 16)),
      this.summary,
      h('div.nd-send-summary-actions', null, this.countPill, this.pasteButton, this.clearButton),
    );

    // ---- default auto-send banner
    this.bannerIcon = h('span.nd-center');
    this.bannerText = h('div.nd-default-text.nd-wrap');
    this.bannerAction = h('button.nd-btn-quiet', { type: 'button' });
    this.bannerAction.addEventListener('click', () => {
      const phase = this.defaultAuto?.phase;
      this.setDefaultAuto(null);
      if (phase) this.opts.onDefaultAutoAction?.(phase);
    });
    this.banner = h('div.nd-notice.nd-default-banner', { hidden: true, role: 'status' }, this.bannerIcon, this.bannerText, this.bannerAction);

    // ---- who to send to
    this.radar = new RadarView(state, { compact: true, onOpenSettings: (tab) => this.openSettings(tab) });
    this.radar.el.classList.add('is-fill');
    const body = h('div.nd-send-body', null, summaryCard, this.banner, this.radar.el);

    // ---- footer
    this.hint = h('div.nd-send-hint.nd-ellipsis');
    this.moreButton = h('button.nd-btn', { type: 'button' });
    this.moreButton.addEventListener('click', () => void openWindow('main'));
    this.footClose = h('button.nd-btn', { type: 'button' });
    this.footClose.addEventListener('click', () => void currentWindowAction('close'));
    const footer = h(
      'footer.nd-view-footer.nd-send-footer',
      null,
      this.hint,
      h('div.nd-row.nd-gap-8.nd-none', null, this.moreButton, this.footClose),
    );

    view.append(titlebar, body, footer);

    // ---- wiring
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === 'Escape' && !document.querySelector('.nd-context-menu')) {
        void currentWindowAction('close'); // IsCancel
        return;
      }
      if ((ev.key !== 'v' && ev.key !== 'V') || !ev.ctrlKey || ev.altKey || ev.shiftKey || ev.metaKey) return;
      if ((ev.target as HTMLElement | null)?.closest('input, textarea, [contenteditable="true"]')) return;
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

  update(state: AppStateDto): void {
    this.state = state;
    const files = state.files ?? [];
    const n = files.length;
    setText(this.titleText, t('send.title'));

    // The files: "Choose files", the one name, or "<first> and N more".
    const first = n ? fileNameFromPath(files[0]!) : '';
    setText(this.summary, n === 0 ? t('pick.files') : n === 1 ? first : f('send.summary', first, n, n - 1));
    this.summary.title = n ? files.join('\n') : '';
    setText(this.countPill, String(n));
    setText(this.pasteButton, t('main.paste'));
    this.pasteButton.setAttribute('aria-label', t('main.paste'));
    setText(this.clearButton, t('send.clear'));
    this.clearButton.title = t('send.clear');
    show(this.clearButton, n > 0);

    this.renderBanner();
    this.radar.update(state);

    const s = state.settings;
    const hotkey = s.hotkey && s.hotkeyKeys ? ` · ${s.hotkeyKeys.replace(/\s+/g, '')}` : '';
    setText(this.hint, t('send.hint') + hotkey);
    this.hint.title = this.hint.textContent ?? '';
    setText(this.moreButton, t('send.more'));
    setText(this.footClose, t('send.close'));
  }

  /** Shows (or hides, with null) the default-device auto-send banner. */
  setDefaultAuto(status: DefaultAutoStatus | null): void {
    this.defaultAuto = status;
    this.renderBanner();
  }

  handleDropHover(p: DropHoverDto): void {
    this.radar.setDropHover(p.x, p.y, p.active);
  }

  destroy(): void {
    for (const c of this.cleanups) c();
    this.radar.destroy();
    this.el.remove();
  }

  private renderBanner(): void {
    const s = this.defaultAuto;
    const names = (s?.pendingNames ?? []).join('、');
    let text = '';
    let action = '';
    let warn = false;
    if (s?.phase === 'waiting') {
      const pending = s.pendingCount ?? s.pendingNames?.length ?? 0;
      const sec = Math.max(0, Math.round(s.seconds ?? 0));
      text =
        (s.dispatchedCount ?? 0) > 0
          ? f('def.waitingPartial', s.dispatchedCount, pending, sec, names)
          : f('def.waiting', pending, sec, names);
      action = t('def.stopWait');
    } else if (s?.phase === 'timeout' && names) {
      text = f('def.timeout', names);
      action = t('def.dismiss');
      warn = true;
    } else if (s?.phase === 'blocked' && s.reasons?.length) {
      text = s.reasons.join('；');
      action = t('def.dismiss');
      warn = true;
    }
    show(this.banner, !!text);
    if (!text) return;
    this.banner.classList.toggle('is-warn', warn);
    this.bannerIcon.replaceChildren(svgEl(iconSvg(warn ? 'warning' : 'star', 12)));
    setText(this.bannerText, text);
    setText(this.bannerAction, action);
  }

  private openSettings(tab: string): void {
    if (this.opts.onOpenSettings) this.opts.onOpenSettings(tab);
    else void openWindow('settings', tab);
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
}

/** Mounts the send view into `root` (replacing its content). */
export function mountSendView(root: HTMLElement, state: AppStateDto, opts?: SendViewOptions): SendView {
  const v = new SendView(state, opts);
  root.replaceChildren(v.el);
  return v;
}
