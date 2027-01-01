// SPDX-License-Identifier: GPL-2.0-only
// Inline SVG icons and marks. No icon font is needed, so every glyph renders
// the same on any Windows build and in the headless --snapshot harness. All
// icons draw in currentColor on a 16 x 16 grid; the marks keep the exact
// geometry of Radar.cs (AirDropMark, ProgressRing), CatMark and the dialogs.

export type IconName =
  | 'wifi'
  | 'wifi3'
  | 'wifi2'
  | 'wifi1'
  | 'settings'
  | 'close'
  | 'dismiss'
  | 'chevron-down'
  | 'check'
  | 'star'
  | 'star-outline'
  | 'warning'
  | 'error'
  | 'camera'
  | 'phone'
  | 'tablet'
  | 'laptop'
  | 'desktop'
  | 'received'
  | 'sent'
  | 'file'
  | 'folder'
  | 'copy'
  | 'history'
  | 'account'
  | 'lock'
  | 'refresh'
  | 'power'
  | 'radar'
  | 'list'
  | 'grid'
  | 'delete'
  | 'link'
  | 'add'
  | 'paste';

const S = 'fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"';
const F = 'fill="currentColor"';

/** Inner markup of each icon on the 16 x 16 grid. */
const ICONS: Record<IconName, string> = {
  wifi: `<g ${S}><path d="M1.6 6.1a9.2 9.2 0 0 1 12.8 0"/><path d="M3.8 8.4a6 6 0 0 1 8.4 0"/><path d="M6 10.7a2.9 2.9 0 0 1 4 0"/></g><circle cx="8" cy="12.9" r="1.05" ${F}/>`,
  wifi3: `<g ${S}><path d="M1.6 6.1a9.2 9.2 0 0 1 12.8 0"/><path d="M3.8 8.4a6 6 0 0 1 8.4 0"/><path d="M6 10.7a2.9 2.9 0 0 1 4 0"/></g><circle cx="8" cy="12.9" r="1.05" ${F}/>`,
  wifi2: `<g ${S}><path d="M1.6 6.1a9.2 9.2 0 0 1 12.8 0" opacity=".3"/><path d="M3.8 8.4a6 6 0 0 1 8.4 0"/><path d="M6 10.7a2.9 2.9 0 0 1 4 0"/></g><circle cx="8" cy="12.9" r="1.05" ${F}/>`,
  wifi1: `<g ${S}><path d="M1.6 6.1a9.2 9.2 0 0 1 12.8 0" opacity=".3"/><path d="M3.8 8.4a6 6 0 0 1 8.4 0" opacity=".3"/><path d="M6 10.7a2.9 2.9 0 0 1 4 0"/></g><circle cx="8" cy="12.9" r="1.05" ${F}/>`,
  settings: `<g ${S}><path d="M6.9 1.6h2.2l.4 1.8 1.2.7 1.8-.6 1.1 1.9-1.4 1.3v1.4l1.4 1.3-1.1 1.9-1.8-.6-1.2.7-.4 1.8H6.9l-.4-1.8-1.2-.7-1.8.6-1.1-1.9 1.4-1.3V7.3L1.4 6l1.1-1.9 1.8.6 1.2-.7z"/><circle cx="8" cy="8" r="2"/></g>`,
  close: `<g ${S}><path d="M3.5 3.5l9 9M12.5 3.5l-9 9"/></g>`,
  dismiss: `<g ${S}><path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/></g>`,
  'chevron-down': `<path d="M4 6l4 4 4-4" ${S}/>`,
  check: `<path d="M3 8.4l3.2 3.2L13 4.8" ${S} stroke-width="1.6"/>`,
  star: `<path d="M8 1.6l1.9 4 4.4.5-3.3 3 .9 4.3L8 11.2l-3.9 2.2.9-4.3-3.3-3 4.4-.5z" ${F}/>`,
  'star-outline': `<path d="M8 1.6l1.9 4 4.4.5-3.3 3 .9 4.3L8 11.2l-3.9 2.2.9-4.3-3.3-3 4.4-.5z" ${S}/>`,
  warning: `<g ${S}><path d="M8 1.9l6.4 11.4H1.6z"/><path d="M8 6.3v3.3"/></g><circle cx="8" cy="11.5" r=".85" ${F}/>`,
  error: `<g ${S}><circle cx="8" cy="8" r="6.4"/><path d="M8 4.6v4.2"/></g><circle cx="8" cy="11" r=".85" ${F}/>`,
  camera: `<g ${S}><path d="M2.6 4.7h2l1.2-2h4.4l1.2 2h2a1.4 1.4 0 0 1 1.4 1.4v6a1.4 1.4 0 0 1-1.4 1.4H2.6a1.4 1.4 0 0 1-1.4-1.4v-6a1.4 1.4 0 0 1 1.4-1.4Z"/><circle cx="8" cy="8.8" r="2.7"/></g>`,
  phone: `<g ${S}><rect x="4.3" y="1.4" width="7.4" height="13.2" rx="1.6"/><path d="M7 12.4h2"/></g>`,
  tablet: `<g ${S}><rect x="2.6" y="1.6" width="10.8" height="12.8" rx="1.6"/><path d="M7 12.3h2"/></g>`,
  laptop: `<g ${S}><rect x="3" y="3" width="10" height="7.4" rx="1"/><path d="M1.3 12.8h13.4"/></g>`,
  desktop: `<g ${S}><rect x="1.6" y="2.2" width="12.8" height="8.8" rx="1.1"/><path d="M8 11v2.6M5.2 13.8h5.6"/></g>`,
  received: `<path d="M8 1.5v10m-4-4 4 4 4-4M3 14h10" ${S}/>`,
  sent: `<path d="M8 12V2m-4 4 4-4 4 4M3 14h10" ${S}/>`,
  file: `<g ${S}><path d="M4 1.6h5l3 3v9.8H4z"/><path d="M9 1.6v3h3"/></g>`,
  folder: `<g ${S}><path d="M1.8 4.2c0-.7.5-1.2 1.2-1.2h3l1.4 1.6H13c.7 0 1.2.5 1.2 1.2v6.6c0 .7-.5 1.2-1.2 1.2H3c-.7 0-1.2-.5-1.2-1.2z"/></g>`,
  copy: `<g ${S}><rect x="5.2" y="5.2" width="8.6" height="8.6" rx="1.4"/><path d="M10.8 5.2V3.6c0-.8-.6-1.4-1.4-1.4H3.6c-.8 0-1.4.6-1.4 1.4v5.8c0 .8.6 1.4 1.4 1.4h1.6"/></g>`,
  history: `<g ${S}><path d="M2.4 8a5.6 5.6 0 1 0 1.6-3.9"/><path d="M2.2 2.4v2.4h2.4"/><path d="M8 5v3.2l2.2 1.4"/></g>`,
  account: `<g ${S}><circle cx="8" cy="5.4" r="2.8"/><path d="M2.6 14c.6-2.6 2.8-4.2 5.4-4.2s4.8 1.6 5.4 4.2"/></g>`,
  lock: `<g ${S}><rect x="3" y="7" width="10" height="7.4" rx="1.4"/><path d="M5.2 7V5a2.8 2.8 0 0 1 5.6 0v2"/></g>`,
  refresh: `<g ${S}><path d="M13.4 8A5.4 5.4 0 1 1 11.8 4.2"/><path d="M12.2 1.8v2.8H9.4"/></g>`,
  power: `<g ${S}><path d="M8 1.6v6"/><path d="M4.6 3.6a5.6 5.6 0 1 0 6.8 0"/></g>`,
  radar: `<g ${S}><circle cx="8" cy="8" r="6.2"/><circle cx="8" cy="8" r="3.4"/></g><circle cx="8" cy="8" r="1.1" ${F}/>`,
  list: `<g ${S}><path d="M5.4 4h8.2M5.4 8h8.2M5.4 12h8.2"/></g><g ${F}><circle cx="2.6" cy="4" r=".9"/><circle cx="2.6" cy="8" r=".9"/><circle cx="2.6" cy="12" r=".9"/></g>`,
  grid: `<g ${S}><rect x="2" y="2" width="5" height="5" rx="1"/><rect x="9" y="2" width="5" height="5" rx="1"/><rect x="2" y="9" width="5" height="5" rx="1"/><rect x="9" y="9" width="5" height="5" rx="1"/></g>`,
  delete: `<g ${S}><path d="M2.6 4h10.8M6.2 4V2.4h3.6V4M4 4l.7 9.6c0 .5.5.9 1 .9h4.6c.5 0 1-.4 1-.9L12 4M6.6 6.6v5M9.4 6.6v5"/></g>`,
  link: `<g ${S}><path d="M6.8 9.2a2.6 2.6 0 0 0 3.7 0l2.2-2.2a2.6 2.6 0 0 0-3.7-3.7l-.9.9"/><path d="M9.2 6.8a2.6 2.6 0 0 0-3.7 0L3.3 9a2.6 2.6 0 0 0 3.7 3.7l.9-.9"/></g>`,
  add: `<g ${S}><path d="M8 2.6v10.8M2.6 8h10.8"/></g>`,
  paste: `<g ${S}><rect x="3" y="2.6" width="10" height="11.8" rx="1.4"/><path d="M6 2.6V1.8h4v.8M6 2.6h4v1.4H6z"/></g>`,
};

