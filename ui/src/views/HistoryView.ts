// SPDX-License-Identifier: GPL-2.0-only
// Full persisted transfer history (HistoryWindow.xaml, 520 x 620):
// filter (All / Received / Sent), search, copy / open / resend / delete, and clear.

import { confirmTriangleSvg, iconSvg } from '../components/icons';
import { currentWindowAction, h, setText, show, svgEl } from '../lib/dom';
import { f, formatBytes, onLocaleChange, t } from '../lib/i18n';
import {
  addStagedFiles,
  clearHistory,
  clearStagedFiles,
  copyHistoryItem,
  openHistoryItem,
  openWindow,
  removeHistoryItem,
} from '../lib/tauri';
import { onThemeChange } from '../lib/theme';
import type { AppStateDto, TransferRecordDto } from '../types/ipc';
import { closeOnEscape, segments, titlebar } from './common';
import { whenText } from './MainView';

type HistoryFilter = 'all' | 'received' | 'sent';

const FAILED = new Set(['failed', 'declined', 'cancelled']);

export class HistoryView {
  readonly el: HTMLDivElement;

  private state: AppStateDto;
  private filter: HistoryFilter = 'all';
  private query = '';
  private statusOverride = '';
  private confirmOverlay: HTMLDivElement | null = null;

  private readonly barTitle: HTMLSpanElement;
  private readonly filterSeg: ReturnType<typeof segments<HistoryFilter>>;
  private readonly searchInput: HTMLInputElement;
  private readonly emptyEl: HTMLDivElement;
  private readonly listEl: HTMLDivElement;
  private readonly statusText: HTMLDivElement;
  private readonly clearBtn: HTMLButtonElement;

  private readonly cleanups: (() => void)[] = [];

  constructor(state: AppStateDto) {
    this.state = state;

    this.el = h('div.nd-window');
    const view = h('div.nd-view', { 'data-view': 'history' });
    this.el.append(view);

    const bar = titlebar({ icon: 'history', title: t('hist.heading'), onClose: () => this.close() });
    this.barTitle = bar.titleText;

    this.filterSeg = segments<HistoryFilter>(
      [
        ['all', t('hist.all')],
        ['received', t('hist.received')],
        ['sent', t('hist.sent')],
      ],
      'all',
      (v) => {
        this.filter = v;
        this.render();
      },
    );
    this.searchInput = h('input.nd-input', { type: 'search', autocomplete: 'off' });
    this.searchInput.addEventListener('input', () => {
      this.query = this.searchInput.value.trim();
      this.render();
    });
    const filterBar = h('div.nd-history-filter', null, this.filterSeg.el, this.searchInput);

    this.emptyEl = h('div.nd-dim11.nd-history-empty');
    this.listEl = h('div');
    const scroller = h('div.nd-view-scroll.nd-history-list', null, this.emptyEl, this.listEl);

    this.statusText = h('div.nd-history-status');
    this.clearBtn = h('button.nd-btn-quiet', { type: 'button' });
    this.clearBtn.addEventListener('click', () => this.askClear());
    const footer = h('footer.nd-view-footer.nd-history-footer', null, this.statusText, this.clearBtn);

    view.append(bar.el, filterBar, scroller, footer);

    this.cleanups.push(
      onLocaleChange(() => this.render()),
      onThemeChange(() => this.render()),
      closeOnEscape(() => {
        if (this.confirmOverlay) {
          this.confirmOverlay.remove();
          this.confirmOverlay = null;
          return;
        }
        this.close();
      }),
    );

    this.render();
  }

  update(state: AppStateDto): void {
    this.state = state;
    this.render();
  }

  destroy(): void {
    this.confirmOverlay?.remove();
    this.confirmOverlay = null;
    for (const fn of this.cleanups) fn();
    this.cleanups.length = 0;
  }

  private close(): void {
    void currentWindowAction('close');
  }

