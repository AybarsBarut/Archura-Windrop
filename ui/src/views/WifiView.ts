// SPDX-License-Identifier: GPL-2.0-only
// Wi-Fi settings window (WifiWindow.xaml, 420 x 640): current connection,
// nearby networks with inline password entry, hidden SSID join, and saved networks.

import { iconSvg } from '../components/icons';
import { currentWindowAction, h, setText, show, svgEl } from '../lib/dom';
import { f, onLocaleChange, t } from '../lib/i18n';
import {
  invoke,
  selectQuickMode,
  wifiConnect,
  wifiDisconnect,
  wifiForget,
  wifiScan,
  wifiSetAuto,
} from '../lib/tauri';
import { onThemeChange } from '../lib/theme';
import type { AppStateDto, WifiKnownDto, WifiNetworkDto, WifiStateDto } from '../types/ipc';
import { closeOnEscape, rule, titlebar, toggle } from './common';

function signalIcon(signal: number): 'wifi3' | 'wifi2' | 'wifi1' {
  if (signal >= 70) return 'wifi3';
  if (signal >= 40) return 'wifi2';
  return 'wifi1';
}

function securityLabel(sec: string | undefined, secure: boolean): string {
  switch ((sec || '').toLowerCase()) {
    case 'open':
      return t('wifi.sec.open');
    case 'owe':
      return t('wifi.sec.owe');
    case '802.1x':
    case 'enterprise':
      return t('wifi.sec.enterprise');
    case 'wpa3':
    case 'wpa3-sae':
      return 'WPA3';
    case 'wpa2/3-psk':
      return 'WPA2/WPA3';
    case 'wpa2':
    case 'wpa2-psk':
      return 'WPA2';
    case 'wpa':
      return 'WPA';
    case 'wep':
      return 'WEP';
    default:
      return sec ? sec.toUpperCase() : secure ? 'WPA2' : t('wifi.sec.open');
  }
}

export interface WifiViewOptions {
  wifi?: WifiStateDto | null;
  extra?: Record<string, unknown> | null;
}

export class WifiView {
  readonly el: HTMLDivElement;

  private appState: AppStateDto;
  private wifi: WifiStateDto;
  private extra: Record<string, unknown>;
  private expandedSsid: string | null = null;
  private showHidden = false;
  private portalFallback = false;
  private networksKey = '';

  private readonly barTitle: HTMLSpanElement;
  private readonly notConcurrentEl: HTMLDivElement;
  private readonly notConcurrentTitle: HTMLDivElement;
  private readonly notConcurrentHint: HTMLDivElement;
  private readonly switchModeBtn: HTMLButtonElement;
  private readonly concurrentEl: HTMLDivElement;

  private readonly currentCaption: HTMLDivElement;
  private readonly currentCard: HTMLDivElement;
  private readonly stateTitle: HTMLDivElement;
  private readonly stateDetail: HTMLDivElement;
  private readonly disconnectBtn: HTMLButtonElement;
  private readonly addressRow: HTMLDivElement;
  private readonly ipText: HTMLSpanElement;
  private readonly gwText: HTMLSpanElement;
  private readonly portalRow: HTMLDivElement;
  private readonly portalHint: HTMLDivElement;
  private readonly portalLink: HTMLButtonElement;
  private readonly portalFallbackBox: HTMLDivElement;
  private readonly portalFallbackLabel: HTMLDivElement;
  private readonly portalUrlInput: HTMLInputElement;

  private readonly nearbyCaption: HTMLDivElement;
  private readonly scanText: HTMLSpanElement;
  private readonly hiddenBtn: HTMLButtonElement;
  private readonly refreshBtn: HTMLButtonElement;
  private readonly refreshLabel: HTMLSpanElement;
  private readonly errorEl: HTMLDivElement;
  private readonly hiddenForm: HTMLDivElement;
  private readonly hiddenSsidInput: HTMLInputElement;
  private readonly hiddenPassInput: HTMLInputElement;
  private readonly hiddenConnectBtn: HTMLButtonElement;
  private readonly emptyCard: HTMLDivElement;
  private readonly emptyLabel: HTMLDivElement;
  private readonly rescanBtn: HTMLButtonElement;
  private readonly networkCard: HTMLDivElement;
  private readonly networkList: HTMLDivElement;

  private readonly savedCaption: HTMLDivElement;
  private readonly savedCard: HTMLDivElement;
  private readonly savedList: HTMLDivElement;