function wrap(inner: string, size: number, viewBox = '0 0 16 16', extraClass = ''): string {
  const cls = extraClass ? `nd-svg ${extraClass}` : 'nd-svg';
  return `<svg class="${cls}" xmlns="http://www.w3.org/2000/svg" viewBox="${viewBox}" width="${size}" height="${size}" aria-hidden="true" focusable="false">${inner}</svg>`;
}

/** An icon as SVG markup, `size` CSS pixels square (default 16). */
export function iconSvg(name: IconName | string, size = 16): string {
  const inner = ICONS[name as IconName] ?? ICONS.file;
  return wrap(inner, size);
}

/** The glyph for a DeviceKind ("camera" | "desktop" | "laptop" | "tablet" | "phone"). */
export function deviceKindIcon(kind: string, size = 16): string {
  switch (kind) {
    case 'camera':
      return iconSvg('camera', size);
    case 'desktop':
      return iconSvg('desktop', size);
    case 'laptop':
      return iconSvg('laptop', size);
    case 'tablet':
      return iconSvg('tablet', size);
    default:
      return iconSvg('phone', size);
  }
}

const r4 = (n: number) => Math.round(n * 10000) / 10000;

/**
 * The AirDrop mark (Radar.cs AirDropMark): on a 20 x 20 grid, two arcs of
 * radius 8.2 and 5.4 from 120 degrees round the top to 60 degrees (a 60 degree
 * gap at the bottom), stroke 1.6 with round caps, and a dot of radius 2.4.
 */