  private render(): void {
    setText(this.barTitle, t('hist.heading'));
    this.searchInput.placeholder = t('hist.search');

    // Refresh segment labels in case locale changed
    const segBtns = this.filterSeg.el.querySelectorAll<HTMLButtonElement>('.nd-segment');
    const labels = [t('hist.all'), t('hist.received'), t('hist.sent')];
    segBtns.forEach((b, i) => {
      if (labels[i] !== undefined) setText(b, labels[i]!);
    });

    const all = this.state.history ?? [];
    const q = this.query.toLowerCase();
    const filtered = all.filter((r) => {
      if (this.filter === 'received' && r.direction !== 'received') return false;
      if (this.filter === 'sent' && r.direction !== 'sent') return false;
      if (q) {
        const hit =
          (r.name || '').toLowerCase().includes(q) ||
          (r.peer || '').toLowerCase().includes(q) ||
          (r.url || '').toLowerCase().includes(q);
        if (!hit) return false;
      }
      return true;
    });

    setText(this.emptyEl, t('hist.empty'));
    show(this.emptyEl, filtered.length === 0);
    this.listEl.replaceChildren(...filtered.map((r) => this.buildCard(r)));

    setText(this.clearBtn, t('hist.clear'));
    show(this.clearBtn, all.length > 0);
    setText(this.statusText, this.statusOverride || f('hist.count', filtered.length));
  }

  private buildCard(r: TransferRecordDto): HTMLDivElement {
    const failed = FAILED.has(r.status);
    const isLink = Boolean(r.url) && r.paths.length === 0;
    const canCopy = !failed && (r.paths.length > 0 || Boolean(r.url));
    const canOpen = !failed && (r.paths.length > 0 || Boolean(r.url));
    const canResend = r.direction === 'sent' && (r.paths.length > 0 || Boolean(r.url));

    const glyphName = isLink ? 'link' : r.paths.length > 1 ? 'folder' : 'file';
    const glyphEl = svgEl(iconSvg(glyphName, 15));
    glyphEl.classList.add('nd-history-glyph');

    const peer = r.peer || t('dev.someone');
    const dirLabel = r.direction === 'received' ? f('hist.from', peer) : f('hist.to', peer);
    const parts = [dirLabel];
    if (r.bytes > 0) parts.push(formatBytes(r.bytes));
    if (failed) {
      parts.push(r.status === 'declined' ? t('send.declined') : r.status === 'cancelled' ? t('send.cancelled') : r.error || t('hist.sendFailed'));
    } else {
      const w = whenText(r.when);
      if (w) parts.push(w);
    }
    const detailLine = parts.join(' · ');

    const actions = h('div.nd-history-actions');
    if (canCopy) {
      const copyBtn = h('button.nd-btn-title', { type: 'button', title: t(isLink ? 'hist.copyLink' : 'hist.copy') });
      copyBtn.append(svgEl(iconSvg('copy', 12)));
      copyBtn.addEventListener('click', () => {
        void copyHistoryItem(r.id);
        this.flashStatus(`✓ ${f('clip.copied', r.name)}`);
        copyBtn.replaceChildren(svgEl(iconSvg('check', 12)));
        window.setTimeout(() => copyBtn.replaceChildren(svgEl(iconSvg('copy', 12))), 1200);
      });
      actions.append(copyBtn);
    }
    if (canOpen) {
      const openBtn = h('button.nd-btn', { type: 'button' }, t(isLink ? 'hist.openLink' : 'main.open'));
      openBtn.addEventListener('click', () => void openHistoryItem(r.id));
      actions.append(openBtn);
    }
    if (canResend) {
      const resendBtn = h('button.nd-btn', { type: 'button' }, t('hist.resend'));
      resendBtn.addEventListener('click', () => {
        const items = isLink ? [r.url] : r.paths;
        if (!items.length) return;
        void clearStagedFiles()
          .then(() => addStagedFiles(items))
          .then(() => openWindow('send'));
      });
      actions.append(resendBtn);
    }

    const delBtn = h('button.nd-btn-title.is-small', { type: 'button', title: t('set.remove'), 'aria-label': 'Remove' });
    delBtn.append(svgEl(iconSvg('dismiss', 9)));
    delBtn.addEventListener('click', () => void removeHistoryItem(r.id));
    actions.append(delBtn);

    const card = h(
      'div.nd-card.nd-history-card',
      { title: [r.name, detailLine].join('\n') },
      glyphEl,
      h(
        'div.nd-history-text',
        null,
        h('div.nd-history-name', null, r.name),
        h('div.nd-dim11.nd-history-detail', null, detailLine),
      ),
      actions,
    );
    card.classList.toggle('is-failed', failed);
    return card;
  }