  private readonly cleanups: (() => void)[] = [];

  constructor(appState: AppStateDto, opts: WifiViewOptions = {}) {
    this.appState = appState;
    this.extra = opts.extra ?? {};
    this.wifi = opts.wifi ?? defaultWifiState(appState);

    this.el = h('div.nd-window');
    const view = h('div.nd-view', { 'data-view': 'wifi' });
    this.el.append(view);

    const bar = titlebar({ icon: 'wifi', title: 'Wi-Fi', onClose: () => this.close() });
    this.barTitle = bar.titleText;

    // Not-concurrent empty screen
    this.notConcurrentTitle = h('div', { style: 'font-size:15px;font-weight:600' });
    this.notConcurrentHint = h('div.nd-sub12', { style: 'margin:6px 0 16px;max-width:340px' });
    this.switchModeBtn = h('button.nd-btn-primary', { type: 'button', style: 'padding:8px 16px' });
    this.switchModeBtn.addEventListener('click', () => void selectQuickMode('concurrent'));
    this.notConcurrentEl = h(
      'div.nd-wifi-empty-state',
      null,
      h('div.nd-wifi-empty-disc', null, svgEl(iconSvg('wifi', 22))),
      this.notConcurrentTitle,
      this.notConcurrentHint,
      this.switchModeBtn,
    );

    // Current connection card
    this.currentCaption = captionRow('');
    this.stateTitle = h('div.nd-wifi-state-title');
    this.stateDetail = h('div.nd-wifi-state-detail');
    this.disconnectBtn = h('button.nd-btn', { type: 'button' });
    this.disconnectBtn.addEventListener('click', () => void wifiDisconnect());

    this.ipText = h('span');
    this.gwText = h('span');
    this.portalHint = h('div.nd-sub12', { style: 'margin-bottom:4px' });
    this.portalLink = h('button.nd-btn-link', { type: 'button' });
    this.portalLink.addEventListener('click', () => void this.openPortal());
    this.portalFallbackLabel = h('div.nd-sub12.nd-set-error');
    this.portalUrlInput = h('input.nd-input', { type: 'text', readonly: true, style: 'margin-top:4px' });
    this.portalFallbackBox = h('div', { style: 'margin-top:6px' }, this.portalFallbackLabel, this.portalUrlInput);
    this.portalRow = h('div', { style: 'margin-top:8px' }, this.portalHint, this.portalLink, this.portalFallbackBox);
    this.addressRow = h(
      'div',
      null,
      rule(),
      h('div.nd-wifi-address', null, this.ipText, this.gwText),
      this.portalRow,
    );

    this.currentCard = h(
      'div.nd-card.nd-wifi-current',
      null,
      h(
        'div.nd-wifi-current-line',
        null,
        h('span.nd-wifi-glyph', null, svgEl(iconSvg('wifi', 18))),
        h('div', { style: 'flex:1 1 auto;min-width:0' }, this.stateTitle, this.stateDetail),
        this.disconnectBtn,
      ),
      this.addressRow,
    );

    // Nearby networks header
    this.nearbyCaption = captionRow('');
    this.scanText = h('span.nd-wifi-scan');
    this.hiddenBtn = h('button.nd-btn', { type: 'button' });
    this.hiddenBtn.addEventListener('click', () => {
      this.showHidden = !this.showHidden;
      show(this.hiddenForm, this.showHidden);
      if (this.showHidden) this.hiddenSsidInput.focus();
    });
    this.refreshLabel = h('span');
    this.refreshBtn = h(
      'button.nd-btn',
      { type: 'button' },
      h('span.nd-row.nd-gap-4', null, svgEl(iconSvg('refresh', 10)), this.refreshLabel),
    );
    this.refreshBtn.addEventListener('click', () => void wifiScan());
    const nearbyHead = h(
      'div.nd-wifi-head',
      null,
      this.nearbyCaption,
      this.scanText,
      this.hiddenBtn,
      this.refreshBtn,
    );

    this.errorEl = h('div.nd-wifi-error');

    // Hidden network form
    this.hiddenSsidInput = h('input.nd-input', { type: 'text', maxlength: 32, autocomplete: 'off' });
    this.hiddenPassInput = h('input.nd-input', { type: 'password', maxlength: 64, autocomplete: 'off' });
    this.hiddenConnectBtn = h('button.nd-btn-primary', { type: 'button' });
    const submitHidden = () => {
      const ssid = this.hiddenSsidInput.value.trim();
      if (!ssid || ssid.length > 32) return;
      this.showHidden = false;
      show(this.hiddenForm, false);
      void wifiConnect(ssid, this.hiddenPassInput.value || undefined).catch(() => undefined);
    };
    this.hiddenConnectBtn.addEventListener('click', submitHidden);
    this.hiddenPassInput.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') submitHidden();
    });
    this.hiddenForm = h(
      'div.nd-card.nd-set-card',
      { style: 'padding:12px;margin-bottom:8px' },
      this.hiddenSsidInput,
      h('div.nd-wifi-entry', null, this.hiddenPassInput, this.hiddenConnectBtn),
    );
    show(this.hiddenForm, false);

    // Empty nearby card
    this.emptyLabel = h('div.nd-sub12', { style: 'text-align:center' });
    this.rescanBtn = h('button.nd-btn', { type: 'button', style: 'margin-top:10px' });
    this.rescanBtn.addEventListener('click', () => void wifiScan());
    this.emptyCard = h(
      'div.nd-card.nd-set-card',
      { style: 'padding:20px;margin-bottom:16px;display:flex;flex-direction:column;align-items:center' },
      this.emptyLabel,
      this.rescanBtn,
    );

    this.networkList = h('div');
    this.networkCard = h('div.nd-card.nd-wifi-card', null, this.networkList);

    // Saved networks
    this.savedCaption = captionRow('');
    this.savedList = h('div');
    this.savedCard = h('div.nd-card.nd-wifi-card', null, this.savedList);

    this.concurrentEl = h(
      'div.nd-view-scroll.nd-wifi-body',
      null,
      this.currentCaption,
      this.currentCard,
      nearbyHead,
      this.errorEl,
      this.hiddenForm,
      this.emptyCard,
      this.networkCard,
      this.savedCaption,
      this.savedCard,
    );

    view.append(bar.el, this.notConcurrentEl, this.concurrentEl);

    this.cleanups.push(
      onLocaleChange(() => {
        this.networksKey = '';
        this.render();
      }),
      onThemeChange(() => {
        this.networksKey = '';
        this.render();
      }),
      closeOnEscape(() => this.close()),
    );

    this.render();
  }

  updateAppState(state: AppStateDto): void {
    this.appState = state;
    this.render();
  }

  updateWifi(wifi: WifiStateDto): void {
    this.wifi = wifi;
    if (wifi.connect?.error === 'password needed' && wifi.connect.ssid) {
      this.expandedSsid = wifi.connect.ssid;
    }
    this.render();
  }

  setExtra(extra: Record<string, unknown> | null | undefined): void {
    this.extra = extra ?? {};
    this.networksKey = '';
    this.render();
  }

  destroy(): void {
    for (const fn of this.cleanups) fn();
    this.cleanups.length = 0;
  }

  private close(): void {
    void currentWindowAction('close');
  }

  private async openPortal(): Promise<void> {
    const url = this.wifi.portalUrl || 'http://www.msftconnecttest.com/redirect';
    try {
      await invoke<void>('open_url', { url });
      this.portalFallback = false;
    } catch {
      this.portalFallback = true;
      this.portalUrlInput.value = url;
    }
    show(this.portalFallbackBox, this.portalFallback);
  }

  private render(): void {
    const w = this.wifi;
    const m = this.appState.model;
    const mode = (this.extra.mode as string | undefined) || m.mode || 'concurrent';
    const cardCannot = Boolean(this.extra.cardCannot ?? w.cardCannot);
    const dedicated = mode === 'dedicated';
    const showStation = mode === 'concurrent' && !cardCannot;

    setText(this.barTitle, 'Wi-Fi');
    setText(this.notConcurrentTitle, t(dedicated ? 'mode.dedicated.short' : 'wifi.notConcurrent'));
    setText(this.notConcurrentHint, t(dedicated ? 'wifi.dedicatedMode' : cardCannot ? 'wifi.cardNoConcurrent' : 'wifi.notConcurrentHint'));
    setText(this.switchModeBtn, t('wifi.switchMode'));
    show(this.switchModeBtn, !cardCannot && !dedicated);
    show(this.notConcurrentEl, !showStation);
    show(this.concurrentEl, showStation);

    if (!showStation) return;

    const ssid = w.connected || m.ssid || '';
    const connected = Boolean(w.connected) || w.connect?.phase === 'connected';
    const connecting = !connected && w.connect?.phase === 'connecting' && Boolean(w.connect?.ssid);
    const radioOn = w.state === 'on' || m.radioOn;

    setText(this.currentCaption.lastElementChild!, t('wifi.current'));
    this.currentCard.classList.toggle('is-connected', connected);

    if (connected) {
      const match = w.networks.find((n) => n.ssid === ssid);
      const sec = match ? securityLabel(match.security, match.secure) : '';
      setText(this.stateTitle, ssid);
      setText(this.stateDetail, t('wifi.connected') + (sec ? ` · ${sec}` : ''));
    } else if (connecting) {
      setText(this.stateTitle, f('wifi.connectingTo', w.connect.ssid));
      setText(this.stateDetail, t('wifi.connecting'));
    } else {
      setText(this.stateTitle, t('wifi.notConnected'));
      setText(this.stateDetail, radioOn ? t('wifi.pick') : t('wifi.radioOff'));
    }

    setText(this.disconnectBtn, t('wifi.disconnect'));
    show(this.disconnectBtn, Boolean(ssid));

    const ip = (this.extra.ip as string | undefined) ?? w.ip ?? '';
    const gw = (this.extra.gateway as string | undefined) ?? w.gateway ?? '';
    const limited = Boolean(this.extra.limited) || Boolean(w.portalUrl);
    show(this.addressRow, connected);
    if (connected) {
      setText(this.ipText, ip ? `IP: ${ip}` : t('wifi.gettingAddress'));
      setText(this.gwText, gw ? `${t('wifi.gateway')}: ${gw}` : '');
      setText(this.portalHint, t('wifi.portal.hint'));
      show(this.portalHint, limited);
      setText(this.portalLink, t('wifi.openLogin'));
      setText(this.portalFallbackLabel, t('wifi.portal.openFailed'));
      show(this.portalFallbackBox, this.portalFallback);
      show(this.portalRow, Boolean(ssid));
    }

    // Nearby header & errors
    setText(this.nearbyCaption.lastElementChild!, t('wifi.nearby'));
    setText(this.scanText, w.scanning ? t('wifi.scanning') : '');
    setText(this.hiddenBtn, t('wifi.hiddenShort'));
    setText(this.refreshLabel, t('wifi.refresh'));
    this.refreshBtn.disabled = !radioOn || w.scanning;

    this.hiddenSsidInput.placeholder = t('wifi.ssid');
    this.hiddenPassInput.placeholder = t('wifi.password');
    setText(this.hiddenConnectBtn, t('wifi.connect'));

    const rawErr = w.connect?.error && w.connect.error !== 'password needed' ? w.connect.error : '';
    const errText = rawErr === 'needs concurrent mode' ? t('wifi.needConcurrent') : rawErr;
    setText(this.errorEl, errText);
    show(this.errorEl, Boolean(errText));

    // Nearby networks
    const networks = w.networks ?? [];
    setText(this.emptyLabel, t('wifi.empty'));
    setText(this.rescanBtn, t('wifi.rescan'));
    show(this.emptyCard, networks.length === 0 && !w.scanning);
    show(this.networkCard, networks.length > 0);

    const netKey = JSON.stringify(networks) + '\n' + (this.expandedSsid ?? '') + '\n' + t('wifi.connect');
    if (netKey !== this.networksKey) {
      this.networksKey = netKey;
      this.networkList.replaceChildren(...networks.map((n) => this.buildNetworkRow(n)));
    }

    // Saved networks
    const known = w.known ?? [];
    setText(this.savedCaption.lastElementChild!, f('wifi.savedCount', known.length));
    show(this.savedCard, known.length > 0);
    this.savedList.replaceChildren(...known.map((k) => this.buildSavedRow(k, connected && k.ssid === ssid)));
  }

  private buildNetworkRow(n: WifiNetworkDto): HTMLDivElement {
    const rowEl = h('div.nd-wifi-row');
    if (n.connected) rowEl.classList.add('is-connected');

    const titleLine = h(
      'div.nd-wifi-ssid-line',
      null,
      h('span.nd-wifi-ssid', { title: n.ssid }, n.ssid),
      n.secure ? h('span.nd-wifi-lock', { title: securityLabel(n.security, n.secure) }, svgEl(iconSvg('lock', 10))) : null,
      n.known ? h('span.nd-wifi-tag', null, t('wifi.savedTag')) : null,
    );
    const sub = h('div.nd-wifi-sub', null, `${securityLabel(n.security, n.secure)} · ${typeof n.dbm === "number" ? n.dbm + " dBm" : n.signal + "%"}`);

    let right: HTMLElement;
    if (n.connected) {
      right = h('span.nd-wifi-done', null, t('wifi.connected'));
    } else {
      const btn = h('button.nd-btn', { type: 'button' }, t('wifi.connect'));
      btn.addEventListener('click', () => {
        if (n.known || !n.secure) {
          this.expandedSsid = null;
          void wifiConnect(n.ssid).catch(() => undefined);
        } else {
          this.expandedSsid = this.expandedSsid === n.ssid ? null : n.ssid;
          this.networksKey = '';
          this.render();
        }
      });
      right = btn;
    }

    const line = h(
      'div.nd-wifi-line',
      null,
      h('span.nd-wifi-bars', null, svgEl(iconSvg(signalIcon(n.signal), 15))),
      h('div.nd-wifi-text', null, titleLine, sub),
      right,
    );
    rowEl.append(line);

    if (this.expandedSsid === n.ssid && !n.connected) {
      const pass = h('input.nd-input', {
        type: 'password',
        placeholder: t('wifi.password'),
        autocomplete: 'off',
      });
      const autoToggle = toggle(true, () => undefined, t('wifi.autoConnect'));
      const go = h('button.nd-btn-primary', { type: 'button' }, t('wifi.connect'));
      const submit = () => {
        const pw = pass.value;
        this.expandedSsid = null;
        this.networksKey = '';
        void wifiConnect(n.ssid, pw || undefined).catch(() => undefined);
        if (!autoToggle.checked) void wifiSetAuto(n.ssid, false);
        this.render();
      };
      go.addEventListener('click', submit);
      pass.addEventListener('keydown', (e) => {
        if (e.key === 'Enter') submit();
      });
      rowEl.append(
        h('div.nd-wifi-entry', null, pass, go),
        h('div.nd-wifi-auto', null, autoToggle, h('span', null, t('wifi.autoConnect'))),
      );
      queueMicrotask(() => pass.focus());
    }

    return rowEl;
  }

  private buildSavedRow(k: WifiKnownDto, isConnected: boolean): HTMLDivElement {
    const rowEl = h('div.nd-wifi-row.is-saved-row');
    if (isConnected) rowEl.classList.add('is-connected');

    const autoCheck = toggle(k.auto, (on) => void wifiSetAuto(k.ssid, on), t('wifi.autoConnect'));
    const autoLabel = h('span', { style: 'font-size:11px;color:var(--nd-text-2);margin-right:4px' }, t('wifi.auto'));

    const slot = h('div.nd-wifi-saved-slot');
    if (isConnected) {
      slot.append(h('span.nd-wifi-done', { style: 'font-size:11px' }, t('wifi.connected')));
    } else {
      const connectBtn = h('button.nd-btn', { type: 'button', style: 'font-size:11px;padding:4px 8px' }, t('wifi.connect'));
      connectBtn.addEventListener('click', () => void wifiConnect(k.ssid).catch(() => undefined));
      slot.append(connectBtn);
    }

    const forgetBtn = h('button.nd-btn-link.nd-wifi-forget', { type: 'button', style: 'font-size:12px' }, t('wifi.forget'));
    forgetBtn.addEventListener('click', () => void wifiForget(k.ssid));

    rowEl.append(
      h(
        'div.nd-wifi-line',
        null,
        h('div.nd-wifi-text', null, h('div.nd-wifi-ssid', { style: 'font-size:12px', title: k.ssid }, k.ssid)),
        autoLabel,
        autoCheck,
        slot,
        forgetBtn,
      ),
    );
    return rowEl;
  }
}

function captionRow(text: string): HTMLDivElement {
  return h('div.nd-wifi-caption', { style: 'margin-bottom:6px' }, h('span.nd-skin-bar'), h('span', null, text));
}

function defaultWifiState(s: AppStateDto): WifiStateDto {
  return {
    state: s.model.radioOn ? 'on' : 'off',
    connected: s.model.ssid || '',
    scanning: false,
    connect: { ssid: '', phase: '', error: '' },
    networks: [],
    known: [],
  };
}

export function mountWifiView(root: HTMLElement, state: AppStateDto, opts?: WifiViewOptions): WifiView {
  const v = new WifiView(state, opts);
  root.replaceChildren(v.el);
  return v;
}
