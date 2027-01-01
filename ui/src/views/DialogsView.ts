// SPDX-License-Identifier: GPL-2.0-only
// All 7 modal / dialog views: confirm, warning, module-dialog, appleid,
// mac-import, xiaomi-pair, and xiaomi-login. Matches ConfirmWindow, WarningWindow,
// ModuleDialogWindow, AppleIdWindow, MacImportWindow, XiaomiShareWindow, and
// XiaomiLyraLoginWindow XAML + windows.css.

import { confirmTriangleSvg, iconSvg, warningFolderSvg } from '../components/icons';
import { currentWindowAction, h, isSnapshot, setText, show, svgEl } from '../lib/dom';
import { f, onLocaleChange, t } from '../lib/i18n';
import {
  appleIdExportLog,
  appleIdSignIn,
  appleIdSubmit2fa,
  browseSaveFolder,
  invoke,
  isTauri,
  macImportApply,
  pickFilesToSend,
  submitDialogResult,
  xiaomiLyraPollLogin,
  xiaomiLyraStartQrLogin,
} from '../lib/tauri';
import { onThemeChange } from '../lib/theme';
import type {
  AppleIdDialogInitDto,
  AppleIdStatusDto,
  ConfirmDialogInitDto,
  DialogButtonDto,
  DialogInitDto,
  MacImportCandidateDto,
  MacImportDialogInitDto,
  ModuleDialogInitDto,
  WarningDialogInitDto,
  XiaomiLoginDialogInitDto,
  XiaomiLyraStatusDto,
  XiaomiPairDialogInitDto,
  XiaomiPairingDto,
} from '../types/ipc';
import { closeOnEscape, errorText, titlebar } from './common';

export type DialogViewKind =
  | 'confirm'
  | 'warning'
  | 'module-dialog'
  | 'appleid'
  | 'mac-import'
  | 'xiaomi-pair'
  | 'xiaomi-login';

export interface DialogViewOptions {
  kind: DialogViewKind;
  init?: DialogInitDto | null;
  extra?: Record<string, unknown> | null;
}

type Loose = Record<string, unknown>;

export class DialogsView {
  readonly el: HTMLDivElement;

  private kind: DialogViewKind;
  private init: DialogInitDto | null;
  private extra: Record<string, unknown>;
  private readonly cleanups: (() => void)[] = [];
  private gone = false;

  // Dynamic sub-controllers
  private armTimer = 0;
  private pollTimer = 0;

  constructor(opts: DialogViewOptions) {
    this.kind = opts.kind;
    this.init = opts.init ?? null;
    this.extra = opts.extra ?? {};

    this.el = h('div.nd-window');

    this.cleanups.push(
      onLocaleChange(() => this.build()),
      onThemeChange(() => this.build()),
      closeOnEscape(() => this.close()),
    );

    this.build();
  }

  updateDialog(init: DialogInitDto, extra?: Record<string, unknown> | null): void {
    this.init = init;
    if (extra !== undefined) this.extra = extra ?? {};
    this.build();
  }

  destroy(): void {
    this.gone = true;
    window.clearTimeout(this.armTimer);
    window.clearTimeout(this.pollTimer);
    for (const fn of this.cleanups) fn();
    this.cleanups.length = 0;
  }

  private close(): void {
    if (this.init?.dialogId) {
      void submitDialogResult(this.init.dialogId, -1);
    }
    void currentWindowAction('close');
  }

  private build(): void {
    window.clearTimeout(this.armTimer);
    window.clearTimeout(this.pollTimer);
    this.el.className = 'nd-window';
    this.el.replaceChildren();

    switch (this.kind) {
      case 'confirm':
        this.buildConfirm();
        break;
      case 'warning':
        this.buildWarning();
        break;
      case 'module-dialog':
        this.buildModuleDialog();
        break;
      case 'appleid':
        this.buildAppleId();
        break;
      case 'mac-import':
        this.buildMacImport();
        break;
      case 'xiaomi-pair':
        this.buildXiaomiPair();
        break;
      case 'xiaomi-login':
        this.buildXiaomiLogin();
        break;
    }
  }

  // ------------------------------------------------------------------ confirm