  private flashStatus(msg: string): void {
    this.statusOverride = msg;
    setText(this.statusText, msg);
    window.setTimeout(() => {
      if (this.statusOverride === msg) {
        this.statusOverride = '';
        this.render();
      }
    }, 2000);
  }

  private askClear(): void {
    if (this.confirmOverlay) return;
    const ask = t('hist.clearAsk');
    const qMark = Math.max(ask.indexOf('?'), ask.indexOf('？'));
    const lead = qMark >= 0 && qMark < ask.length - 1 ? ask.slice(0, qMark + 1).trim() : ask.trim();
    const body = qMark >= 0 && qMark < ask.length - 1 ? ask.slice(qMark + 1).trim() : '';

    const closeModal = () => {
      this.confirmOverlay?.remove();
      this.confirmOverlay = null;
    };

    const cancelBtn = h('button.nd-btn', { type: 'button' }, t('set.cancel'));
    cancelBtn.addEventListener('click', closeModal);
    const confirmBtn = h('button.nd-btn-primary', { type: 'button' }, t('hist.clear'));
    confirmBtn.addEventListener('click', () => {
      closeModal();
      void clearHistory();
    });

    const closeX = h('button.nd-btn-title', { type: 'button', 'aria-label': t('send.close') }, svgEl(iconSvg('close', 10)));
    closeX.addEventListener('click', closeModal);

    const card = h(
      'div.nd-dlg-card.nd-dialog',
      { style: 'width:434px;max-width:calc(100vw - 32px)', role: 'alertdialog', 'aria-modal': 'true' },
      h('div.nd-dialog-accent-bar.is-optional'),
      h(
        'header.nd-dlg-head',
        null,
        h('span.nd-dlg-pill.is-confirm', null, t('dialog.ask')),
        h('span.nd-dlg-title', null, t('hist.heading')),
        closeX,
      ),
      h(
        'div.nd-dlg-body',
        null,
        h(
          'div.nd-dlg-lead-row',
          null,
          svgEl(confirmTriangleSvg(38)),
          h(
            'div.nd-dlg-texts',
            null,
            h('div.nd-dlg-lead', null, lead),
            body ? h('div.nd-dlg-text', null, body) : null,
          ),
        ),
      ),
      h('footer.nd-dlg-foot', null, cancelBtn, confirmBtn),
    );

    const wrap = h('div.nd-dlg-wrap', null, card);
    const backdrop = h('div.nd-modal-backdrop', {
      style: 'position:fixed;inset:0;z-index:200;display:flex;align-items:center;justify-content:center;background:rgba(0,0,0,0.36)',
    }, wrap);
    backdrop.addEventListener('click', (e) => {
      if (e.target === backdrop) closeModal();
    });
    this.confirmOverlay = backdrop;
    document.body.append(backdrop);
    cancelBtn.focus();
  }
}

export function mountHistoryView(root: HTMLElement, state: AppStateDto): HistoryView {
  const v = new HistoryView(state);
  root.replaceChildren(v.el);
  return v;
}
