// SPDX-License-Identifier: GPL-2.0-only
// Nearby receivers, shared by the main, send and Finder windows (Radar.cs,
// RadarView.xaml, RadarView.xaml.cs): a radar (this PC in the middle, devices
// on a ring around it), a list, or the macOS AirDrop grid, and in their place
// what keeps AirDrop from running and what to do about it. A click on a device
// sends the staged files; files dropped on a device (the backend's drop target
// hit-tests `data-drop-device-id`) are sent to it alone.
//
// Everything round is placed from one geometry (computeRadarGeometry), and
// every looping motion goes through anim.ts so snapshots can seek it.

import '../styles/views.css';
import {
  animateTracked,
  cancelTracked,
  CUBIC_OUT,
  FLUENT_CHECK,
  FLUENT_OUT,
  SINE_IN_OUT,
} from '../lib/anim';
import { h, isSnapshot, reducedMotion, setText, show, svgEl } from '../lib/dom';
import { onLocaleChange, t } from '../lib/i18n';
import {
  answerRequest,
  armOrCancelTransfer,
  disarmAllCancels,
  invoke,
  openWindow,
  pickFilesToSend,
  runDiagnosticReport,
  selectQuickMode,
  sendToDevices,
  setDeviceView,
  setReceiveMode,
  startWindowsService,
} from '../lib/tauri';
import { currentTheme, isAllowedArtUrl, onThemeChange } from '../lib/theme';
import type { AppStateDto, DeviceDto, DeviceView, ReceiveMode } from '../types/ipc';
import { showContextMenu, showDeviceContextMenu, type MenuAnchor } from './contextMenu';
import { catMarkSvg, deviceKindIcon, iconSvg, progressRingSvg } from './icons';

// ------------------------------------------------------------------ geometry (Radar.cs RadarGeometry)

/** A device's icon (its circle), in pixels. */
export const NODE = 50;
/** A device's whole box: 4 px padding, icon, name and status below it (CJK lines need the extra pixels). */
export const NODE_W = 112;
export const NODE_H = 4 + NODE + 4 + 18 + 17 + 6;
/** "This PC" in the middle. */
export const HUB = 58;
/** More devices than this go to the list. */
export const MAX_ON_RADAR = 8;
/** The request bubble's height, with its notch and the gap to the icon or the name. */
export const BUBBLE = 70 + 6;

export interface RadarGeometry {
  center: { x: number; y: number };
  orbit: number;
  inner: number;
  outer: number;
}

/**
 * The orbit keeps every device box inside the stage. A box hangs its name
 * below the icon, so the lowest device needs more room than the top one; no
 * count up to MAX_ON_RADAR puts a device lower than sin = 0.93.
 */
export function computeRadarGeometry(width: number, height: number): RadarGeometry {
  const center = { x: width / 2, y: height / 2 };
  const byWidth = width / 2 - NODE_W / 2 - 8;
  const byTop = height / 2 - NODE / 2 - 8;
  const byBottom = (height / 2 - (NODE_H - NODE / 2) - 8) / 0.93;
  // Never so small that an upper device's status line reaches the hub or its receiving ring.
  const orbit = Math.max(HUB / 2 + NODE_H - NODE / 2 + 18, Math.min(byWidth, Math.min(byTop, byBottom)));
  return { center, orbit, inner: orbit * 0.62, outer: orbit * 1.05 };
}

/** Device i of n, evenly spread: the first at the top for odd counts, the pair at the sides for even ones. */
export function radarAngle(i: number, n: number): number {
  return -Math.PI / 2 + (2 * Math.PI * i) / n + (n % 2 === 0 ? Math.PI / n : 0);
}

export function iconCenter(g: RadarGeometry, i: number, n: number): { x: number; y: number } {
  if (n === 1) return { x: g.center.x, y: g.center.y - g.orbit };
  const a = radarAngle(i, n);
  return { x: g.center.x + g.orbit * Math.cos(a), y: g.center.y + g.orbit * Math.sin(a) };
}

// ------------------------------------------------------------------ options

export interface RadarViewOptions {
  /** The send window's smaller heading. */
  compact?: boolean;
  /** The Finder window: no heading, never the radar, always the grid. */
  finderMode?: boolean;
  /** Settings for a tab (defaults to open_window('settings', tab)). */
  onOpenSettings?: (tab: string) => void;
  /** Right-click on a device; return true to suppress the default device menu. */
  onContextMenu?: (device: DeviceDto, anchor: MenuAnchor, ev: MouseEvent) => boolean | void;
}

const BLOCKED_STATES = new Set(['off', 'error', 'service_stopped', 'no_adapter']);
const ALL_VIEWS: DeviceView[] = ['radar', 'list', 'grid'];

/** Modules.ResolveView: the saved view if installed, else the first installed one. */
export function resolveDeviceView(pref: string | undefined, installed: readonly string[] | undefined): DeviceView {
  const offered = ALL_VIEWS.filter((v) => !installed?.length || installed.includes(v));
  const want = (ALL_VIEWS as string[]).includes(pref ?? '') ? (pref as DeviceView) : 'radar';
  return offered.includes(want) ? want : (offered[0] ?? 'radar');
}

/** LAN protocols work without the Wi-Fi radio. */
function lanActive(s: AppStateDto): boolean {
  const m = s.model;
  return m.mtaOn || m.localSendOn || m.xiaomiOn || m.quickShareOn || m.huaweiShareOn || m.otherProtocolOn;
}

function deviceArt(d: DeviceDto): string | null {
  const url = d.artIconUrl ?? currentTheme()?.artUrls?.deviceIcons?.[d.deviceKind] ?? null;
  return url && isAllowedArtUrl(url) ? url : null;
}

function artImg(url: string, size: number): HTMLImageElement {
  return h('img', { src: url, alt: '', width: size, height: size, draggable: 'false' });
}

/** The service's wake (A.Service.Wake), retrying after an error when asked. */
function wakeService(retry: boolean): void {
  invoke<void>('wake_service', { retry }).catch(() => undefined);
}

// ------------------------------------------------------------------ progress ring (Radar.cs ProgressRing)

/** A ProgressRing in a host that turns while nothing is sent yet (seekable). */
class RingCtl {
  readonly host: HTMLDivElement;
  private spin: Animation | null = null;
  private key = '';

  constructor(
    className: string,
    private readonly size: number,
    private readonly thickness: number,
    private stroke: string,
    private readonly track: string,
    private readonly spinMs = 1200,
  ) {
    this.host = h('div', { class: className, hidden: true });
    this.host.style.transformOrigin = '50% 50%';
  }

  set(progress: number, visible: boolean, stroke?: string): void {
    if (stroke) this.stroke = stroke;
    show(this.host, visible);
    if (!visible) {
      this.stopSpin();
      return;
    }
    const waiting = !(progress > 0);
    const key = `${waiting ? -1 : Math.round(Math.min(1, progress) * 1000)}|${this.stroke}`;
    if (key !== this.key) {
      this.key = key;
      this.host.innerHTML = progressRingSvg(progress, this.stroke, this.track, this.size, this.thickness);
      const svg = this.host.firstElementChild as SVGElement | null;
      if (svg) {
        svg.style.width = '100%';
        svg.style.height = '100%';
      }
    }
    if (waiting && !reducedMotion()) this.startSpin();
    else this.stopSpin();
  }

  private startSpin(): void {
    if (this.spin) return;
    this.spin = animateTracked(this.host, [{ transform: 'rotate(0deg)' }, { transform: 'rotate(360deg)' }], {
      duration: this.spinMs,
      iterations: Infinity,
      easing: 'linear',
    });
  }

  private stopSpin(): void {
    cancelTracked(this.spin);
    this.spin = null;
  }

