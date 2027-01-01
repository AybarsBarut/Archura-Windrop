// SPDX-License-Identifier: GPL-2.0-only
// Applies a resolved ThemePayloadDto to the document: `--nd-*` tokens on :root,
// data-* switches the stylesheets key on, theme art as CSS custom properties,
// and the sandboxed styles.css in <style id="nd-theme-sandbox">. The backend
// (windrop-desktop::theme) resolves every token; buildDefaultThemeCssVars only
// covers the first paint before app_ready answers.

import type { ThemeArtUrlsDto, ThemePayloadDto } from '../types/ipc';

const SANDBOX_ID = 'nd-theme-sandbox';

let current: ThemePayloadDto | null = null;
let appliedVarNames = new Set<string>();
const changeHandlers = new Set<(theme: ThemePayloadDto) => void>();

export function currentTheme(): ThemePayloadDto | null {
  return current;
}

/** Runs `handler` after every theme change; returns an unsubscribe function. */
export function onThemeChange(handler: (theme: ThemePayloadDto) => void): () => void {
  changeHandlers.add(handler);
  return () => changeHandlers.delete(handler);
}

export function applyTheme(theme: ThemePayloadDto): void {
  const root = document.documentElement;
  const style = root.style;

  // 1. Tokens. Drop the ones the previous theme set and this one does not.
  const next = new Set<string>();
  for (const [rawName, value] of Object.entries({ ...buildDefaultThemeCssVars(theme.dark), ...theme.cssVars })) {
    const name = normalizeVarName(rawName);
    if (!name || typeof value !== 'string') continue;
    style.setProperty(name, value);
    next.add(name);
  }
  if (Number.isFinite(theme.shadowScale)) {
    style.setProperty('--nd-shadow-scale', String(theme.shadowScale));
    next.add('--nd-shadow-scale');
  }
  if (theme.uiFontFamily?.trim()) {
    style.setProperty('--nd-ui-font', theme.uiFontFamily);
    next.add('--nd-ui-font');
  }
  for (const name of applyArt(theme.artUrls ?? {})) next.add(name);
  for (const name of appliedVarNames) if (!next.has(name)) style.removeProperty(name);
  appliedVarNames = next;

  // 2. Switches.
  const framed = theme.baseSkin === 'framed';
  const ds = root.dataset;
  ds.themeId = theme.themeId || 'system';
  ds.themeBase = framed ? 'framed' : 'fluent';
  ds.themeMode = theme.dark ? 'dark' : 'light';
  ds.titlebar = theme.titleBarStyle === 'macos' ? 'macos' : 'windows';
  ds.backdrop = theme.backdropMode || (framed ? 'solid' : 'mica');
  ds.corners = theme.corners || 'round';
  ds.skinStep = String(!!theme.skinStep);
  ds.framedCards = String(!!theme.framedCards);
  ds.dialogAccentBar = String(!!theme.dialogAccentBar);
  ds.brand = (theme.useCatMark ?? theme.brandMark === 'cat') ? 'cat' : 'airdrop';
  style.colorScheme = theme.dark ? 'dark' : 'light';

  // 3. Sandboxed stylesheet (already sanitized by the backend).
  const sandbox = ensureSandbox();
  const css = theme.sanitizedCss ?? '';
  if (sandbox.textContent !== css) sandbox.textContent = css;

  current = theme;
  for (const h of [...changeHandlers]) h(theme);
}

/** Paints the built-in Fluent defaults so the first frame is never unstyled. */
export function applyDefaultTheme(dark = prefersDark()): void {
  const root = document.documentElement;
  const vars = buildDefaultThemeCssVars(dark);
  for (const [k, v] of Object.entries(vars)) root.style.setProperty(k, v);
  appliedVarNames = new Set(Object.keys(vars));
  const ds = root.dataset;
  ds.themeId = 'system';
  ds.themeBase = 'fluent';
  ds.themeMode = dark ? 'dark' : 'light';
  ds.titlebar = 'windows';
  ds.backdrop = 'mica';
  ds.corners = 'round';
  ds.skinStep = 'false';
  ds.framedCards = 'false';
  ds.dialogAccentBar = 'true';
  ds.brand = 'airdrop';
  root.style.colorScheme = dark ? 'dark' : 'light';
}

