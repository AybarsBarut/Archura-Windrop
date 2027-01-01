// SPDX-License-Identifier: GPL-2.0-only
// The "completely like Finder" window (FinderWindow.xaml, 620 x 400): traffic
// lights, the title with the send menu and the staged count in the middle, the
// macOS AirDrop grid, and Settings in the corner. No history, file list or
// status bar: it replaces the panel for those who turn Settings.FinderLook on.

import '../styles/views.css';
import { showContextMenu } from '../components/contextMenu';
import { iconSvg } from '../components/icons';
import { RadarView } from '../components/RadarView';
import { currentWindowAction, h, setText, show, svgEl } from '../lib/dom';
import { f, onLocaleChange, t } from '../lib/i18n';
import { addStagedFiles, clearStagedFiles, listen, openWindow, pickFilesToSend, type UnlistenFn } from '../lib/tauri';
import { ND_EVENTS, type AppStateDto, type DropHoverDto } from '../types/ipc';

export interface FinderViewOptions {
  onOpenSettings?: (tab: string) => void;
}

export class FinderView {
  readonly el: HTMLDivElement;
  readonly radar: RadarView;
  private state: AppStateDto;
  private readonly title: HTMLSpanElement;
  private readonly menuButton: HTMLButtonElement;
  private readonly clearButton: HTMLButtonElement;
  private readonly badge: HTMLSpanElement;
  private readonly settingsButton: HTMLButtonElement;
  private readonly lights: HTMLButtonElement[];
  private readonly cleanups: (() => void)[] = [];

  constructor(state: AppStateDto, private readonly opts: FinderViewOptions = {}) {
    this.state = state;
    this.el = h('div.nd-window');
    const view = h('div.nd-view', { 'data-view': 'finder' });
    this.el.append(view);

    // Title bar: traffic lights on the left, the name and the send menu in the middle.
    const light = (cls: string, action: () => void) => {
      const b = h(`button.nd-mac-dot.${cls}`, { type: 'button' });
      b.addEventListener('click', action);
      return b;
    };
    this.lights = [
      light('is-close', () => void currentWindowAction('close')),
      light('is-min', () => void currentWindowAction('minimize')),
      light('is-max', () => void currentWindowAction('toggle_maximize')),
    ];
    const dots = h('div.nd-mac-dots', null, ...this.lights);

    this.title = h('span.nd-finder-name');
    // The triangle: stage files first, then click a device.
    this.menuButton = h('button.nd-btn-title', { type: 'button', 'aria-haspopup': 'menu' });
    this.menuButton.append(svgEl(iconSvg('chevron-down', 9)));
    this.menuButton.addEventListener('click', () => this.openSendMenu());
    this.clearButton = h('button.nd-btn-title.is-clear', { type: 'button' });
    this.clearButton.append(svgEl(iconSvg('dismiss', 8)));
    this.clearButton.addEventListener('click', () => void clearStagedFiles());
    this.badge = h('span.nd-count-badge');
    const center = h('div.nd-finder-title', null, this.title, this.menuButton, this.clearButton, this.badge);

    const titlebar = h('header.nd-titlebar', { 'data-tauri-drag-region': '' }, dots, center);

    // Identity, the devices as tiles, who may find this PC, and Settings in the corner.
    this.radar = new RadarView(state, { finderMode: true, onOpenSettings: (tab) => this.openSettings(tab) });
    this.settingsButton = h('button.nd-btn-title.nd-finder-settings', { type: 'button' });
    this.settingsButton.append(svgEl(iconSvg('settings', 14)));
    this.settingsButton.addEventListener('click', () => this.openSettings('general'));
    const body = h('div.nd-finder-body', null, this.radar.el, this.settingsButton);

    view.append(titlebar, body);

    this.cleanups.push(onLocaleChange(() => this.update(this.state)));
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

    this.update(state);
  }

  update(state: AppStateDto): void {
    this.state = state;
    const count = state.files?.length ?? 0;
    setText(this.title, t('send.title'));
    this.menuButton.title = t('airdrop.addFiles');
    this.menuButton.setAttribute('aria-label', t('airdrop.addFiles'));
    this.clearButton.title = t('airdrop.clearStaged');
    this.clearButton.setAttribute('aria-label', t('airdrop.clearStaged'));
    show(this.clearButton, count > 0);
    show(this.badge, count > 0);
    setText(this.badge, String(count));
    const [close, min, zoom] = this.lights as [HTMLButtonElement, HTMLButtonElement, HTMLButtonElement];
    close.title = t('send.close');
    close.setAttribute('aria-label', 'Close');
    min.title = t('finder.minimize');
    min.setAttribute('aria-label', 'Minimize');
    zoom.title = t('finder.zoom');
    zoom.setAttribute('aria-label', 'Zoom');
    this.settingsButton.title = t('main.settings');
    this.settingsButton.setAttribute('aria-label', t('main.settings'));
    this.radar.update(state);
  }

  /** Drag hover: the Finder window decides the device under the pointer itself. */
  handleDropHover(p: DropHoverDto): void {
    this.radar.setDropHover(p.x, p.y, p.active);
  }

  destroy(): void {
    for (const c of this.cleanups) c();
    this.radar.destroy();
    this.el.remove();
  }

  private openSettings(tab: string): void {
    if (this.opts.onOpenSettings) this.opts.onOpenSettings(tab);
    else void openWindow('settings', tab);
  }

  /** The triangle next to the title: add files, or clear the staged ones. */
  private openSendMenu(): void {
    const count = this.state.files?.length ?? 0;
    showContextMenu(
      [
        { label: t('airdrop.addFiles'), icon: iconSvg('add', 14), onClick: () => void this.pickFiles() },
        ...(count > 0
          ? [{ label: f('airdrop.clearFiles', count), icon: iconSvg('delete', 14), onClick: () => void clearStagedFiles() }]
          : []),
      ],
      this.menuButton,
      { align: 'center' },
    );
  }

  private async pickFiles(): Promise<void> {
    try {
      const picked = await pickFilesToSend();
      if (picked.length) await addStagedFiles(picked);
    } catch {
      /* cancelled, or outside Tauri */
    }
  }
}

/** Mounts the Finder view into `root` (replacing its content). */
export function mountFinderView(root: HTMLElement, state: AppStateDto, opts?: FinderViewOptions): FinderView {
  const v = new FinderView(state, opts);
  root.replaceChildren(v.el);
  return v;
}