  destroy(): void {
    this.stopSpin();
  }
}

/** A dashed circle that turns (the hub's "starting" ring, a node's waiting ring). */
function dashedSpinner(size: number, inset: number, thickness: number, dash: number, gap: number, color: string): SVGSVGElement {
  const r = size / 2 - inset - thickness / 2;
  return svgEl(
    `<svg class="nd-peer-layer nd-spin-ring" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${size} ${size}" aria-hidden="true" style="transform-origin:50% 50%">` +
      `<circle cx="${size / 2}" cy="${size / 2}" r="${r}" fill="none" stroke="${color}" stroke-width="${thickness}" stroke-dasharray="${dash} ${gap}" stroke-linecap="round"/></svg>`,
  );
}

function spinOf(el: Element, ms: number): Animation {
  return animateTracked(el, [{ transform: 'rotate(0deg)' }, { transform: 'rotate(360deg)' }], {
    duration: ms,
    iterations: Infinity,
    easing: 'linear',
  });
}

// ------------------------------------------------------------------ shared device actions

interface DeviceCtx {
  click(d: DeviceDto, kind: 'node' | 'row' | 'tile' | 'send'): void;
  context(d: DeviceDto, el: HTMLElement, ev: MouseEvent): void;
  answer(requestId: string, accept: boolean): void;
}

function bindDeviceEvents(el: HTMLElement, getDevice: () => DeviceDto, ctx: DeviceCtx, kind: 'node' | 'row' | 'tile'): void {
  el.addEventListener('click', () => ctx.click(getDevice(), kind));
  el.addEventListener('keydown', (ev) => {
    if (ev.target !== el || (ev.key !== 'Enter' && ev.key !== ' ')) return;
    ev.preventDefault();
    ctx.click(getDevice(), kind);
  });
  el.addEventListener('contextmenu', (ev) => {
    ev.preventDefault();
    ctx.context(getDevice(), el, ev);
  });
}

function setDeviceAttrs(el: HTMLElement, d: DeviceDto): void {
  el.dataset.dropDeviceId = d.id;
  el.dataset.deviceId = d.id;
  el.dataset.state = d.state || '';
  el.classList.toggle('is-stale', d.stale);
  el.classList.toggle('is-unsupported', d.unsupported);
  el.classList.toggle('is-busy', d.busy);
}

// ------------------------------------------------------------------ a device on the radar

class RadarNode {
  readonly el: HTMLDivElement;
  private readonly body: HTMLDivElement;
  private readonly icon: HTMLDivElement;
  private readonly glyph: HTMLDivElement;
  private readonly outcome: SVGSVGElement;
  private readonly outcomeCircle: SVGCircleElement;
  private readonly waitRing: SVGSVGElement;
  private readonly sendRing: RingCtl;
  private readonly check: SVGSVGElement;
  private readonly checkPath: SVGPathElement;
  private readonly wave: HTMLDivElement;
  private readonly badge: HTMLDivElement;
  private readonly name: HTMLDivElement;
  private readonly status: HTMLDivElement;
  private readonly bubble: HTMLDivElement;
  private readonly bubbleText: HTMLDivElement;
  private readonly accept: HTMLButtonElement;
  private readonly decline: HTMLButtonElement;
  private readonly notchUp: SVGSVGElement;
  private readonly notchDown: SVGSVGElement;

  private d: DeviceDto;
  private prevState: string | null = null;
  private prevAsked = false;
  private glyphKey = '';
  private pos: { left: number; top: number } | null = null;
  private waitSpin: Animation | null = null;
  private breath: Animation | null = null;

  constructor(d: DeviceDto, ctx: DeviceCtx) {
    this.d = d;
    this.el = h('div.nd-peer-node', { role: 'button', tabindex: '0' });
    this.body = h('div.nd-peer-body');
    this.icon = h('div.nd-peer-icon');

    const glow = h('div.nd-peer-glow');
    const disc = h('div.nd-peer-disc');
    this.outcome = svgEl(
      '<svg class="nd-peer-layer" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 50 50" aria-hidden="true"><circle cx="25" cy="25" r="22.75" fill="none"/></svg>',
    );
    this.outcomeCircle = this.outcome.querySelector('circle')!;
    // Ellipse Margin=1, StrokeThickness 2.5, StrokeDashArray "2.4 2" (in thicknesses).
    this.waitRing = dashedSpinner(50, 1, 2.5, 6, 5, 'var(--nd-asking)');
    this.sendRing = new RingCtl('nd-peer-layer', 48, 3, '--nd-sending', '--nd-border');
    this.sendRing.host.style.inset = '1px';
    this.sendRing.host.style.width = '48px';
    this.sendRing.host.style.height = '48px';
    this.glyph = h('div.nd-peer-glyph');
    // Sent: a check drawn stroke by stroke (dash 12 thicknesses of 2.6 px).
    this.check = svgEl(
      '<svg class="nd-peer-layer" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 50 50" aria-hidden="true">' +
        '<path d="M16,25.5 L22,31.5 L34.5,19" fill="none" stroke="var(--nd-success)" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" stroke-dasharray="31.2 31.2" stroke-dashoffset="0"/></svg>',
    );
    this.checkPath = this.check.querySelector('path')!;
    this.wave = h('div.nd-peer-wave');
    this.badge = h('div.nd-peer-default');
    this.badge.append(svgEl(iconSvg('star', 8)));
    disc.append(this.outcome, this.waitRing, this.sendRing.host, this.glyph, this.check, this.wave);
    this.icon.append(glow, disc, this.badge);

    this.name = h('div.nd-peer-name');
    this.status = h('div.nd-peer-status');
    this.body.append(this.icon, this.name, this.status);

    // The request: wants to send…, accept / decline.
    this.bubble = h('div.nd-ask-bubble', { role: 'group' });
    const notch = (dir: 'up' | 'down') =>
      svgEl(
        `<svg class="nd-ask-notch is-${dir}" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 7" aria-hidden="true">` +
          (dir === 'up'
            ? '<path d="M0,7 L6,1 L12,7" fill="var(--nd-mica-solid)" stroke="var(--nd-bubble-frame)" stroke-width="1"/>'
            : '<path d="M0,0 L6,6 L12,0" fill="var(--nd-mica-solid)" stroke="var(--nd-bubble-frame)" stroke-width="1"/>') +
          '</svg>',
      );
    this.notchUp = notch('up');
    this.notchDown = notch('down');
    this.bubbleText = h('div.nd-ask-text');
    this.accept = h('button.nd-btn-primary.is-small', { type: 'button' });
    this.decline = h('button.nd-btn.is-small', { type: 'button' });
    this.bubble.append(this.notchUp, this.notchDown, this.bubbleText, h('div.nd-ask-actions', null, this.accept, this.decline));
    for (const [btn, yes] of [
      [this.accept, true],
      [this.decline, false],
    ] as const) {
      btn.addEventListener('click', (ev) => {
        ev.stopPropagation();
        if (this.d.ask) ctx.answer(this.d.ask.id, yes);
      });
    }
    this.bubble.addEventListener('click', (ev) => ev.stopPropagation());
    this.bubble.addEventListener('contextmenu', (ev) => ev.stopPropagation());

    this.el.append(this.body, this.bubble);
    bindDeviceEvents(this.el, () => this.d, ctx, 'node');

    // Found: fades in and grows from 80 %.
    if (!reducedMotion()) {
      animateTracked(this.body, [{ opacity: 0 }, { opacity: 1 }], { duration: 250, easing: 'linear' });
      animateTracked(this.body, [{ scale: '0.8' }, { scale: '1' }], { duration: 400, easing: FLUENT_OUT });
    }
    this.update(d);
  }