export function airDropMarkSvg(colorCss = 'currentColor', size = 20): string {
  const c = 10;
  const arcs = [8.2, 5.4]
    .map((r) => {
      const fx = r4(c + r * Math.cos((Math.PI * 2) / 3));
      const fy = r4(c + r * Math.sin((Math.PI * 2) / 3));
      const tx = r4(c + r * Math.cos(Math.PI / 3));
      const ty = r4(c + r * Math.sin(Math.PI / 3));
      // Large arc, clockwise on a y-down canvas: round the top.
      return `<path d="M${fx} ${fy}A${r} ${r} 0 1 1 ${tx} ${ty}"/>`;
    })
    .join('');
  const inner =
    `<g fill="none" stroke="${colorCss}" stroke-width="1.6" stroke-linecap="round">${arcs}</g>` +
    `<circle cx="10" cy="10" r="2.4" fill="${colorCss}"/>`;
  return wrap(inner, size, '0 0 20 20', 'nd-airdrop-mark');
}

/** The black cat (app/assets/cat-mark.svg) on its 32 x 32 grid. */
export function catMarkSvg(size = 32): string {
  const inner =
    '<path fill="#111111" d="M 16.0,6.32 C 17.97,6.32 19.35,6.75 20.5,7.12 L 26.3,2.46 C 26.96,1.92 28.0,2.03 28.1,3.23 L 28.87,12.6 C 29.81,13.78 30.5,16.1 30.5,19.0 C 30.5,26.29 23.59,29.89 16.0,29.89 C 8.41,29.89 1.5,26.29 1.5,19.0 C 1.5,16.1 2.19,13.78 3.13,12.6 L 3.9,3.23 C 4.0,2.03 5.04,1.92 5.7,2.46 L 11.5,7.12 C 12.65,6.75 14.03,6.32 16.0,6.32 Z"/>' +
    '<circle cx="10.82" cy="18.56" r="1.75" fill="#FFFFFF"/>' +
    '<circle cx="21.18" cy="18.56" r="1.75" fill="#FFFFFF"/>';
  return wrap(inner, size, '0 0 32 32', 'nd-cat-mark');
}

/** The arc path of a ProgressRing share (0..1) from 12 o'clock clockwise. */
export function progressArcPath(share: number, size: number, strokeWidth: number): string {
  const r = (size - strokeWidth) / 2;
  const c = size / 2;
  const s = Math.min(0.9989, Math.max(0.001, share));
  const end = -Math.PI / 2 + 2 * Math.PI * s;
  const x = r4(c + r * Math.cos(end));
  const y = r4(c + r * Math.sin(end));
  return `M${r4(c)} ${r4(c - r)}A${r4(r)} ${r4(r)} 0 ${s > 0.5 ? 1 : 0} 1 ${x} ${y}`;
}

/**
 * Radar.cs ProgressRing: a track circle and the share sent as an arc from the
 * top, clockwise. While nothing is sent yet (progress <= 0) a 22 % arc is drawn
 * and the svg carries `.nd-spin-ring`; the caller turns it (anim.ts) so the
 * spin stays seekable in snapshots.
 */