export function prefersDark(): boolean {
  return typeof matchMedia === 'function' && matchMedia('(prefers-color-scheme: dark)').matches;
}

// ------------------------------------------------------------------ defaults

type Rgb = readonly [number, number, number];

const hex = ([r, g, b]: Rgb): string =>
  '#' + [r, g, b].map((c) => c.toString(16).padStart(2, '0')).join('').toUpperCase();
/** Theme.cs A(): alpha is stored as a byte, so round-trip through 0..255. */
const rgba = ([r, g, b]: Rgb, alpha: number): string => {
  const a = Math.round(Math.min(255, Math.max(0, Math.trunc(alpha * 255))) / 255 * 1000) / 1000;
  return `rgba(${r}, ${g}, ${b}, ${a})`;
};
const lighten = (c: Rgb, t: number): Rgb => c.map((v) => Math.trunc(v + (255 - v) * t)) as unknown as Rgb;
const darken = (c: Rgb, t: number): Rgb => c.map((v) => Math.trunc(v * (1 - t))) as unknown as Rgb;

const WHITE: Rgb = [255, 255, 255];
const BLACK: Rgb = [0, 0, 0];
/** Windows' default accent, used until the backend reports the real one. */
const SYSTEM_ACCENT: Rgb = [0x00, 0x67, 0xc0];

/**
 * The built-in "system" Fluent theme (Theme.Build with no overrides, not
 * colourful) as `--nd-*` custom properties.
 */