  update(d: DeviceDto): void {
    this.d = d;
    const state = d.state || '';
    const asked = !!d.ask && !d.ask.receiving;
    const receiving = !!d.ask?.receiving;
    const armed = d.confirmCancel;
    const el = this.el;

    setDeviceAttrs(el, d);
    el.classList.toggle('is-asked', asked);
    el.classList.toggle('is-receiving', receiving);
    el.classList.toggle('is-cancel-armed', armed);
    el.setAttribute('aria-label', d.name);

    // The device's own glyph or art; a red X while a cancel is armed.
    const art = deviceArt(d);
    const showArt = !!art && !armed && state !== 'sent';
    const glyphKey = armed ? 'x' : showArt ? `art:${art}` : `kind:${d.deviceKind}`;
    if (glyphKey !== this.glyphKey) {
      this.glyphKey = glyphKey;
      this.glyph.replaceChildren(
        armed ? svgEl(iconSvg('dismiss', 19)) : showArt ? artImg(art!, 28) : svgEl(deviceKindIcon(d.deviceKind, 20)),
      );
    }
    this.glyph.style.opacity = state === 'sent' && !armed ? '0' : '1';

    // The rings around the icon, one per state.
    const outcome = state === 'sent' ? '--nd-success' : state === 'declined' ? '--nd-declined' : state === 'failed' ? '--nd-failed' : '';
    show(this.outcome, !!outcome);
    if (outcome) {
      const sw = state === 'sent' ? 2.5 : 2;
      this.outcomeCircle.setAttribute('stroke', `var(${outcome})`);
      this.outcomeCircle.setAttribute('stroke-width', String(sw));
      this.outcomeCircle.setAttribute('r', String(24 - sw / 2));
    }
    show(this.waitRing, state === 'asking');
    if (state === 'asking' && !reducedMotion()) this.waitSpin ??= spinOf(this.waitRing, 1600);
    else {
      cancelTracked(this.waitSpin);
      this.waitSpin = null;
    }
    const ringOn = state === 'sending' || state === 'finishing' || state === 'sent';
    this.sendRing.set(state === 'sent' ? 1 : d.progress, ringOn, armed ? '--nd-error' : '--nd-sending');
    // The full ring stays a moment once sent and fades as the green one comes.
    this.sendRing.host.style.opacity = state === 'sent' ? '0' : '1';

    show(this.check, state === 'sent' && !armed);
    show(this.badge, d.isDefault);

    setText(this.name, d.name);
    this.name.title = d.name;
    const status = armed ? t('transfer.confirmCancel') : receiving ? (d.ask?.status ?? '') : d.status;
    setText(this.status, status);
    this.status.title = status;

    // The bubble.
    show(this.bubble, asked);
    if (asked && d.ask) {
      setText(this.bubbleText, d.ask.wants);
      this.bubbleText.title = d.ask.wants;
      setText(this.accept, t('accept'));
      setText(this.decline, t('decline'));
    }

    this.transitions(state, asked);
  }

  /** The one-shot motions of DataTrigger.EnterActions (they also run when first shown). */
  private transitions(state: string, asked: boolean): void {
    const prev = this.prevState;
    this.prevState = state;
    const motion = !reducedMotion();
    if (state !== prev && motion) {
      if (state === 'sending') {
        // Off they go: a blue ring leaves the icon once.
        this.waveOnce(1.7, 0.6, 600, 0);
      } else if (state === 'sent') {
        animateTracked(this.glyph, [{ opacity: 1 }, { opacity: 0 }], { duration: 120, easing: 'linear' });
        animateTracked(this.sendRing.host, [{ opacity: 1 }, { opacity: 0 }], { duration: 240, easing: 'linear' });
        animateTracked(this.outcome, [{ opacity: 0.4 }, { opacity: 1 }], { duration: 160, easing: 'linear' });
        animateTracked(this.checkPath, [{ strokeDashoffset: '31.2' }, { strokeDashoffset: '0' }], {
          duration: 260,
          delay: 60,
          easing: FLUENT_CHECK,
          fill: 'backwards',
        });
        animateTracked(
          this.icon,
          [
            { scale: '1', easing: FLUENT_OUT },
            { scale: '1.1', offset: 140 / 460, easing: FLUENT_OUT },
            { scale: '1' },
          ],
          { duration: 460 },
        );
        this.waveOnce(1.8, 0.7, 700, 80);
      } else if (state === 'declined') {
        // A short shake, once.
        animateTracked(
          this.body,
          [
            { translate: '0px 0px' },
            { translate: '-4px 0px', offset: 0.25 },
            { translate: '4px 0px', offset: 0.75 },
            { translate: '0px 0px' },
          ],
          { duration: 260, easing: 'linear' },
        );
      }
    }

    if (asked && !this.prevAsked && motion) {
      animateTracked(this.bubble, [{ opacity: 0 }, { opacity: 1 }], { duration: 200, easing: 'linear' });
      animateTracked(this.bubble, [{ scale: '0.85' }, { scale: '1' }], { duration: 260, easing: FLUENT_OUT });
    }
    this.prevAsked = asked;
    const glow = this.icon.firstElementChild as HTMLElement;
    if (asked && motion) {
      // The halo breathes while the request waits.
      this.breath ??= animateTracked(glow, [{ scale: '0.94' }, { scale: '1.1' }], {
        duration: 1200,
        iterations: Infinity,
        direction: 'alternate',
        easing: SINE_IN_OUT,
      });
    } else {
      cancelTracked(this.breath);
      this.breath = null;
    }
  }

  private waveOnce(to: number, from: number, ms: number, delay: number): void {
    animateTracked(this.wave, [{ scale: '1', opacity: from }, { scale: String(to), opacity: 0 }], {
      duration: ms,
      delay,
      easing: FLUENT_OUT,
    });
  }

  /** Places the box; a device whose place changed glides there from where it was. */
  place(left: number, top: number, bubbleAbove: boolean): void {
    const was = this.pos;
    this.pos = { left, top };
    this.el.style.left = `${left}px`;
    this.el.style.top = `${top}px`;
    this.bubble.classList.toggle('is-above', bubbleAbove);
    show(this.notchUp, !bubbleAbove);
    show(this.notchDown, bubbleAbove);
    if (was && Math.hypot(was.left - left, was.top - top) > 0.5 && !reducedMotion()) {
      animateTracked(this.el, [{ translate: `${was.left - left}px ${was.top - top}px` }, { translate: '0px 0px' }], {
        duration: 420,
        easing: FLUENT_OUT,
      });
    }
  }

  destroy(): void {
    cancelTracked(this.waitSpin);
    cancelTracked(this.breath);
    this.sendRing.destroy();
    this.el.remove();
  }
}

// ------------------------------------------------------------------ the same device as a row of the list

class ListRow {
  readonly el: HTMLDivElement;
  private readonly iconBox: HTMLDivElement;
  private readonly star: SVGSVGElement;
  private readonly title: HTMLSpanElement;
  private readonly tag: HTMLSpanElement;
  private readonly sub: HTMLDivElement;
  private readonly send: HTMLButtonElement;
  private readonly answer: HTMLDivElement;
  private readonly accept: HTMLButtonElement;
  private readonly decline: HTMLButtonElement;
  private readonly waiting: HTMLSpanElement;
  private readonly bar: HTMLDivElement;
  private readonly inbar: HTMLDivElement;
  private readonly done: HTMLSpanElement;
  private readonly doneText: HTMLSpanElement;
  private d: DeviceDto;
  private glyphKey = '';

