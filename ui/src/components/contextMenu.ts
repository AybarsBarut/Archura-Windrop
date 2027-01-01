// SPDX-License-Identifier: GPL-2.0-only
// The `.nd-context-menu` popup (WinContextMenu / WinMenuItem): placed under an
// element or at the pointer, kept inside the viewport, closed by Escape, a
// click outside, a click on an item, or the window losing focus.

import { h, svgEl } from '../lib/dom';
import { t } from '../lib/i18n';
import { pluginUiAction, toggleDefaultDevice } from '../lib/tauri';
import type { DeviceDto, PluginMenuItemDto } from '../types/ipc';
import { iconSvg } from './icons';

export type MenuEntry =
  | 'separator'
  | {
      label: string;
      /** Inline SVG markup for the leading icon. */
      icon?: string;
      /** Shows the check column; `checked` ticks it. */
      checkable?: boolean;
      checked?: boolean;
      enabled?: boolean;
      danger?: boolean;
      onClick: () => void;
    };

export type MenuAnchor = Element | { x: number; y: number };

export interface MenuOptions {
  /** Under the anchor element (default) or above it. */
  placement?: 'bottom' | 'top';
  /** Aligns the menu's left edge to the anchor's (default) or centres it. */
  align?: 'start' | 'center';
  className?: string;
}

let openMenu: { close: () => void } | null = null;

/** Closes whichever menu is open. */
export function closeContextMenu(): void {
  openMenu?.close();
}

export function showContextMenu(entries: MenuEntry[], anchor: MenuAnchor, opts: MenuOptions = {}): () => void {
  closeContextMenu();
  const menu = h('div.nd-context-menu', { role: 'menu', tabindex: '-1' });
  if (opts.className) menu.classList.add(...opts.className.split(' '));
  const hasChecks = entries.some((e) => e !== 'separator' && e.checkable);
  const hasIcons = entries.some((e) => e !== 'separator' && e.icon);

  for (const e of entries) {
    if (e === 'separator') {
      menu.append(h('div.nd-menu-sep', { role: 'separator' }));
      continue;
    }
    const item = h('button.nd-menu-item', {
      type: 'button',
      role: e.checkable ? 'menuitemcheckbox' : 'menuitem',
      'aria-checked': e.checkable ? String(!!e.checked) : null,
      disabled: e.enabled === false,
    });
    if (e.checked) item.classList.add('is-checked');
    if (e.danger) item.classList.add('is-danger');
    if (hasChecks) {
      const check = h('span.nd-menu-check');
      check.append(svgEl(iconSvg('check', 12)));
      item.append(check);
    }
    if (hasIcons) {
      const icon = h('span.nd-menu-icon.nd-center');
      if (e.icon) icon.append(svgEl(e.icon));
      item.append(icon);
    }
    item.append(h('span.nd-menu-label', null, e.label));
    item.addEventListener('click', (ev) => {
      ev.stopPropagation();
      close();
      e.onClick();
    });
    menu.append(item);
  }

  document.body.append(menu);
  place(menu, anchor, opts);

  const onDown = (ev: PointerEvent) => {
    if (!menu.contains(ev.target as Node)) close();
  };
  const onKey = (ev: KeyboardEvent) => {
    if (ev.key === 'Escape') {
      ev.preventDefault();
      ev.stopPropagation();
      close();
    } else if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
      ev.preventDefault();
      moveFocus(menu, ev.key === 'ArrowDown' ? 1 : -1);
    }
  };
  const onBlur = () => close();
  // Attach after the opening click has finished bubbling.
  const timer = window.setTimeout(() => {
    document.addEventListener('pointerdown', onDown, true);
    document.addEventListener('contextmenu', onDown as unknown as EventListener, true);
  }, 0);
  document.addEventListener('keydown', onKey, true);
  window.addEventListener('blur', onBlur);
  window.addEventListener('resize', onBlur);

  let closed = false;
  function close() {
    if (closed) return;
    closed = true;
    window.clearTimeout(timer);
    document.removeEventListener('pointerdown', onDown, true);
    document.removeEventListener('contextmenu', onDown as unknown as EventListener, true);
    document.removeEventListener('keydown', onKey, true);
    window.removeEventListener('blur', onBlur);
    window.removeEventListener('resize', onBlur);
    menu.remove();
    if (openMenu === handle) openMenu = null;
  }
  const handle = { close };
  openMenu = handle;
  return close;
}

