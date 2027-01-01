// SPDX-License-Identifier: GPL-2.0-only
// A few DOM helpers the views share: element creation without a framework,
// inline SVG markup into nodes, and the current window's label for IPC.

import { isTauri, windowAction } from './tauri';
import type { WindowAction } from '../types/ipc';

type Child = Node | string | null | undefined | false;
type Attrs = Record<string, string | number | boolean | null | undefined>;

/** "button.nd-btn.is-small" → "button". */
type TagOf<S extends string> = S extends `${infer T}.${string}` ? T : S;
type ElementOf<S extends string> =
  TagOf<S> extends keyof HTMLElementTagNameMap ? HTMLElementTagNameMap[TagOf<S>] : HTMLElement;

/** `h('div.nd-row.nd-gap-8', { title: 'x' }, child, …)`: tag with dotted classes. */
export function h<S extends string>(spec: S, attrs?: Attrs | null, ...children: Child[]): ElementOf<S> {
  const [tag, ...classes] = spec.split('.');
  const el = document.createElement(tag || 'div') as unknown as ElementOf<S> & HTMLElement;
  if (classes.length) el.className = classes.join(' ');
  if (attrs) setAttrs(el, attrs);
  append(el, children);
  return el;
}

export function setAttrs(el: Element, attrs: Attrs): void {
  for (const [k, v] of Object.entries(attrs)) {
    if (v === null || v === undefined || v === false) el.removeAttribute(k);
    // Apply view declarations via CSSOM under Tauri's nonce CSP.
    else if (k === 'style' && el instanceof HTMLElement) el.style.cssText = String(v);
    else el.setAttribute(k, v === true ? '' : String(v));
  }
}

export function append(el: Element, children: Child[]): void {
  for (const c of children) {
    if (c === null || c === undefined || c === false) continue;
    el.append(typeof c === 'string' ? document.createTextNode(c) : c);
  }
}

/** Parses trusted SVG markup (built by icons.ts) into an element. */
export function svgEl(markup: string): SVGSVGElement {
  const tpl = document.createElement('template');
  tpl.innerHTML = markup.trim();
  return tpl.content.firstElementChild as SVGSVGElement;
}

/** Sets text only when it changed (keeps selection and avoids layout churn). */
export function setText(el: Element, text: string): void {
  if (el.textContent !== text) el.textContent = text;
}

export function show(el: HTMLElement | SVGElement, on: boolean): void {
  if (on) el.removeAttribute('hidden');
  else el.setAttribute('hidden', '');
}

export function isSnapshot(): boolean {
  return document.documentElement.dataset.snapshot === 'true';
}

export function reducedMotion(): boolean {
  if (isSnapshot()) return false; // Motion.ForceOn: the pictures show the motion
  return typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/** Runs a window action on the window this page lives in (no-op outside Tauri). */
export async function currentWindowAction(action: WindowAction): Promise<void> {
  if (!isTauri()) return;
  const { getCurrentWindow } = await import('@tauri-apps/api/window');
  await windowAction(getCurrentWindow().label, action);
}