  constructor(d: DeviceDto, ctx: DeviceCtx) {
    this.d = d;
    this.el = h('div.nd-list-row', { role: 'group' });
    this.iconBox = h('div.nd-list-icon');
    this.star = svgEl(iconSvg('star', 11));
    this.title = h('span.nd-list-title');
    this.tag = h('span.nd-default-tag');
    this.sub = h('div.nd-list-sub');
    const text = h('div.nd-list-text', null, h('div.nd-list-name-row', null, this.star, this.title, this.tag), this.sub);

    this.send = h('button.nd-btn', { type: 'button' });
    this.send.style.padding = '6px 12px';
    this.send.addEventListener('click', (ev) => {
      ev.stopPropagation();
      ctx.click(this.d, 'send');
    });
    this.accept = h('button.nd-btn-primary', { type: 'button' });
    this.decline = h('button.nd-btn', { type: 'button' });
    for (const [btn, yes] of [
      [this.accept, true],
      [this.decline, false],
    ] as const) {
      btn.style.padding = '6px 12px';
      btn.addEventListener('click', (ev) => {
        ev.stopPropagation();
        if (this.d.ask) ctx.answer(this.d.ask.id, yes);
      });
    }
    this.answer = h('div.nd-row.nd-gap-6', null, this.accept, this.decline);
    this.waiting = h('span.nd-list-waiting');
    this.bar = h('div.nd-progress.nd-list-bar', null, h('div.nd-progress-fill'));
    this.inbar = h('div.nd-progress.nd-list-bar', null, h('div.nd-progress-fill'));
    this.doneText = h('span');
    this.done = h('span.nd-list-done', null, svgEl(iconSvg('check', 12)), this.doneText);
    const trail = h('div.nd-list-trail', null, this.send, this.answer, this.waiting, this.bar, this.inbar, this.done);

    this.el.append(this.iconBox, text, trail);
    this.el.addEventListener('click', () => ctx.click(this.d, 'row'));
    this.el.addEventListener('contextmenu', (ev) => {
      ev.preventDefault();
      ctx.context(this.d, this.el, ev);
    });
    this.update(d);
  }

  update(d: DeviceDto): void {
    this.d = d;
    const state = d.state || '';
    const hasAsk = !!d.ask;
    const receiving = !!d.ask?.receiving;
    const armed = d.confirmCancel;
    setDeviceAttrs(this.el, d);
    this.el.classList.toggle('is-asked', hasAsk);
    this.el.classList.toggle('is-receiving', receiving);
    this.el.classList.toggle('is-cancel-armed', armed);
    this.el.classList.toggle(
      'is-hand',
      armed || receiving || state === 'asking' || state === 'sending' || state === 'finishing',
    );

    const art = deviceArt(d);
    const key = armed ? 'x' : art ? `art:${art}` : `kind:${d.deviceKind}`;
    if (key !== this.glyphKey) {
      this.glyphKey = key;
      this.iconBox.replaceChildren(
        armed ? svgEl(iconSvg('dismiss', 15)) : art ? artImg(art, 22) : svgEl(deviceKindIcon(d.deviceKind, 16)),
      );
    }

    show(this.star, d.isDefault);
    show(this.tag, d.isDefault);
    setText(this.tag, t('def.badge'));
    setText(this.title, d.name);
    this.title.title = d.name;
    const sub = armed ? t('transfer.confirmCancel') : receiving ? (d.ask?.status ?? '') : d.status;
    setText(this.sub, sub);
    this.sub.title = sub;

    // Right side, as the template's triggers (later ones win).
    let sendOn = !d.unsupported;
    let waitingOn = false;
    let barOn = false;
    let doneOn = false;
    let answerOn = false;
    let inbarOn = false;
    if (state === 'asking') [sendOn, waitingOn] = [false, true];
    if (state === 'sending' || state === 'finishing') [sendOn, barOn] = [false, true];
    if (state === 'sent') [sendOn, doneOn] = [false, true];
    if (hasAsk) [sendOn, answerOn] = [false, true];
    if (receiving) [answerOn, inbarOn] = [false, true];
    show(this.send, sendOn);
    show(this.waiting, waitingOn);
    show(this.bar, barOn);
    show(this.done, doneOn);
    show(this.answer, answerOn);
    show(this.inbar, inbarOn);
    setText(this.send, t('dev.send'));
    setText(this.waiting, t('dev.waiting'));
    setText(this.doneText, t('dev.sent'));
    setText(this.accept, t('accept'));
    setText(this.decline, t('decline'));
    this.bar.style.setProperty('--p', String(Math.max(0, Math.min(1, d.progress))));
    this.inbar.style.setProperty('--p', String(Math.max(0, Math.min(1, d.ask?.progress ?? 0))));
  }

  destroy(): void {
    this.el.remove();
  }
}

// ------------------------------------------------------------------ a device as a tile (macOS AirDrop)

class GridTile {
  readonly el: HTMLDivElement;
  private readonly glyph: HTMLDivElement;
  private readonly ring: RingCtl;
  private readonly done: SVGSVGElement;
  private readonly name: HTMLDivElement;
  private readonly sub: HTMLDivElement;
  private readonly answer: HTMLDivElement;
  private readonly accept: HTMLButtonElement;
  private readonly decline: HTMLButtonElement;
  private d: DeviceDto;
  private glyphKey = '';

  constructor(d: DeviceDto, ctx: DeviceCtx) {
    this.d = d;
    this.el = h('div.nd-grid-tile', { role: 'button', tabindex: '0' });
    this.glyph = h('div.nd-grid-glyph');
    this.ring = new RingCtl('nd-grid-ring', 62, 3, '--nd-sending', '--nd-border');
    this.done = svgEl(iconSvg('check', 14));
    this.done.classList.add('nd-grid-done');
    const disc = h('div.nd-grid-disc', null, this.glyph, this.ring.host, this.done);
    this.name = h('div.nd-grid-name');
    this.sub = h('div.nd-grid-sub');
    this.accept = h('button.nd-btn-primary.is-small', { type: 'button' });
    this.decline = h('button.nd-btn.is-small', { type: 'button' });
    for (const [btn, yes] of [
      [this.accept, true],
      [this.decline, false],
    ] as const) {
      btn.addEventListener('click', (ev) => {
        ev.stopPropagation();
        if (this.d.ask) ctx.answer(this.d.ask.id, yes);
      });
    }
    this.answer = h('div.nd-grid-answer', null, this.accept, this.decline);
    this.el.append(disc, this.name, this.sub, this.answer);
    bindDeviceEvents(this.el, () => this.d, ctx, 'tile');
    this.update(d);
  }

  update(d: DeviceDto): void {
    this.d = d;
    const state = d.state || '';
    const hasAsk = !!d.ask;
    setDeviceAttrs(this.el, d);
    this.el.classList.toggle('is-asked', hasAsk);
    this.el.setAttribute('aria-label', d.name);
    const art = deviceArt(d);
    const key = art ? `art:${art}` : `kind:${d.deviceKind}`;
    if (key !== this.glyphKey) {
      this.glyphKey = key;
      this.glyph.replaceChildren(art ? artImg(art, 40) : svgEl(deviceKindIcon(d.deviceKind, 28)));
    }
    this.ring.set(d.progress, state === 'sending' || state === 'finishing');
    show(this.done, state === 'sent');
    setText(this.name, d.name);
    this.name.title = d.name;
    const sub = d.confirmCancel ? t('transfer.confirmCancel') : d.status;
    setText(this.sub, sub);
    this.sub.title = sub;
    show(this.sub, !hasAsk);
    show(this.answer, hasAsk);
    setText(this.accept, t('accept'));
    setText(this.decline, t('decline'));
  }

  destroy(): void {
    this.ring.destroy();
    this.el.remove();
  }
}