  private buildConfirm(): void {
    this.el.classList.add('is-dialog-host');
    const d = (this.init?.kind === 'confirm' ? this.init : null) as ConfirmDialogInitDto | null;
    const dialogId = d?.dialogId ?? '';
    const title = d?.title || (this.extra.title as string) || t('hist.heading');
    const rawAsk = d?.message || (this.extra.message as string) || t('hist.clearAsk');
    let lead = rawAsk.trim();
    let body = (d?.detail ?? (this.extra.detail as string) ?? '').trim();
    if (!body) {
      const qMark = Math.max(rawAsk.indexOf('?'), rawAsk.indexOf('？'));
      if (qMark >= 0 && qMark < rawAsk.length - 1) {
        lead = rawAsk.slice(0, qMark + 1).trim();
        body = rawAsk.slice(qMark + 1).trim();
      }
    }

    const buttons: DialogButtonDto[] =
      d?.buttons?.length
        ? d.buttons
        : [
            { label: t('set.cancel') },
            { label: (this.extra.action as string) || t('hist.clear'), primary: true },
          ];

    const inputSpec = d?.input ?? null;
    const inputEl = inputSpec
      ? h('input.nd-input', {
          type: 'text',
          value: inputSpec.value ?? '',
          placeholder: inputSpec.placeholder ?? '',
          style: 'margin-top:10px',
        })
      : null;

    const closeBtn = h('button.nd-btn-title', { type: 'button', 'aria-label': t('send.close') }, svgEl(iconSvg('close', 10)));
    closeBtn.addEventListener('click', () => this.close());

    const foot = h('footer.nd-dlg-foot');
    let defaultFocus: HTMLButtonElement | null = null;
    buttons.forEach((b, idx) => {
      const btn = h(b.primary ? 'button.nd-btn-primary' : 'button.nd-btn', { type: 'button' }, b.label);
      if (b.destructive) btn.style.color = b.primary ? 'var(--nd-on-accent)' : 'var(--nd-error)';
      btn.addEventListener('click', () => {
        if (dialogId) void submitDialogResult(dialogId, idx, inputEl?.value);
        void currentWindowAction('close');
      });
      if (!b.primary && !defaultFocus) defaultFocus = btn;
      foot.append(btn);
    });

    const card = h(
      'div.nd-dlg-card.nd-dialog',
      { style: 'width:434px', role: 'alertdialog', 'aria-modal': 'true' },
      h('div.nd-dialog-accent-bar.is-optional'),
      h(
        'header.nd-dlg-head',
        { 'data-tauri-drag-region': '' },
        h('span.nd-dlg-pill.is-confirm', null, t('dialog.ask')),
        h('span.nd-dlg-title', null, title),
        closeBtn,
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
            inputEl,
          ),
        ),
      ),
      foot,
    );

    this.el.append(h('div.nd-dlg-wrap.has-plate', { 'data-view': 'confirm' }, card));
    if (defaultFocus) queueMicrotask(() => defaultFocus?.focus());
  }

  // ------------------------------------------------------------------ warning

  private buildWarning(): void {
    this.el.classList.add('is-dialog-host');
    const d = (this.init?.kind === 'warning' ? this.init : null) as WarningDialogInitDto | null;
    const dialogId = d?.dialogId ?? '';
    const title = d?.title || (this.extra.title as string) || t('send.folderTitle');
    const lead = d?.message || (this.extra.message as string) || f('send.folderLead', '规则');
    const body = d?.detail || (this.extra.detail as string) || t('send.unsupportedType');
    const buttons: DialogButtonDto[] = d?.buttons?.length ? d.buttons : [{ label: t('dialog.confirm'), primary: true }];

    const closeBtn = h('button.nd-btn-title', { type: 'button', 'aria-label': t('send.close') }, svgEl(iconSvg('close', 10)));
    closeBtn.addEventListener('click', () => this.close());

    const foot = h('footer.nd-dlg-foot');
    let okBtn: HTMLButtonElement | null = null;
    buttons.forEach((b, idx) => {
      const btn = h(b.primary ? 'button.nd-btn-primary' : 'button.nd-btn', { type: 'button' }, b.label);
      btn.addEventListener('click', () => {
        if (dialogId) void submitDialogResult(dialogId, idx);
        void currentWindowAction('close');
      });
      if (b.primary || !okBtn) okBtn = btn;
      foot.append(btn);
    });

    const card = h(
      'div.nd-dlg-card.nd-dialog',
      { style: 'width:505px', role: 'alertdialog', 'aria-modal': 'true' },
      h('div.nd-dialog-accent-bar.is-amber.is-optional'),
      h(
        'header.nd-dlg-head',
        { 'data-tauri-drag-region': '' },
        h('span.nd-dlg-pill.is-warn', null, t('dialog.warning')),
        h('span.nd-dlg-title', null, title),
        closeBtn,
      ),
      h(
        'div.nd-dlg-body',
        null,
        h(
          'div.nd-dlg-lead-row',
          null,
          h('div', { innerHTML: warningFolderSvg(38) }),
          h(
            'div.nd-dlg-texts',
            null,
            h('div.nd-dlg-lead', null, lead),
            body ? h('div.nd-dlg-text', null, body) : null,
          ),
        ),
      ),
      foot,
    );

    this.el.append(h('div.nd-dlg-wrap.is-tall-pad.has-plate', { 'data-view': 'warning' }, card));
    queueMicrotask(() => okBtn?.focus());
  }

  // ------------------------------------------------------------------ module-dialog

  private buildModuleDialog(): void {
    this.el.classList.add('is-dialog-host');
    const d = (this.init?.kind === 'module-dialog' ? this.init : null) as ModuleDialogInitDto | null;
    const rawExtra = (this.init as unknown as Loose | null) ?? this.extra;
    const dialogId = d?.dialogId ?? '';
    const who = d?.pluginName || (this.extra.pluginName as string) || 'My Share';
    const lead = d?.title || (this.extra.title as string) || 'Pair with Pixel 9?';
    const bodyText = d?.message ?? (this.extra.message as string) ?? '';
    const canBlock = d?.canBlock ?? true;

    const rawInput = (rawExtra?.input as { label?: string; value?: string; placeholder?: string; maxLength?: number } | null) ?? null;
    const inputEl = rawInput
      ? h('input.nd-input', {
          type: 'text',
          value: rawInput.value ?? '',
          placeholder: rawInput.placeholder ?? '',
          maxlength: rawInput.maxLength ? String(rawInput.maxLength) : null,
        })
      : null;

    const closeBtn = h('button.nd-btn-title', { type: 'button', 'aria-label': t('send.close') }, svgEl(iconSvg('close', 10)));
    closeBtn.addEventListener('click', () => this.close());

    const rawButtons: DialogButtonDto[] =
      d?.buttons?.length
        ? d.buttons
        : [{ label: t('set.cancel') }, { label: t('dialog.confirm'), primary: true }];

    const btnRow = h('div.nd-dlg-buttons');
    const armedImmediately = isSnapshot();
    if (!armedImmediately) btnRow.classList.add('is-disarmed');

    rawButtons.forEach((b, idx) => {
      const isPrimary = b.primary ?? idx === rawButtons.length - 1;
      const btn = h(isPrimary ? 'button.nd-btn-primary' : 'button.nd-btn', { type: 'button' }, b.label);
      btn.addEventListener('click', () => {
        if (btnRow.classList.contains('is-disarmed')) return;
        if (dialogId) void submitDialogResult(dialogId, idx, inputEl?.value, false);
        void currentWindowAction('close');
      });
      btnRow.append(btn);
    });

    if (!armedImmediately) {
      this.armTimer = window.setTimeout(() => btnRow.classList.remove('is-disarmed'), 600);
    }

    if (inputEl) {
      inputEl.addEventListener('keydown', (e) => {
        if (e.key === 'Enter' && !btnRow.classList.contains('is-disarmed')) {
          if (dialogId) void submitDialogResult(dialogId, rawButtons.length - 1, inputEl.value, false);
          void currentWindowAction('close');
        }
      });
    }

    const blockBtn = h('button.nd-btn-link.nd-dlg-block-link', { type: 'button' }, t('plugin.dialogBlock'));
    blockBtn.addEventListener('click', () => {
      if (dialogId) void submitDialogResult(dialogId, -1, undefined, true);
      void currentWindowAction('close');
    });
    show(blockBtn, canBlock);

    const bodyNodes: (Node | null)[] = [
      h('div.nd-dlg-lead', { style: 'font-size:14px' }, lead),
      bodyText
        ? h('div.nd-dlg-scroll', null, h('div.nd-dlg-text', null, bodyText))
        : null,
      inputEl
        ? h(
            'div',
            { style: 'margin-top:12px' },
            rawInput?.label ? h('div.nd-dlg-field-label', null, rawInput.label) : null,
            inputEl,
          )
        : null,
    ];

    const card = h(
      'div.nd-dlg-card.nd-dialog',
      { style: 'width:434px', role: 'dialog', 'aria-modal': 'true' },
      h(
        'header.nd-dlg-head',
        { 'data-tauri-drag-region': '' },
        h('span.nd-dlg-pill', null, t('store.thirdParty')),
        h('span.nd-dlg-title.is-who', null, who),
        closeBtn,
      ),
      h('div.nd-dlg-body', null, ...bodyNodes),
      h('footer.nd-dlg-foot.is-stacked', null, btnRow, blockBtn),
    );

    this.el.append(h('div.nd-dlg-wrap.has-plate', { 'data-view': 'module-dialog' }, card));
  }

  // ------------------------------------------------------------------ appleid

  private buildAppleId(): void {
    const d = (this.init?.kind === 'appleid' ? this.init : null) as AppleIdDialogInitDto | null;
    const status: AppleIdStatusDto = d?.status ?? {
      phase: 'signed_out',
      email: '',
      name: '',
      contactsCount: 0,
      error: '',
      busy: false,
      adiProvisioned: false,
    };

    const view = h('div.nd-view', { 'data-view': 'appleid' });
    const bar = titlebar({ icon: 'account', title: t('aid.signInTitle'), onClose: () => this.close() });

    const emailBox = h('input.nd-input', { type: 'email', value: status.email || '', autocomplete: 'username' });
    const passBox = h('input.nd-input', { type: 'password', autocomplete: 'current-password' });
    const credsPanel = h(
      'div',
      null,
      h('div.nd-t13s.nd-form-label', null, t('aid.email')),
      emailBox,
      h('div.nd-t13s.nd-form-label', null, t('aid.password')),
      passBox,
    );

    const codeBox = h('input.nd-input.nd-code-input', { type: 'text', maxlength: 8, inputmode: 'numeric' });
    const codeHint = h('div.nd-sub12', { style: 'margin-bottom:6px' }, t('aid.codeSent'));
    const codePanel = h('div', null, codeHint, codeBox);

    const statusLine = h('div.nd-sub12.nd-wrap', { style: 'margin-top:12px' });
    const dlBar = h('div.nd-progress', { style: 'margin-top:8px' }, h('div.nd-progress-fill'));
    dlBar.classList.add('is-indeterminate');

    const exportLogBtn = h('button.nd-btn-quiet', { type: 'button', style: 'padding:8px 10px' }, t('aid.exportLog'));
    exportLogBtn.addEventListener('click', () => {
      void appleIdExportLog()
        .then((p) => {
          if (p) setText(statusLine, f('aid.logExported', p));
        })
        .catch((err) => {
          statusLine.style.color = 'var(--nd-error)';
          setText(statusLine, errorText(err));
        });
    });

    const cancelBtn = h('button.nd-btn', { type: 'button' }, t('set.cancel'));
    cancelBtn.addEventListener('click', () => this.close());
    const goBtn = h('button.nd-btn-primary', { type: 'button' }, t('aid.signIn'));

    let phase = status.phase;
    const syncState = (s: AppleIdStatusDto) => {
      phase = s.phase;
      const is2fa = s.phase === 'needs_2fa';
      const busy = Boolean(s.busy) || s.phase === 'signing_in';
      show(credsPanel, !is2fa);
      show(codePanel, is2fa);
      emailBox.disabled = busy;
      passBox.disabled = busy;
      goBtn.disabled = busy;
      setText(goBtn, t(is2fa ? 'aid.verify' : 'aid.signIn'));
      show(dlBar, busy && !is2fa);
      show(exportLogBtn, Boolean(s.error) || Boolean(this.extra.hasLog));
      if (s.error) {
        statusLine.style.color = 'var(--nd-error)';
        setText(statusLine, s.error);
      } else if (s.phase === 'signed_in') {
        statusLine.style.color = 'var(--nd-success)';
        setText(statusLine, t('aid.done'));
      } else if (busy) {
        statusLine.style.color = 'var(--nd-text-2)';
        setText(statusLine, t('aid.working'));
      } else {
        statusLine.style.color = 'var(--nd-text-2)';
        setText(statusLine, '');
      }
      if (is2fa) queueMicrotask(() => codeBox.focus());
    };

    const submit = async () => {
      if (phase === 'needs_2fa') {
        const code = codeBox.value.trim();
        if (code.length < 6) {
          statusLine.style.color = 'var(--nd-error)';
          setText(statusLine, t('aid.codeShort'));
          return;
        }
        goBtn.disabled = true;
        try {
          const next = await appleIdSubmit2fa(code);
          syncState(next);
          if (next.phase === 'signed_in') void currentWindowAction('close');
        } catch (err) {
          goBtn.disabled = false;
          statusLine.style.color = 'var(--nd-error)';
          setText(statusLine, errorText(err));
        }
        return;
      }

      const email = emailBox.value.trim();
      const pw = passBox.value;
      if (!email || !pw) {
        statusLine.style.color = 'var(--nd-error)';
        setText(statusLine, t('aid.fill'));
        return;
      }
      passBox.value = '';
      syncState({ ...status, phase: 'signing_in', busy: true, error: '' });
      try {
        const next = await appleIdSignIn(email, pw);
        syncState(next);
        if (next.phase === 'signed_in') void currentWindowAction('close');
      } catch (err) {
        syncState({ ...status, phase: 'error', busy: false, error: errorText(err) });
      }
    };

    goBtn.addEventListener('click', () => void submit());
    passBox.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') void submit();
    });
    codeBox.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') void submit();
    });

    const body = h(
      'div.nd-form-body',
      null,
      h('div.nd-sub12', { style: 'margin-bottom:12px' }, t('aid.signInHint')),
      credsPanel,
      codePanel,
      statusLine,
      dlBar,
    );

    const footer = h(
      'footer.nd-view-footer.nd-form-footer',
      null,
      exportLogBtn,
      h('span.nd-spacer'),
      h('div.nd-row.nd-gap-8', null, cancelBtn, goBtn),
    );

    view.append(bar.el, body, footer);
    this.el.append(view);
    syncState(status);
    if (status.phase !== 'needs_2fa') queueMicrotask(() => emailBox.focus());
  }

  // ------------------------------------------------------------------ mac-import

  private buildMacImport(): void {
    const d = (this.init?.kind === 'mac-import' ? this.init : null) as MacImportDialogInitDto | null;
    const candidates: MacImportCandidateDto[] = d?.candidates ?? [];

    const view = h('div.nd-view', { 'data-view': 'mac-import' });
    const bar = titlebar({ icon: 'account', title: t('aid.macTitle'), onClose: () => this.close() });

    const folderBox = h('input.nd-input', {
      type: 'text',
      readonly: true,
      value: candidates[0]?.path ?? '',
    });
    const folderBrowse = h('button.nd-btn', { type: 'button' }, t('aid.browse'));
    const contactsBox = h('input.nd-input', { type: 'text' });
    const contactsBrowse = h('button.nd-btn', { type: 'button' }, t('aid.browse'));
    const passBox = h('input.nd-input', { type: 'password' });
    const passPanel = h('div', null, h('div.nd-t13s.nd-form-label', null, t('aid.passphrase')), passBox);
    show(passPanel, false);

    const errEl = h('div.nd-form-error');
    show(errEl, false);

    const cancelBtn = h('button.nd-btn', { type: 'button' }, t('set.cancel'));
    cancelBtn.addEventListener('click', () => this.close());
    const importBtn = h('button.nd-btn-primary', { type: 'button', disabled: !folderBox.value }, t('aid.import'));

    folderBrowse.addEventListener('click', async () => {
      try {
        const dir = await browseSaveFolder();
        if (dir) {
          folderBox.value = dir;
          importBtn.disabled = false;
          show(errEl, false);
        }
      } catch {
        /* cancelled */
      }
    });

    contactsBrowse.addEventListener('click', async () => {
      try {
        const picked = await pickFilesToSend();
        if (picked[0]) contactsBox.value = picked[0];
      } catch {
        /* cancelled */
      }
    });

    importBtn.addEventListener('click', async () => {
      if (!folderBox.value) return;
      importBtn.disabled = true;
      show(errEl, false);
      try {
        await macImportApply(folderBox.value, passBox.value, contactsBox.value);
        passBox.value = '';
        void currentWindowAction('close');
      } catch (err) {
        const msg = errorText(err);
        if (/passphrase/i.test(msg)) {
          show(passPanel, true);
          passBox.focus();
        }
        setText(errEl, msg);
        show(errEl, true);
        importBtn.disabled = false;
      }
    });

    const body = h(
      'div.nd-form-body',
      null,
      h('div.nd-sub12', { style: 'margin-bottom:12px' }, t('aid.macHint')),
      h('div.nd-t13s.nd-form-label', null, t('aid.macFolder')),
      h('div.nd-row.nd-gap-8', null, h('div', { style: 'flex:1 1 auto;min-width:0' }, folderBox), folderBrowse),
      passPanel,
      h('div.nd-t13s.nd-form-label', null, t('aid.macContacts')),
      h('div.nd-row.nd-gap-8', null, h('div', { style: 'flex:1 1 auto;min-width:0' }, contactsBox), contactsBrowse),
      errEl,
    );

    const footer = h(
      'footer.nd-view-footer.nd-form-footer',
      null,
      h('span.nd-spacer'),
      h('div.nd-row.nd-gap-8', null, cancelBtn, importBtn),
    );

    view.append(bar.el, body, footer);
    this.el.append(view);
  }

  // ------------------------------------------------------------------ xiaomi-pair

  private buildXiaomiPair(): void {
    this.el.classList.add('is-dialog-host');
    const d = (this.init?.kind === 'xiaomi-pair' ? this.init : null) as XiaomiPairDialogInitDto | null;
    const pairing: XiaomiPairingDto = d?.pairing ?? {
      ip: (this.extra.ip as string) || '127.0.0.1',
      port: (this.extra.port as number) || (isTauri() ? 0 : 51500),
      ssid: (this.extra.ssid as string) ?? (isTauri() ? '' : 'Office-5G'),
      qrDataUrl: (this.extra.qrDataUrl as string) || '',
      ready: true,
      error: null,
    };

    const qrBox = h('div.nd-qr-box', { style: 'width:290px;height:290px' });
    const renderQr = (p: XiaomiPairingDto) => {
      qrBox.replaceChildren();
      if (typeof this.extra.qrSvg === 'string' && this.extra.qrSvg.trim().startsWith('<svg')) {
        qrBox.append(svgEl(this.extra.qrSvg));
      } else if (p.qrDataUrl) {
        qrBox.append(h('img', { src: p.qrDataUrl, alt: t('mx.qrName'), draggable: 'false' }));
      } else {
        if (!isTauri()) qrBox.append(svgEl(fallbackQrSvg()));
        else qrBox.append(h('div.nd-qr-placeholder', null, t('mx.account.loading')));
      }
    };
    renderQr(pairing);

    const ssidInput = h('input.nd-input', { type: 'text', maxlength: 64, value: pairing.ssid || '' });
    const keyInput = h('input.nd-input', { type: 'text', maxlength: 128, value: '' });
    const endpointText = h('div.nd-sub12', null, f('mx.endpoint', pairing.ip || '127.0.0.1', pairing.port || 0));
    const statusText = h(
      'div.nd-sub12.nd-dlg-status',
      null,
      pairing.error || (ssidInput.value.trim() ? t('mx.qrReady') : t('mx.fillSsid')),
    );

    let generation = 0;
    const refreshPairing = async (detectNetwork = false) => {
      window.clearTimeout(this.pollTimer);
      const request = ++generation;
      if (!isTauri()) {
        setText(statusText, ssidInput.value.trim() ? t('mx.qrReady') : t('mx.fillSsid'));
        return;
      }
      try {
        const next = await invoke<XiaomiPairingDto>('xiaomi_pairing_info', {
          ssid: detectNetwork ? null : ssidInput.value.trim(),
          networkKey: keyInput.value,
        });
        if (this.gone || request !== generation) return;
        if (!next.ready) {
          this.pollTimer = window.setTimeout(() => void refreshPairing(detectNetwork), 750);
          return;
        }
        if (!ssidInput.value) ssidInput.value = next.ssid;
        renderQr(next);
        setText(endpointText, f('mx.endpoint', next.ip, next.port));
        setText(statusText, next.error || (ssidInput.value.trim() ? t('mx.qrReady') : t('mx.fillSsid')));
      } catch (err) {
        if (!this.gone && request === generation) setText(statusText, errorText(err));
      }
    };

    const changed = () => {
      ++generation;
      window.clearTimeout(this.pollTimer);
      qrBox.replaceChildren();
      setText(statusText, t('mx.account.loading'));
      this.pollTimer = window.setTimeout(() => void refreshPairing(), 180);
    };
    ssidInput.addEventListener('input', changed);
    keyInput.addEventListener('input', changed);

    const closeBtn = h('button.nd-btn-title', { type: 'button', 'aria-label': t('send.close') }, svgEl(iconSvg('close', 10)));
    closeBtn.addEventListener('click', () => this.close());
    const refreshBtn = h('button.nd-btn', { type: 'button' }, t('mx.refresh'));
    refreshBtn.addEventListener('click', () => void refreshPairing());
    const okBtn = h('button.nd-btn-primary', { type: 'button' }, t('dialog.confirm'));
    okBtn.addEventListener('click', () => this.close());

    const side = h(
      'div.nd-dlg-side',
      null,
      h('div.nd-dlg-lead', null, t('mx.pairLead')),
      h('div.nd-sub12', { style: 'margin:6px 0 12px;line-height:18px' }, t('mx.pairHint')),
      h('div.nd-sub12', { style: 'margin-bottom:4px' }, t('mx.ssid')),
      ssidInput,
      h('div.nd-sub12', { style: 'margin:10px 0 4px' }, t('mx.networkKey')),
      keyInput,
      h('div.nd-sub12', { style: 'margin-top:5px' }, t('mx.networkKeyHint')),
      h(
        'div.nd-dlg-info',
        null,
        endpointText,
        h('div.nd-sub12', { style: 'margin-top:4px' }, t('mx.keepOn')),
      ),
    );

    const card = h(
      'div.nd-dlg-card.nd-dialog',
      { style: 'width:616px', role: 'dialog', 'aria-modal': 'true' },
      h('div.nd-dialog-accent-bar.is-xiaomi'),
      h(
        'header.nd-dlg-head',
        { 'data-tauri-drag-region': '' },
        h('span.nd-dlg-pill.is-xiaomi', null, t('mx.pairPill')),
        h('span.nd-dlg-title', null, t('mx.pairTitle')),
        closeBtn,
      ),
      h('div.nd-dlg-split', null, qrBox, side),
      h('footer.nd-dlg-foot', null, statusText, refreshBtn, okBtn),
    );

    this.el.append(h('div.nd-dlg-wrap.is-tall-pad.has-plate', { 'data-view': 'xiaomi-pair' }, card));
    if (isTauri() && !d) void refreshPairing(true);
  }

  // ------------------------------------------------------------------ xiaomi-login

  private buildXiaomiLogin(): void {
    this.el.classList.add('is-dialog-host');
    const d = (this.init?.kind === 'xiaomi-login' ? this.init : null) as XiaomiLoginDialogInitDto | null;
    let status: XiaomiLyraStatusDto = d?.status ?? {
      phase: 'idle',
      qrDataUrl: null,
      userId: '',
      nickname: '',
      error: '',
    };

    const qrBox = h('div.nd-qr-box', { style: 'width:270px;height:270px' });
    const qrPlaceholder = h('div.nd-qr-placeholder', null, t('mx.account.loading'));
    const statusText = h('div.nd-sub12', { style: 'margin-top:14px;color:var(--nd-accent)' }, t('mx.account.requesting'));
    const retryBtn = h('button.nd-btn', { type: 'button', disabled: true }, t('mx.account.retry'));
    const cancelBtn = h('button.nd-btn-primary', { type: 'button' }, t('set.cancel'));
    cancelBtn.addEventListener('click', () => this.close());
    const closeBtn = h('button.nd-btn-title', { type: 'button', 'aria-label': t('send.close') }, svgEl(iconSvg('close', 10)));
    closeBtn.addEventListener('click', () => this.close());

    const applyLyraStatus = (s: XiaomiLyraStatusDto) => {
      status = s;
      qrBox.replaceChildren();
      if (s.qrDataUrl) {
        qrBox.append(h('img', { src: s.qrDataUrl, alt: t('mx.account.qrName'), draggable: 'false' }));
        show(qrPlaceholder, false);
      } else {
        qrBox.append(qrPlaceholder);
        show(qrPlaceholder, true);
        setText(qrPlaceholder, s.phase === 'error' || s.phase === 'expired' ? t('mx.account.failed') : t('mx.account.loading'));
      }
      if (s.phase === 'signed_in') {
        setText(statusText, t('mx.account.done'));
        retryBtn.disabled = true;
        if (isTauri()) void currentWindowAction('close');
      } else if (s.phase === 'error' || s.phase === 'expired') {
        setText(statusText, s.error || t('mx.account.failed'));
        retryBtn.disabled = false;
      } else if (s.qrDataUrl) {
        setText(statusText, t('mx.account.waiting'));
        retryBtn.disabled = true;
      } else {
        setText(statusText, t('mx.account.requesting'));
        retryBtn.disabled = true;
      }
    };

    const poll = async () => {
      if (this.gone || !isTauri()) return;
      try {
        const next = await xiaomiLyraPollLogin();
        if (this.gone) return;
        if (next.phase === 'waiting_scan' && !next.qrDataUrl) next.qrDataUrl = status.qrDataUrl;
        applyLyraStatus(next);
        if (next.phase === 'waiting_scan' || next.phase === 'scanned' || next.phase === 'idle') {
          this.pollTimer = window.setTimeout(() => void poll(), 1000);
        }
      } catch (err) {
        if (!this.gone) applyLyraStatus({ ...status, phase: 'error', error: errorText(err) });
      }
    };

    const startLogin = async () => {
      window.clearTimeout(this.pollTimer);
      applyLyraStatus({ phase: 'idle', qrDataUrl: null, userId: '', nickname: '', error: '' });
      if (!isTauri()) return;
      try {
        const next = await xiaomiLyraStartQrLogin();
        if (this.gone) return;
        applyLyraStatus(next);
        if (next.phase !== 'signed_in' && next.phase !== 'error') {
          this.pollTimer = window.setTimeout(() => void poll(), 1000);
        }
      } catch (err) {
        if (!this.gone) applyLyraStatus({ ...status, phase: 'error', error: errorText(err) });
      }
    };

    retryBtn.addEventListener('click', () => void startLogin());

    const side = h(
      'div.nd-dlg-side',
      null,
      h('div.nd-dlg-lead', null, t('mx.account.lead')),
      h('div.nd-sub12', { style: 'margin-top:8px;line-height:18px' }, t('mx.account.hint')),
      h('div.nd-sub12.nd-set-warn', { style: 'margin-top:8px;line-height:18px' }, t('mx.deviceName')),
      statusText,
    );

    const card = h(
      'div.nd-dlg-card.nd-dialog',
      { style: 'width:526px', role: 'dialog', 'aria-modal': 'true' },
      h('div.nd-dialog-accent-bar.is-xiaomi'),
      h(
        'header.nd-dlg-head',
        { 'data-tauri-drag-region': '' },
        h('span.nd-dlg-pill.is-xiaomi', null, t('mx.account.pill')),
        h('span.nd-dlg-title', null, t('mx.account.title')),
        closeBtn,
      ),
      h('div.nd-dlg-split.is-login', null, qrBox, side),
      h(
        'footer.nd-dlg-foot',
        { style: 'min-height:54px' },
        h('div.nd-sub12.nd-dlg-status', null, t('mx.account.security')),
        retryBtn,
        cancelBtn,
      ),
    );

    this.el.append(h('div.nd-dlg-wrap.has-plate', { 'data-view': 'xiaomi-login' }, card));
    applyLyraStatus(status);
    if (isTauri() && status.phase === 'idle' && !status.qrDataUrl) {
      void startLogin();
    }
  }
}

