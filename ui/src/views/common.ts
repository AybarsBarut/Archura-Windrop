// SPDX-License-Identifier: GPL-2.0-only
// Building blocks shared by the settings, Wi-Fi, history and dialog views:
// the WPF styles of App.xaml (WinToggle, Segment, ModeCard, WinCombo, CardPad,
// the experimental badge) and the 40 px title bar every secondary window has.

import '../styles/views.css';
import '../styles/windows.css';
import { iconSvg, type IconName } from '../components/icons';
import { currentWindowAction, h, svgEl } from '../lib/dom';
import { hasKey, t } from '../lib/i18n';

/** `t(key)`, or `fallback` while the locale files do not have the key yet. */
export function tr(key: string, fallback: string): string {
  return hasKey(key) ? t(key) : fallback;
}

/** WinToggle: a 38 x 20 switch. */
export function toggle(checked: boolean, onChange: (on: boolean) => void, label = ''): HTMLInputElement {
  const input = h('input.nd-toggle', { type: 'checkbox', role: 'switch', 'aria-label': label || null });
  input.checked = checked;
  input.addEventListener('change', () => onChange(input.checked));
  return input;
}

export interface SegmentGroup<T extends string> {
  el: HTMLDivElement;
  value: T;
  set(value: T): void;
}

/** SegmentBox + Segment radio buttons. */
export function segments<T extends string>(
  items: readonly (readonly [T, string])[],
  value: T,
  onPick?: (value: T) => void,
): SegmentGroup<T> {
  const el = h('div.nd-segment-box', { role: 'radiogroup' });
  const buttons = new Map<T, HTMLButtonElement>();
  const group: SegmentGroup<T> = {
    el,
    value,
    set(v: T) {
      group.value = v;
      for (const [k, b] of buttons) {
        b.classList.toggle('is-checked', k === v);
        b.setAttribute('aria-checked', String(k === v));
      }
    },
  };
  for (const [key, label] of items) {
    const b = h('button.nd-segment', { type: 'button', role: 'radio' }, label);
    b.addEventListener('click', () => {
      if (group.value === key) return;
      group.set(key);
      onPick?.(key);
    });
    buttons.set(key, b);
    el.append(b);
  }
  group.set(value);
  return group;
}

/** ModeCard: a radio card with a title and a line of explanation. */
export function modeCard(title: string, desc: string, checked: boolean, onPick: () => void): HTMLButtonElement {
  const b = h(
    'button.nd-mode-card',
    { type: 'button', role: 'radio', 'aria-checked': String(checked) },
    h('span.nd-mode-body', null, h('span.nd-mode-title', null, title), desc ? h('span.nd-mode-desc', null, desc) : null),
  );
  b.classList.toggle('is-checked', checked);
  b.addEventListener('click', onPick);
  return b;
}

/** Marks one of a set of mode cards as chosen. */
export function checkModeCards(cards: readonly HTMLButtonElement[], chosen: HTMLButtonElement | null): void {
  for (const c of cards) {
    c.classList.toggle('is-checked', c === chosen);
    c.setAttribute('aria-checked', String(c === chosen));
  }
}

/** WinCombo. */
export function select(
  options: readonly (readonly [string, string])[],
  value: string,
  onChange?: (value: string) => void,
): HTMLSelectElement {
  const s = h('select.nd-select');
  fillSelect(s, options, value);
  if (onChange) s.addEventListener('change', () => onChange(s.value));
  return s;
}

export function fillSelect(s: HTMLSelectElement, options: readonly (readonly [string, string])[], value: string): void {
  s.replaceChildren(...options.map(([v, label]) => h('option', { value: v }, label)));
  if (options.some(([v]) => v === value)) s.value = value;
  else if (options.length) s.selectedIndex = 0;
}

/** CardPad: a settings card. */
export function card(...children: (Node | string | null | undefined | false)[]): HTMLDivElement {
  return h('div.nd-card.nd-set-card', null, ...children);
}