// ------------------------------------------------------------------ keyed collections

class Keyed<T extends { el: HTMLElement; update(d: DeviceDto): void; destroy(): void }> {
  readonly items = new Map<string, T>();
  constructor(
    private readonly host: HTMLElement,
    private readonly make: (d: DeviceDto) => T,
  ) {}

  sync(devices: readonly DeviceDto[]): T[] {
    const seen = new Set<string>();
    const ordered: T[] = [];
    for (const d of devices) {
      seen.add(d.id);
      let item = this.items.get(d.id);
      if (item) item.update(d);
      else {
        item = this.make(d);
        this.items.set(d.id, item);
      }
      ordered.push(item);
    }
    for (const [id, item] of this.items) {
      if (!seen.has(id)) {
        item.destroy();
        this.items.delete(id);
      }
    }
    // Keep DOM order = device order (focus order, list order).
    let cursor: ChildNode | null = this.host.firstChild;
    for (const item of ordered) {
      if (item.el === cursor) cursor = cursor.nextSibling;
      else this.host.insertBefore(item.el, cursor);
    }
    return ordered;
  }

  clear(): void {
    for (const item of this.items.values()) item.destroy();
    this.items.clear();
  }
}

// ------------------------------------------------------------------ the view

export class RadarView {
  readonly el: HTMLDivElement;
  private readonly opts: RadarViewOptions;
  private state: AppStateDto;

  // header
  private readonly heading: HTMLHeadingElement;
  private readonly switchBox: HTMLDivElement;
  private readonly segments: Record<DeviceView, HTMLButtonElement>;
  // stage & layers
  private readonly stage: HTMLDivElement;
  private readonly radarLayer: HTMLDivElement;
  private readonly listLayer: HTMLDivElement;
  private readonly gridLayer: HTMLDivElement;
  private readonly blocked: HTMLDivElement;
  // radar parts
  private readonly inner: HTMLDivElement;
  private readonly orbit: HTMLDivElement;
  private readonly ripples: HTMLDivElement[];
  private readonly halo: HTMLDivElement;
  private readonly hub: HTMLDivElement;
  private readonly hubSpinner: SVGSVGElement;
  private readonly hubRing: RingCtl;
  private readonly hubWave: HTMLDivElement;
  private readonly hubIcon: HTMLDivElement;
  private readonly hubLabel: HTMLDivElement;
  private readonly nodesHost: HTMLDivElement;
  private readonly hint: HTMLDivElement;
  private readonly hintTitle: HTMLDivElement;
  private readonly hintText: HTMLDivElement;
  private readonly hintButton: HTMLButtonElement;
  // grid parts
  private readonly identityMark: HTMLDivElement;
  private readonly identityShowAs: HTMLDivElement;
  private readonly identityName: HTMLDivElement;
  private readonly gridHeading: HTMLDivElement;
  private readonly gridEmpty: HTMLDivElement;
  private readonly gridHint: HTMLDivElement;
  private readonly discoverLabel: HTMLSpanElement;
  private readonly discoverButton: HTMLButtonElement;
  // blocked parts
  private readonly blockedIcon: HTMLDivElement;
  private readonly blockedTitle: HTMLDivElement;
  private readonly blockedText: HTMLDivElement;
  private readonly blockedAction: HTMLButtonElement;
  private readonly blockedReport: HTMLButtonElement;

  private readonly nodes: Keyed<RadarNode>;
  private readonly rows: Keyed<ListRow>;
  private readonly tiles: Keyed<GridTile>;
  private nodeOrder: RadarNode[] = [];

  private view: DeviceView;
  private settingsView: string;
  private hintShown = false;
  private rippleAnims: Animation[] = [];
  private breathAnims: Animation[] = [];
  private hubSpin: Animation | null = null;
  private savedSeq: number;
  private saved = false;
  private savedTimer = 0;
  private hubKey = '';
  private armedId: string | null = null;
  private armTimer = 0;
  private suppressContext = false;
  private dropHoverEl: HTMLElement | null = null;
  private readonly cleanups: (() => void)[] = [];
  private readonly resize: ResizeObserver | null;
  private readonly ctx: DeviceCtx;