/** Deterministic placeholder QR SVG when backend hasn't supplied one yet (e.g. standalone preview). */
function fallbackQrSvg(): string {
  const cells: string[] = [];
  const finder = (x: number, y: number) =>
    `<rect x="${x}" y="${y}" width="7" height="7" fill="#111"/>` +
    `<rect x="${x + 1}" y="${y + 1}" width="5" height="5" fill="#fff"/>` +
    `<rect x="${x + 2}" y="${y + 2}" width="3" height="3" fill="#111"/>`;
  cells.push(finder(0, 0), finder(14, 0), finder(0, 14));
  for (let y = 0; y < 21; y++) {
    for (let x = 0; x < 21; x++) {
      if ((x < 8 && y < 8) || (x > 12 && y < 8) || (x < 8 && y > 12)) continue;
      if (((x * 7 + y * 13 + x * y) % 3) === 0) {
        cells.push(`<rect x="${x}" y="${y}" width="1" height="1" fill="#111"/>`);
      }
    }
  }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-1 -1 23 23" shape-rendering="crispEdges">${cells.join('')}</svg>`;
}

export function mountDialogView(root: HTMLElement, opts: DialogViewOptions): DialogsView {
  const v = new DialogsView(opts);
  root.replaceChildren(v.el);
  return v;
}