/** A DockPanel row: title and hint on the left, the control on the right. */
export function row(
  title: string,
  hint: string | Node | null,
  control: Node | null,
  opts: { strong?: boolean; small?: boolean } = {},
): HTMLDivElement {
  const titleEl = h(opts.small ? 'div.nd-set-label.is-small' : opts.strong ? 'div.nd-t13s' : 'div.nd-set-label', null, title);
  const text = h('div.nd-set-text', null, titleEl);
  if (hint) text.append(typeof hint === 'string' ? h(opts.small ? 'div.nd-dim11.nd-wrap' : 'div.nd-sub12.nd-wrap', null, hint) : hint);
  const r = h('div.nd-set-row', null, text);
  if (control) r.append(h('div.nd-set-control', null, control));
  return r;
}

/** The thin rule between rows of one card (Rule, margin 0,12). */
export function rule(): HTMLHRElement {
  return h('hr.nd-rule.nd-set-rule');
}

/** The "Experimental" tag (WarnBg). */
export function experimentalBadge(): HTMLSpanElement {
  return h('span.nd-set-badge', null, t('aid.experimental'));
}

export function titleWithBadge(title: string, badge: HTMLElement | null): HTMLDivElement {
  return h('div.nd-set-title-row', null, h('span.nd-t13s', null, title), badge);
}

export interface TitlebarOptions {
  icon: IconName;
  title: string;
  /** macOS traffic lights (Settings); the others only have the close button. */
  macLights?: boolean;
  onClose?: () => void;
}

export interface Titlebar {
  el: HTMLElement;
  titleText: HTMLSpanElement;
  closeButton: HTMLButtonElement;
}

/** The 40 px title bar of a secondary window: glyph + title, close on the right. */
export function titlebar(opts: TitlebarOptions): Titlebar {
  const close = opts.onClose ?? (() => void currentWindowAction('close'));
  const titleText = h('span.nd-win-title-text');
  titleText.textContent = opts.title;
  const glyph = svgEl(iconSvg(opts.icon, 14));
  const cluster = h('div.nd-win-title', { 'data-tauri-drag-region': '' }, glyph, titleText);
  const closeButton = h('button.nd-btn-title.is-close.nd-win-caption', { type: 'button', 'aria-label': 'Close' });
  closeButton.append(svgEl(iconSvg('close', 10)));
  closeButton.addEventListener('click', close);
  const header = h('header.nd-titlebar.nd-win-titlebar', { 'data-tauri-drag-region': '' });
  if (opts.macLights) {
    const dot = (cls: string, label: string, action: () => void) => {
      const b = h(`button.nd-mac-dot.${cls}`, { type: 'button', 'aria-label': label });
      b.addEventListener('click', action);
      return b;
    };
    header.append(
      h(
        'div.nd-mac-dots',
        null,
        dot('is-close', 'Close', close),
        dot('is-min', 'Minimize', () => void currentWindowAction('minimize')),
        dot('is-max', 'Zoom', () => void currentWindowAction('toggle_maximize')),
      ),
    );
    header.classList.add('has-mac-lights');
  }
  header.append(cluster, h('span.nd-spacer'), closeButton);
  if (!opts.macLights) closeButton.classList.remove('nd-win-caption');
  return { el: header, titleText, closeButton };
}

/** Dims and disables a block (IsEnabled=false, Opacity 0.5). */
export function setEnabled(el: HTMLElement, on: boolean, opacity = 0.5): void {
  el.classList.toggle('is-disabled', !on);
  el.style.opacity = on ? '' : String(opacity);
  el.inert = !on;
}

/** The message of a rejected invoke. */
export function errorText(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === 'string') return err;
  try {
    return JSON.stringify(err);
  } catch {
    return String(err);
  }
}

/** Escape closes the window (IsCancel), unless a menu is open. */
export function closeOnEscape(onClose: () => void): () => void {
  const onKey = (ev: KeyboardEvent) => {
    if (ev.key !== 'Escape' || ev.defaultPrevented) return;
    if (document.querySelector('.nd-context-menu, .nd-popup')) return;
    ev.preventDefault();
    onClose();
  };
  document.addEventListener('keydown', onKey);
  return () => document.removeEventListener('keydown', onKey);
}