  constructor(state: AppStateDto, opts: RadarViewOptions = {}) {
    this.state = state;
    this.opts = opts;
    this.savedSeq = state.model.savedPulseSeq;
    this.settingsView = state.settings.deviceView;
    this.view = opts.finderMode
      ? 'grid'
      : resolveDeviceView(state.settings.deviceView || currentTheme()?.defaultView || 'radar', state.modules.installedViews);

    this.ctx = {
      click: (d, kind) => this.onDeviceClick(d, kind),
      context: (d, el, ev) => this.onDeviceContext(d, el, ev),
      answer: (id, yes) => void answerRequest(id, yes),
    };

    this.el = h('div.nd-radar-view');
    if (opts.compact) this.el.classList.add('is-compact');
    if (opts.finderMode) this.el.classList.add('is-finder', 'is-fill');

    // ---- header: section title and the radar / list / grid switch
    this.heading = h('h2.nd-h14.nd-radar-heading');
    this.segments = {} as Record<DeviceView, HTMLButtonElement>;
    this.switchBox = h('div.nd-segment-box', { role: 'radiogroup' });
    for (const v of ALL_VIEWS) {
      const b = h('button.nd-segment', { type: 'button', role: 'radio', 'data-view': v });
      b.addEventListener('click', () => this.chooseView(v));
      this.segments[v] = b;
      this.switchBox.append(b);
    }
    const head = h(
      'div.nd-radar-head',
      null,
      h('div.nd-radar-title', null, h('span.nd-manga-accent'), this.heading),
      this.switchBox,
    );

    // ---- stage
    this.stage = h('div.nd-radar.nd-radar-stage');

    // radar layer
    this.radarLayer = h('div.nd-radar-layer');
    const rings = h('div.nd-radar-rings');
    this.ripples = [h('div.nd-radar-ripple'), h('div.nd-radar-ripple')];
    this.halo = h('div.nd-radar-halo');
    this.orbit = h('div.nd-radar-ring');
    this.inner = h('div.nd-radar-ring');
    this.hub = h('div.nd-radar-hub', { role: 'img' });
    this.hubSpinner = dashedSpinner(58, 0, 2.5, 6, 6, 'var(--nd-accent)');
    this.hubSpinner.setAttribute('hidden', '');
    this.hubRing = new RingCtl('nd-hub-ring', 68, 3, '--nd-sending', '--nd-border');
    this.hubWave = h('div.nd-hub-wave');
    this.hubIcon = h('div.nd-hub-icon');
    this.hub.append(h('div.nd-hub-disc'), this.hubSpinner, this.hubRing.host, this.hubWave, this.hubIcon);
    this.hubLabel = h('div.nd-hub-label');
    rings.append(...this.ripples, this.halo, this.orbit, this.inner, this.hub, this.hubLabel);
    this.nodesHost = h('div.nd-radar-layer', { role: 'list' });
    this.nodesHost.style.pointerEvents = 'none';
    this.hintTitle = h('div.nd-radar-hint-title.nd-wrap');
    this.hintText = h('div.nd-radar-hint-text.nd-wrap');
    this.hintButton = h('button.nd-btn-primary', { type: 'button' });
    this.hintButton.addEventListener('click', () => wakeService(false));
    this.hint = h('div.nd-radar-hint', null, this.hintTitle, this.hintText, this.hintButton);
    this.radarLayer.append(h('div.nd-halftone.nd-radar-halftone'), rings, this.nodesHost, this.hint);

    // list layer
    this.listLayer = h('div.nd-radar-list.nd-scroll', { hidden: true });
    const list = h('div.nd-list', { role: 'list' });
    this.listLayer.append(list);

    // grid layer: this PC on top, devices as tiles, who can find us below
    this.gridLayer = h('div.nd-radar-grid', { hidden: true });
    this.identityMark = h('div.nd-grid-monogram');
    this.identityShowAs = h('div.nd-dim11');
    this.identityName = h('div.nd-grid-identity-name.nd-ellipsis');
    const identity = h(
      'div.nd-grid-identity',
      null,
      this.identityMark,
      h('div.nd-col', { style: 'min-width:0' }, this.identityShowAs, this.identityName),
    );
    this.gridHeading = h('div.nd-grid-heading');
    this.gridEmpty = h('div.nd-dim11.nd-wrap', { style: 'font-size:12px;margin-top:6px' });
    const grid = h('div.nd-grid', { role: 'list' });
    const gridScroll = h('div.nd-grid-scroll.nd-scroll', null, this.gridEmpty, grid);
    this.gridHint = h('div.nd-dim11.nd-wrap');
    this.discoverLabel = h('span');
    this.discoverButton = h('button.nd-btn-link', { type: 'button', 'aria-haspopup': 'menu' });
    this.discoverButton.addEventListener('click', () => this.openDiscoverMenu());
    const discover = h('div.nd-grid-discover', null, this.discoverLabel, this.discoverButton, svgEl(iconSvg('chevron-down', 8)));
    this.gridLayer.append(identity, this.gridHeading, gridScroll, h('div.nd-grid-footer', null, this.gridHint, discover));

    // blocked
    this.blocked = h('div.nd-radar-blocked', { hidden: true });
    this.blockedIcon = h('div.nd-blocked-icon');
    this.blockedTitle = h('div.nd-blocked-title.nd-wrap');
    this.blockedText = h('div.nd-blocked-text.nd-wrap');
    this.blockedAction = h('button.nd-btn-primary', { type: 'button' });
    this.blockedAction.addEventListener('click', () => this.onBlockedAction());
    this.blockedReport = h('button.nd-btn', { type: 'button' });
    this.blockedReport.addEventListener('click', () => void runDiagnosticReport());
    this.blocked.append(
      h(
        'div.nd-blocked-body',
        null,
        this.blockedIcon,
        this.blockedTitle,
        this.blockedText,
        h('div.nd-blocked-actions', null, this.blockedAction, this.blockedReport),
      ),
    );

    this.stage.append(this.radarLayer, this.listLayer, this.gridLayer, this.blocked);
    this.el.append(head, this.stage);

    this.nodes = new Keyed(this.nodesHost, (d) => {
      const n = new RadarNode(d, this.ctx);
      n.el.style.pointerEvents = 'auto';
      return n;
    });
    this.rows = new Keyed(list, (d) => new ListRow(d, this.ctx));
    this.tiles = new Keyed(grid, (d) => new GridTile(d, this.ctx));

    // Layout follows the stage's size.
    this.resize =
      typeof ResizeObserver === 'function' ? new ResizeObserver(() => this.layout()) : null;
    this.resize?.observe(this.radarLayer);

    // Armed cancel: outside click, right click, Esc and 3 s disarm it.
    const onDown = (ev: PointerEvent) => {
      if (!this.armedId || !this.el.isConnected) return;
      const host = (ev.target as Element | null)?.closest?.('[data-device-id]') as HTMLElement | null;
      if (ev.button === 2) {
        this.suppressContext = true;
        this.disarm();
        return;
      }
      if (host?.dataset.deviceId === this.armedId) return;
      this.disarm();
    };
    const onKey = (ev: KeyboardEvent) => {
      if (this.armedId && ev.key === 'Escape') {
        ev.preventDefault();
        this.disarm();
      }
    };
    document.addEventListener('pointerdown', onDown, true);
    document.addEventListener('keydown', onKey, true);
    this.cleanups.push(
      () => document.removeEventListener('pointerdown', onDown, true),
      () => document.removeEventListener('keydown', onKey, true),
      onLocaleChange(() => this.update(this.state)),
      onThemeChange(() => {
        this.hubKey = '';
        this.update(this.state);
      }),
    );

    this.update(state);
    // A snapshot of "files just stored" shows the green hub straight away.
    if (isSnapshot() && state.model.savedPulseSeq > 0) this.triggerHubStoredPulse();
  }

  // ---------------------------------------------------------------- public

  /** Applies a new app state. */
  update(state: AppStateDto): void {
    this.state = state;
    const m = state.model;
    const devices = state.devices;
    const air = String(m.air);
    const none = devices.length === 0;
    const lan = lanActive(state);
    const ready = air === 'ready' || (lan && !none);
    const blocked = !lan && BLOCKED_STATES.has(air);

    // The saved view changed elsewhere (another window): follow it.
    if (!this.opts.finderMode && state.settings.deviceView !== this.settingsView) {
      this.settingsView = state.settings.deviceView;
      this.view = resolveDeviceView(this.settingsView, state.modules.installedViews);
    }

    // Header.
    setText(this.heading, t('main.nearby'));
    const installed = state.modules.installedViews ?? [];
    const offered = ALL_VIEWS.filter((v) => !installed.length || installed.includes(v));
    show(this.switchBox, offered.length > 1);
    for (const v of ALL_VIEWS) {
      const b = this.segments[v];
      show(b, offered.includes(v));
      const on = this.view === v;
      b.classList.toggle('is-checked', on);
      b.setAttribute('aria-checked', String(on));
      const key = `view.${v}`;
      if (b.dataset.label !== t(key)) {
        b.dataset.label = t(key);
        b.replaceChildren(svgEl(iconSvg(v, 12)), h('span', null, t(key)));
      }
    }
    this.segments.radar.disabled = devices.length > MAX_ON_RADAR;

    // Which layer.
    const showList = !this.opts.finderMode && (this.view === 'list' || devices.length > MAX_ON_RADAR);
    const showGrid = this.view === 'grid';
    const list = !blocked && ready && !none && showList;
    const grid = !blocked && !list && showGrid;
    const radar = !blocked && !list && !grid;
    show(this.blocked, blocked);
    show(this.radarLayer, radar);
    show(this.listLayer, list);
    show(this.gridLayer, grid);
    this.stage.dataset.layer = blocked ? 'blocked' : list ? 'list' : grid ? 'grid' : 'radar';

    // Devices.
    show(this.nodesHost, ready);
    this.nodeOrder = this.nodes.sync(devices.length <= MAX_ON_RADAR ? devices : []);
    this.rows.sync(devices);
    this.tiles.sync(devices);

    if (grid) this.updateIdentity();
    show(this.gridEmpty, grid && none);
    setText(this.gridEmpty, t('radar.looking'));

    if (blocked) this.showBlocked(air);

    // Below the hub: looking (no device yet), standby, starting.
    let title = '';
    let text = '';
    let button = '';
    if (air === 'ready' && none) {
      title = t('radar.looking');
      text = t(
        m.radioDeaf
          ? 'radar.deaf'
          : m.contactsOnly > 0
            ? 'radar.contactsOnly'
            : m.discoveryBeaconUnavailable
              ? 'radar.noBeacon'
              : 'radar.lookingHint',
      );
    } else if (air === 'standby') {
      text = t('radar.standby');
      button = t('radar.wake');
    } else if (air === 'starting') {
      text = t('status.starting');
    }
    setText(this.hintTitle, title);
    show(this.hintTitle, !!title);
    setText(this.hintText, text);
    show(this.hintText, !!text);
    this.hintText.classList.toggle('is-alone', !title);
    setText(this.hintButton, button);
    show(this.hintButton, !!button);
    const hint = !!title || !!text;
    show(this.hint, hint && !blocked);
    this.hintShown = hint;

    // Rings dashed on standby; ripples and breath while listening; the hub's ring turns while starting.
    for (const ring of [this.inner, this.orbit]) ring.classList.toggle('is-dashed', air === 'standby');
    const motion = !reducedMotion();
    this.setRipple(air === 'ready' && radar && motion);
    this.setBreathe(air === 'ready' && radar && motion);
    this.setHubSpin(air === 'starting' && radar);

    // The hub.
    setText(this.hubLabel, t('radar.thisPc'));
    this.hub.setAttribute('aria-label', t('radar.thisPc'));
    this.hubLook();
    this.hubReceiving();

    // Files stored since last time: the hub pulses green.
    if (m.savedPulseSeq !== this.savedSeq) {
      const grew = m.savedPulseSeq > this.savedSeq;
      this.savedSeq = m.savedPulseSeq;
      if (grew) this.triggerHubStoredPulse();
    }

    this.syncArmed(devices);
    this.layout();
  }