function place(menu: HTMLElement, anchor: MenuAnchor, opts: MenuOptions): void {
  const margin = 8;
  const vw = document.documentElement.clientWidth;
  const vh = document.documentElement.clientHeight;
  const mw = menu.offsetWidth;
  const mh = menu.offsetHeight;
  let x: number;
  let y: number;
  if (anchor instanceof Element) {
    const r = anchor.getBoundingClientRect();
    x = opts.align === 'center' ? r.left + r.width / 2 - mw / 2 : r.left;
    y = opts.placement === 'top' ? r.top - mh - 4 : r.bottom + 4;
    // No room below: open above (and the other way round).
    if (opts.placement !== 'top' && y + mh > vh - margin && r.top - mh - 4 >= margin) y = r.top - mh - 4;
    if (opts.placement === 'top' && y < margin) y = r.bottom + 4;
  } else {
    x = anchor.x;
    y = anchor.y;
    if (y + mh > vh - margin) y = anchor.y - mh;
    if (x + mw > vw - margin) x = anchor.x - mw;
  }
  x = Math.max(margin, Math.min(x, vw - mw - margin));
  y = Math.max(margin, Math.min(y, vh - mh - margin));
  menu.style.left = `${Math.round(x)}px`;
  menu.style.top = `${Math.round(y)}px`;
}

function moveFocus(menu: HTMLElement, dir: 1 | -1): void {
  const items = [...menu.querySelectorAll<HTMLButtonElement>('.nd-menu-item:not(:disabled)')];
  if (!items.length) return;
  const i = items.indexOf(document.activeElement as HTMLButtonElement);
  const next = items[(i + dir + items.length) % items.length] ?? items[0]!;
  next.focus();
}

// ------------------------------------------------------------------ device menu

export interface DeviceMenuCallbacks {
  /** After the default star was toggled (true = now a default device). */
  onDefaultToggled?: (device: DeviceDto, isDefault: boolean) => void;
}

/**
 * The plugin that owns a peer's extra menu items: keyed by the device id, by
 * its protocol (a plugin's protocol id is its plugin id), or by a plugin id
 * the device id is namespaced under ("<pluginId>:<peer>").
 */
export function peerMenuFor(
  device: DeviceDto,
  menus: Record<string, PluginMenuItemDto[]> | undefined,
): { pluginId: string; items: PluginMenuItemDto[] } | null {
  if (!menus) return null;
  const direct = menus[device.id];
  if (direct?.length) return { pluginId: device.protocol || device.id, items: direct };
  const byProtocol = device.protocol ? menus[device.protocol] : undefined;
  if (byProtocol?.length) return { pluginId: device.protocol, items: byProtocol };
  for (const [pluginId, items] of Object.entries(menus)) {
    if (items?.length && (device.id.startsWith(`${pluginId}:`) || device.id.startsWith(`${pluginId}/`)))
      return { pluginId, items };
  }
  return null;
}

/** App.CreateDeviceContextMenu: the default-device star, then up to four plugin items. */
export function showDeviceContextMenu(
  device: DeviceDto,
  pluginPeerMenus: Record<string, PluginMenuItemDto[]> | undefined,
  anchorOrPos: MenuAnchor,
  callbacks: DeviceMenuCallbacks = {},
): () => void {
  const isDefault = device.isDefault;
  const starIcon = isDefault
    ? iconSvg('star-outline', 14).replace('class="nd-svg"', 'class="nd-svg" style="color:var(--nd-text-2)"')
    : iconSvg('star', 14).replace('class="nd-svg"', 'class="nd-svg" style="color:var(--nd-accent)"');
  const entries: MenuEntry[] = [
    {
      label: t(isDefault ? 'def.unsetMenu' : 'def.setMenu'),
      icon: starIcon,
      onClick: () => {
        void toggleDefaultDevice(device.id)
          .then((added) => callbacks.onDefaultToggled?.(device, added))
          .catch(() => callbacks.onDefaultToggled?.(device, !isDefault));
      },
    },
  ];
  const extra = peerMenuFor(device, pluginPeerMenus);
  if (extra) {
    entries.push('separator');
    for (const item of extra.items.slice(0, 4)) {
      entries.push({
        label: item.label,
        checkable: item.checked,
        checked: item.checked,
        enabled: item.enabled,
        onClick: () => void pluginUiAction(extra.pluginId, 'peer', item.id, device.id),
      });
    }
  }
  return showContextMenu(entries, anchorOrPos);
}