export function buildDefaultThemeCssVars(dark: boolean): Record<string, string> {
  const accent = dark ? lighten(SYSTEM_ACCENT, 0.45) : SYSTEM_ACCENT;
  const onAccent = dark ? darken(accent, 0.75) : WHITE;

  const text = dark ? '#FFFFFF' : '#1A1A1A';
  const text2 = dark ? '#C8C8C8' : '#595959';
  const text3 = dark ? '#9E9E9E' : '#6E6E6E';
  const border = dark ? rgba(WHITE, 0.09) : rgba(BLACK, 0.08);
  const borderStrong = dark ? rgba(WHITE, 0.18) : rgba(BLACK, 0.16);
  const card = dark ? rgba(WHITE, 0.065) : rgba(WHITE, 0.8);
  const cardHover = dark ? rgba(WHITE, 0.11) : rgba(WHITE, 0.96);
  const dialogSurface = dark ? '#2B2D31' : '#FFFFFF';
  const windowBg = dark ? '#202226' : '#F3F5F9';
  const success = dark ? '#6CCB5F' : '#0F7B0F';
  const successRgb: Rgb = dark ? [0x6c, 0xcb, 0x5f] : [0x0f, 0x7b, 0x0f];
  const error = dark ? '#FF99A4' : '#C42B1C';
  const errorRgb: Rgb = dark ? [0xff, 0x99, 0xa4] : [0xc4, 0x2b, 0x1c];
  const accentHex = hex(accent);
  const accentSubtle = rgba(accent, dark ? 0.16 : 0.11);

  return {
    // Surfaces
    '--nd-window': windowBg,
    '--nd-window-overlay': 'transparent',
    '--nd-mica': dark ? 'rgba(32, 34, 38, 0.941)' : 'rgba(243, 245, 249, 0.941)',
    '--nd-mica-solid': windowBg,
    '--nd-mica-alt': dark ? 'rgba(40, 42, 48, 0.969)' : 'rgba(248, 249, 252, 0.969)',
    '--nd-card': card,
    '--nd-card-hover': cardHover,
    '--nd-dialog-surface': dialogSurface,
    '--nd-radar-bg': dark ? rgba(WHITE, 0.032) : rgba(WHITE, 0.5),
    '--nd-drop-well': card,
    '--nd-tray-open-bg': card,
    '--nd-float-pill-bg': dialogSurface,
    '--nd-float-card-bg': windowBg,
    // Text & borders
    '--nd-text': text,
    '--nd-text-2': text2,
    '--nd-text-3': text3,
    '--nd-text-secondary': text2,
    '--nd-border': border,
    '--nd-border-strong': borderStrong,
    '--nd-card-stroke': border,
    '--nd-divider': border,
    '--nd-frame': border,
    '--nd-bubble-frame': accentHex,
    '--nd-glass-highlight': 'transparent',
    '--nd-halftone': 'none',
    // States & relay
    '--nd-accent': accentHex,
    '--nd-accent-subtle': accentSubtle,
    '--nd-on-accent': hex(onAccent),
    '--nd-accent-text': accentHex,
    '--nd-success': success,
    '--nd-success-bg': dark ? rgba(successRgb, 0.15) : '#DFF6DD',
    '--nd-warn': text2,
    '--nd-warn-bg': card,
    '--nd-caution': text2,
    '--nd-error': error,
    '--nd-error-bg': dark ? rgba(errorRgb, 0.16) : '#FDE7E9',
    '--nd-critical': error,
    '--nd-declined': text3,
    '--nd-failed': text3,
    '--nd-failed-text': text2,
    '--nd-sending': accentHex,
    '--nd-send-disc': cardHover,
    '--nd-asking': accentHex,
    '--nd-asking-bg': accentSubtle,
    '--nd-ask-disc': cardHover,
    '--nd-warn-pill-bg': '#FFF4CE',
    '--nd-warn-pill-fg': '#8A5200',
    '--nd-warn-icon-bg': '#FFF4CE',
    '--nd-warn-glyph-fill': '#FBE7A8',
    '--nd-warn-glyph-stroke': '#9D5D00',
    '--nd-warn-badge-fill': '#9D5D00',
    '--nd-warn-badge-glyph': '#FFF4CE',
    '--nd-confirm-pill-bg': accentSubtle,
    '--nd-confirm-pill-fg': accentHex,
    '--nd-confirm-triangle-fill': '#F5C242',
    '--nd-confirm-triangle-stroke': '#A56A00',
    '--nd-confirm-triangle-glyph': '#1A1A1A',
    '--nd-relay-1': accentHex,
    '--nd-relay-2': '#2E9E5B',
    '--nd-relay-3': '#D08010',
    '--nd-relay-4': '#8E5BD6',
    // Geometry & metrics
    '--nd-card-radius': '8px',
    '--nd-dialog-radius': '13px',
    '--nd-popup-radius': '10px',
    '--nd-button-radius': '6px',
    '--nd-input-radius': '6px',
    '--nd-segment-radius': '6px',
    '--nd-menu-item-radius': '5px',
    '--nd-list-row-radius': '7px',
    '--nd-button-border-width': '1px',
    '--nd-button-padding': '6px 10px',
    '--nd-card-padding': '14px',
    '--nd-skin-line': '1px',
    '--nd-skin-card-border': '1px',
    '--nd-skin-stroke': '1px',
    '--nd-skin-outline': '0px',
    '--nd-shadow-scale': '1',
    '--nd-ui-font': defaultUiFont(),
  };
}

/** Theme.UiFont fallback chain, CJK face chosen by the active UI language. */
export function defaultUiFont(langCode = typeof document !== 'undefined' ? document.documentElement.lang : ''): string {
  const cjk =
    langCode === 'zh-Hant'
      ? '"Microsoft JhengHei UI"'
      : langCode === 'ja'
        ? '"Yu Gothic UI", "Meiryo UI"'
        : langCode === 'ko'
          ? '"Malgun Gothic"'
          : '"Microsoft YaHei UI"';
  return `"Segoe UI Variable Text", "Segoe UI", ${cjk}, system-ui, sans-serif`;
}

// ------------------------------------------------------------------ art