  /**
   * Files sent to this PC are saved: green with a check mark for three
   * seconds, a pop and a green ring leaving the hub once.
   */
  triggerHubStoredPulse(): void {
    this.saved = true;
    this.hubKey = '';
    this.hubLook();
    this.hubRing.set(0, false);
    if (!reducedMotion()) {
      animateTracked(
        this.hub,
        [
          { scale: '1', easing: FLUENT_OUT },
          { scale: '1.15', offset: 160 / 420, easing: FLUENT_OUT },
          { scale: '1' },
        ],
        { duration: 420 },
      );
      animateTracked(this.hubIcon, [{ opacity: 0 }, { opacity: 1 }], { duration: 200, easing: 'linear' });
      animateTracked(this.hubIcon, [{ scale: '0.5' }, { scale: '1' }], { duration: 320, easing: FLUENT_OUT });
      animateTracked(this.hubWave, [{ scale: '1', opacity: 0.7 }, { scale: '1.8', opacity: 0 }], {
        duration: 700,
        easing: FLUENT_OUT,
      });
    }
    window.clearTimeout(this.savedTimer);
    // Snapshots hold the done look; the app returns to normal after 3 s.
    if (!isSnapshot()) {
      this.savedTimer = window.setTimeout(() => {
        this.saved = false;
        this.hubKey = '';
        this.hubLook();
        this.hubReceiving();
      }, 3000);
    }
  }

  /**
   * Drag hover from WebView2's drop target (nd://drop-hover): highlights the
   * device under (x, y) and returns it, or null when none (or it cannot take files).
   */
  setDropHover(x: number, y: number, active: boolean): DeviceDto | null {
    const target = active ? this.deviceElementAt(x, y) : null;
    const device = target ? this.state.devices.find((d) => d.id === target.dataset.dropDeviceId) : undefined;
    const accepts = !!device && !device.busy && !device.stale;
    const next = accepts ? target : null;
    if (next !== this.dropHoverEl) {
      this.dropHoverEl?.removeAttribute('data-drop-hover');
      next?.setAttribute('data-drop-hover', 'true');
      this.dropHoverEl = next;
    }
    return accepts ? device! : null;
  }

  /** The device element (node, row or tile) under a client point inside this view. */
  deviceElementAt(x: number, y: number): HTMLElement | null {
    const hit = document.elementFromPoint(x, y);
    const el = hit?.closest('[data-drop-device-id]') as HTMLElement | null;
    return el && this.el.contains(el) ? el : null;
  }

  destroy(): void {
    for (const c of this.cleanups) c();
    this.resize?.disconnect();
    window.clearTimeout(this.savedTimer);
    window.clearTimeout(this.armTimer);
    if (this.armedId) disarmAllCancels();
    this.setRipple(false);
    this.setBreathe(false);
    this.setHubSpin(false);
    this.hubRing.destroy();
    this.nodes.clear();
    this.rows.clear();
    this.tiles.clear();
    this.el.remove();
  }

  // ---------------------------------------------------------------- views

  private chooseView(v: DeviceView): void {
    if (this.view === v) return;
    this.view = v;
    // The Finder window forces the grid; that must not overwrite the panel's choice.
    if (!this.opts.finderMode) {
      this.settingsView = v;
      void setDeviceView(v);
    }
    this.update(this.state);
    const layer = this.stage.dataset.layer === 'list' ? this.listLayer : this.stage.dataset.layer === 'grid' ? this.gridLayer : this.radarLayer;
    if (!reducedMotion()) {
      animateTracked(layer, [{ opacity: 0, translate: '0px 8px' }, { opacity: 1, translate: '0px 0px' }], {
        duration: 220,
        easing: FLUENT_OUT,
      });
    }
  }

  // ---------------------------------------------------------------- layout

  private layout(): void {
    const w = this.radarLayer.clientWidth;
    const hgt = this.radarLayer.clientHeight;
    if (w <= 0 || hgt <= 0) return;
    const g = computeRadarGeometry(w, hgt);
    // A hint below the hub lifts it to 40 % of the height, clear of the text.
    const cx = g.center.x;
    const cy = this.hintShown ? hgt * 0.4 : g.center.y;
    const circle = (el: HTMLElement, r: number) => {
      el.style.width = el.style.height = `${2 * r}px`;
      el.style.left = `${cx - r}px`;
      el.style.top = `${cy - r}px`;
    };
    circle(this.inner, g.inner);
    circle(this.orbit, g.orbit);
    for (const r of this.ripples) circle(r, g.outer);
    circle(this.hub, HUB / 2);
    circle(this.halo, HUB / 2 + 14);
    this.hubLabel.style.left = `${cx - 60}px`;
    this.hubLabel.style.top = `${cy + HUB / 2 + 9}px`; // clear of the receiving ring

    // Devices sit with their icon centered on the orbit (RadarPanel).
    const n = this.nodeOrder.length;
    this.nodeOrder.forEach((node, i) => {
      const p = iconCenter(g, i, n);
      const top = p.y - 4 - NODE / 2;
      const roomAbove = top - BUBBLE >= 0;
      const roomBelow = top + NODE_H + BUBBLE <= hgt;
      const upper = p.y < g.center.y - 1;
      const above = upper ? roomAbove || !roomBelow : !roomBelow && roomAbove;
      node.place(p.x - NODE_W / 2, top, above);
    });
  }

  // ---------------------------------------------------------------- motion loops

  /**
   * Two rings that grow from the hub and fade, half a period apart (2.8 s,
   * CubicEase out, 0.26 → 1 scale, 0.26 → 0 opacity). Each starts transparent,
   * so the second one shows nothing during its delay.
   */
  private setRipple(on: boolean): void {
    if (on === this.rippleAnims.length > 0) return;
    if (!on) {
      for (const a of this.rippleAnims) cancelTracked(a);
      this.rippleAnims = [];
      return;
    }
    const period = 2800;
    this.rippleAnims = this.ripples.map((r, i) =>
      animateTracked(r, [{ transform: 'scale(0.26)', opacity: 0.26 }, { transform: 'scale(1)', opacity: 0 }], {
        duration: period,
        delay: (period * i) / this.ripples.length,
        iterations: Infinity,
        easing: CUBIC_OUT,
      }),
    );
  }

  /** The hub's halo swells and fades, and the guide rings brighten with it (1.8 s each way). */
  private setBreathe(on: boolean): void {
    if (on === this.breathAnims.length > 0) return;
    if (!on) {
      for (const a of this.breathAnims) cancelTracked(a);
      this.breathAnims = [];
      return;
    }
    const opts: KeyframeAnimationOptions = {
      duration: 1800,
      iterations: Infinity,
      direction: 'alternate',
      easing: SINE_IN_OUT,
    };
    this.breathAnims = [
      animateTracked(this.halo, [{ transform: 'scale(0.86)', opacity: 0.95 }, { transform: 'scale(1.14)', opacity: 0.35 }], opts),
      animateTracked(this.inner, [{ opacity: 0.65 }, { opacity: 1 }], opts),
      animateTracked(this.orbit, [{ opacity: 0.65 }, { opacity: 1 }], opts),
    ];
  }