export function progressRingSvg(
  progress: number,
  strokeVar: string,
  trackVar: string,
  size = 50,
  strokeWidth = 3,
): string {
  const r = r4((size - strokeWidth) / 2);
  const c = r4(size / 2);
  const waiting = !(progress > 0);
  const stroke = cssColor(strokeVar);
  const track = trackVar ? cssColor(trackVar) : '';
  const trackEl = track
    ? `<circle class="nd-ring-track" cx="${c}" cy="${c}" r="${r}" fill="none" stroke="${track}" stroke-width="${strokeWidth}"/>`
    : '';
  const share = waiting ? 0.22 : Math.min(1, progress);
  const arc =
    share >= 0.999
      ? `<circle class="nd-ring-arc" cx="${c}" cy="${c}" r="${r}" fill="none" stroke="${stroke}" stroke-width="${strokeWidth}"/>`
      : `<path class="nd-ring-arc" d="${progressArcPath(share, size, strokeWidth)}" fill="none" stroke="${stroke}" stroke-width="${strokeWidth}" stroke-linecap="round"/>`;
  const cls = waiting ? 'nd-progress-ring-svg nd-spin-ring' : 'nd-progress-ring-svg';
  return `<svg class="${cls}" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${size} ${size}" width="${size}" height="${size}" aria-hidden="true" focusable="false" style="transform-origin:50% 50%">${trackEl}${arc}</svg>`;
}

/** "--nd-sending" → "var(--nd-sending)"; any other CSS colour passes through. */
function cssColor(v: string): string {
  return v.startsWith('--') ? `var(${v})` : v;
}

/** ConfirmWindow.xaml: a warning triangle with an exclamation mark (38 x 36). */
export function confirmTriangleSvg(size = 38): string {
  const inner =
    '<path d="M 19,3 L 36,33 L 2,33 Z" fill="var(--nd-confirm-triangle-fill, #F5C242)" stroke="var(--nd-confirm-triangle-stroke, #A56A00)" stroke-width="2.6" stroke-linejoin="round"/>' +
    '<rect x="16.8" y="12.5" width="4.4" height="12.8" rx="2.2" ry="2.2" fill="var(--nd-confirm-triangle-glyph, #1A1A1A)"/>' +
    '<ellipse cx="19" cy="29.1" rx="1.9" ry="1.9" fill="var(--nd-confirm-triangle-glyph, #1A1A1A)"/>';
  return `<svg class="nd-svg nd-confirm-triangle" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 38 36" width="${size}" height="${r4((size * 36) / 38)}" aria-hidden="true" focusable="false">${inner}</svg>`;
}

/** WarningWindow.xaml: a folder with a "!" badge in a 38 px rounded box. */
export function warningFolderSvg(size = 38): string {
  const glyph = r4((size * 24) / 38);
  const inner =
    '<path d="M 4.8,7.2 L 9.0,7.2 L 10.7,9.2 L 20.8,9.2 L 20.8,18.4 C 20.8,19.3 20.1,20 19.2,20 L 4.8,20 C 3.9,20 3.2,19.3 3.2,18.4 L 3.2,8.8 C 3.2,7.9 3.9,7.2 4.8,7.2 Z" fill="var(--nd-warn-glyph-fill, #FBE7A8)" stroke="var(--nd-warn-glyph-stroke, #9D5D00)" stroke-width="1.55" stroke-linejoin="round"/>' +
    '<line x1="3.2" y1="10.1" x2="20.8" y2="10.1" stroke="var(--nd-warn-glyph-stroke, #9D5D00)" stroke-width="1.2" opacity="0.35"/>' +
    '<circle cx="17.1" cy="15.5" r="4.15" fill="var(--nd-warn-badge-fill, #9D5D00)"/>' +
    '<line x1="17.1" y1="13.25" x2="17.1" y2="16.3" stroke="var(--nd-warn-badge-glyph, #FFF4CE)" stroke-width="1.55"/>' +
    '<circle cx="17.1" cy="18.15" r="0.72" fill="var(--nd-warn-badge-glyph, #FFF4CE)"/>';
  return (
    `<span class="nd-warn-folder" style="display:flex;align-items:center;justify-content:center;width:${size}px;height:${size}px;flex:none;border-radius:8px;background:var(--nd-warn-icon-bg, #FFF4CE);border:var(--nd-skin-outline, 0px) solid var(--nd-frame)">` +
    `<svg class="nd-svg" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="${glyph}" height="${glyph}" aria-hidden="true" focusable="false">${inner}</svg></span>`
  );
}