const ART_VARS = [
  '--nd-art-brand-mark',
  '--nd-art-hub-icon',
  '--nd-art-window-bg',
  '--nd-art-window-bg-size',
  '--nd-art-window-bg-repeat',
  '--nd-art-window-bg-opacity',
  '--nd-art-radar-overlay',
  '--nd-art-radar-overlay-size',
  '--nd-art-radar-overlay-repeat',
  '--nd-art-radar-overlay-opacity',
] as const;

/** Sets the art custom properties and data-art-* flags; returns the var names it set. */
function applyArt(art: ThemeArtUrlsDto): string[] {
  const root = document.documentElement;
  const style = root.style;
  const set: string[] = [];
  const put = (name: (typeof ART_VARS)[number], value: string) => {
    style.setProperty(name, value);
    set.push(name);
  };

  const brand = cssUrl(art.brandMark);
  if (brand) put('--nd-art-brand-mark', brand);
  const hub = cssUrl(art.hubIcon);
  if (hub) put('--nd-art-hub-icon', hub);

  const bg = cssUrl(art.windowBackground);
  if (bg) {
    put('--nd-art-window-bg', bg);
    put('--nd-art-window-bg-size', art.windowBackgroundTile ? 'auto' : stretchToSize(art.windowBackgroundStretch));
    put('--nd-art-window-bg-repeat', art.windowBackgroundTile ? 'repeat' : 'no-repeat');
    put('--nd-art-window-bg-opacity', String(clamp01(art.windowBackgroundOpacity ?? 1)));
  }
  const overlay = cssUrl(art.radarOverlay);
  if (overlay) {
    put('--nd-art-radar-overlay', overlay);
    put('--nd-art-radar-overlay-size', art.radarOverlayTile ? 'auto' : stretchToSize(art.radarOverlayStretch));
    put('--nd-art-radar-overlay-repeat', art.radarOverlayTile ? 'repeat' : 'no-repeat');
    put('--nd-art-radar-overlay-opacity', String(clamp01(art.radarOverlayOpacity ?? 1)));
  }

  const ds = root.dataset;
  ds.artBrandMark = String(!!brand);
  ds.artHubIcon = String(!!hub);
  ds.artWindowBg = String(!!bg);
  ds.artRadarOverlay = String(!!overlay);
  return set;
}

/** Theme device icon URL for a DeviceKind, or null. */
export function deviceIconUrl(kind: string): string | null {
  const url = current?.artUrls?.deviceIcons?.[kind];
  return url && isAllowedArtUrl(url) ? url : null;
}

function stretchToSize(stretch: string | null | undefined): string {
  switch (stretch) {
    case 'none':
      return 'auto';
    case 'fill':
      return '100% 100%';
    case 'uniform':
      return 'contain';
    default:
      return 'cover';
  }
}

const clamp01 = (n: number) => (Number.isFinite(n) ? Math.min(1, Math.max(0, n)) : 1);

/**
 * Theme art may only point at the theme's own assets (nd-theme://, which
 * WebView2 exposes as http(s)://nd-theme.localhost/) or an inline raster image.
 */
export function isAllowedArtUrl(url: string): boolean {
  return (
    /^nd-theme:\/\//i.test(url) ||
    /^https?:\/\/nd-theme\.localhost\//i.test(url) ||
    /^data:image\/(png|jpe?g|webp|gif|bmp|x-icon|vnd\.microsoft\.icon);base64,[a-z0-9+/=\s]+$/i.test(url)
  );
}

function cssUrl(url: string | null | undefined): string | null {
  if (!url || !isAllowedArtUrl(url)) return null;
  return `url("${url.replace(/["\\\n\r]/g, (c) => `\\${c.charCodeAt(0).toString(16)} `)}")`;
}

// ------------------------------------------------------------------ helpers

function normalizeVarName(name: string): string | null {
  const n = name.startsWith('--') ? name : `--${name}`;
  return /^--nd-[a-z0-9-]+$/i.test(n) ? n : null;
}

function ensureSandbox(): HTMLStyleElement {
  let el = document.getElementById(SANDBOX_ID) as HTMLStyleElement | null;
  if (!el) {
    el = document.createElement('style');
    el.id = SANDBOX_ID;
    document.head.appendChild(el);
  }
  return el;
}