  private setHubSpin(on: boolean): void {
    show(this.hubSpinner, on);
    if (on && !reducedMotion()) this.hubSpin ??= spinOf(this.hubSpinner, 1600);
    else {
      cancelTracked(this.hubSpin);
      this.hubSpin = null;
    }
  }

  // ---------------------------------------------------------------- hub

  /** This PC as usual (laptop or desktop), custom art, the cat mark, or done receiving (green check). */
  private hubLook(): void {
    const theme = currentTheme();
    const done = this.saved;
    const artUrl = theme?.artUrls?.hubIcon;
    const art = !done && artUrl && isAllowedArtUrl(artUrl) ? artUrl : null;
    const cat = !done && !art && (theme?.useCatMark ?? theme?.brandMark === 'cat');
    const setting = this.state.settings.hubIcon;
    const laptop = setting !== 'desktop'; // "auto" reads as a laptop: windrop lives on Wi-Fi machines
    const key = done ? 'done' : art ? `art:${art}` : cat ? 'cat' : laptop ? 'laptop' : 'desktop';
    if (key === this.hubKey) return;
    this.hubKey = key;
    this.hub.classList.toggle('is-saved', done);
    this.hub.classList.toggle('is-art', !!art || !!cat);
    this.hubIcon.replaceChildren(
      done
        ? svgEl(iconSvg('check', 22))
        : art
          ? artImg(art, 36)
          : cat
            ? svgEl(catMarkSvg(40))
            : svgEl(iconSvg(laptop ? 'laptop' : 'desktop', 22)),
    );
  }

  /** This PC turns a progress ring while it receives (the first transfer under way). */
  private hubReceiving(): void {
    const r = this.state.devices.find((d) => d.ask?.receiving)?.ask ?? null;
    this.hubRing.set(r?.progress ?? 0, !!r && !this.saved);
  }

  // ---------------------------------------------------------------- grid identity & discover

  private updateIdentity(): void {
    const s = this.state.settings;
    const name = s.deviceName?.trim() || s.deviceNameFromPc?.trim() || t('radar.thisPc');
    setText(this.identityName, name);
    this.identityName.title = name;
    const first = Array.from(name)[0] ?? '?';
    setText(this.identityMark, first.toLocaleUpperCase());
    setText(this.identityShowAs, t('airdrop.showAs'));
    setText(this.gridHeading, t('airdrop.myDevices'));
    setText(this.gridHint, t('airdrop.hint'));
    setText(this.discoverLabel, t('airdrop.discover'));
    setText(
      this.discoverButton,
      t({ contacts: 'aid.contacts', off: 'airdrop.off', everyone: 'recv.everyone' }[this.currentReceive()]),
    );
  }

  /** Everyone, Contacts Only or Off: the three states of the footer link. */
  private currentReceive(): ReceiveMode {
    const s = this.state;
    if (!s.model.allow) return 'off';
    return s.settings.receive === 'contacts' && s.settings.appleIdOn ? 'contacts' : 'everyone';
  }

  private openDiscoverMenu(): void {
    const cur = this.currentReceive();
    const item = (key: string, mode: ReceiveMode) => ({
      label: t(key),
      checkable: true,
      checked: cur === mode,
      onClick: () => void setReceiveMode(mode),
    });
    showContextMenu(
      [item('recv.everyone', 'everyone'), item('aid.contacts', 'contacts'), item('airdrop.off', 'off')],
      this.discoverButton,
    );
  }

  // ---------------------------------------------------------------- blocked

  private showBlocked(air: string): void {
    const m = this.state.model;
    const [icon, color, title, text, action, report]: [string, string, string, string, string, boolean] =
      air === 'off'
        ? ['power', '--nd-text-3', t('status.off'), t('radar.offHint'), t('radar.turnOn'), false]
        : air === 'error'
          ? ['error', '--nd-error', t('status.error'), m.detail, t('radar.retry'), true]
          : air === 'service_stopped'
            ? ['error', '--nd-error', t('status.noService'), t('radar.serviceHint'), t('radar.startService'), true]
            : ['wifi', '--nd-warn', t('radar.noCard'), t('radar.noCardHint'), t('radar.chooseCard'), false];
    if (this.blockedIcon.dataset.icon !== icon) {
      this.blockedIcon.dataset.icon = icon;
      this.blockedIcon.replaceChildren(svgEl(iconSvg(icon, 22)));
    }
    this.blockedIcon.style.color = `var(${color})`;
    setText(this.blockedTitle, title);
    setText(this.blockedText, text);
    show(this.blockedText, !!text);
    setText(this.blockedAction, action);
    setText(this.blockedReport, t('tray.report'));
    show(this.blockedReport, report);
  }

  private onBlockedAction(): void {
    switch (String(this.state.model.air)) {
      case 'off':
        void selectQuickMode('concurrent');
        break;
      case 'error':
        wakeService(true);
        break;
      case 'service_stopped':
        startWindowsService().catch(() => undefined);
        break;
      default:
        this.openSettings('hardware');
    }
  }

  private openSettings(tab: string): void {
    if (this.opts.onOpenSettings) this.opts.onOpenSettings(tab);
    else void openWindow('settings', tab);
  }

  // ---------------------------------------------------------------- sending & cancel

  private onDeviceClick(d: DeviceDto, kind: 'node' | 'row' | 'tile' | 'send'): void {
    if (kind !== 'send' && this.handleCancelClick(d)) return;
    if (kind === 'row') return; // a row sends from its button
    if (this.armedId) this.disarm();
    void this.send(d);
  }

  /** First click during a transfer arms the cancel, the second cancels it. */
  private handleCancelClick(d: DeviceDto): boolean {
    if (!d.canCancel) return false;
    void armOrCancelTransfer(d.id);
    return true;
  }

  /** A click sends the staged files, or asks for some first. */
  private async send(d: DeviceDto): Promise<void> {
    if (d.busy || (d.stale && !/xiaomi/i.test(d.protocol))) return;
    try {
      if (this.state.files.length > 0) {
        await sendToDevices([d.id]);
        return;
      }
      const picked = await pickFilesToSend();
      if (picked.length > 0) await sendToDevices([d.id], picked);
    } catch (err) {
      console.warn('[nd] send failed', err);
    }
  }

  private onDeviceContext(d: DeviceDto, el: HTMLElement, ev: MouseEvent): void {
    if (this.suppressContext) {
      this.suppressContext = false;
      return;
    }
    if (d.forAsk) return;
    const anchor: MenuAnchor = ev.clientX || ev.clientY ? { x: ev.clientX, y: ev.clientY } : el;
    if (this.opts.onContextMenu?.(d, anchor, ev)) return;
    showDeviceContextMenu(d, this.state.pluginPeerMenus, anchor);
  }

  private syncArmed(devices: readonly DeviceDto[]): void {
    const id = devices.find((d) => d.confirmCancel)?.id ?? null;
    if (id === this.armedId) return;
    this.armedId = id;
    window.clearTimeout(this.armTimer);
    if (id) this.armTimer = window.setTimeout(() => this.disarm(), 3000);
  }

  private disarm(): void {
    window.clearTimeout(this.armTimer);
    if (!this.armedId) return;
    this.armedId = null;
    void disarmAllCancels();
  }
}
