//! Dedicated STA: tray, native layered panels and OLE stay alive without any WebView.
use crate::{
    chrome::*,
    contract::{RgbaColor, ShellEvent, ShellUiSnapshot},
    d2d::*,
    drag_watcher::DragWatcher,
    hotkey::{explorer_selection, HotkeyHandle},
    ole_drop::{DropCallback, ExtractedDrop, NativeDropTarget},
    tray::*,
};
use windrop_core::{l10n::L, settings::Settings};
use std::mem::size_of;
use std::sync::{mpsc, Arc};
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, Ole::*},
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
};

const PROBE: u32 = WM_APP + 217;
const TRAY_EVENT: u32 = WM_APP + 218;
const RESTORE_TRAY: u32 = WM_APP + 219;
const TRAY_RETRY_TIMER: usize = 3;
static TASKBAR_CREATED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

fn taskbar_restart(msg: u32, registered: u32) -> bool {
    registered != 0 && msg == registered
}
type Sample = (Panel, std::time::Instant, mpsc::SyncSender<(u128, bool)>);
const UPDATE: u32 = WM_APP + 211;
const PILL: u32 = WM_APP + 212;
const EXPAND: u32 = WM_APP + 213;
const END_DRAG: u32 = WM_APP + 214;
const STAGED: u32 = WM_APP + 215;
const LEAVE_DROP: u32 = WM_APP + 220;
const INVALID_DROP: u32 = WM_APP + 221;
const DIRECT_DROP: u32 = WM_APP + 222;
const RECOVERY_TIMER: usize = 42;
const RELEASE_GRACE_MS: u128 = 360;
const ERROR_MS: u128 = 1800;
const DEFAULT_HOVER_MS: u128 = 450;
const STOP: u32 = WM_APP + 216;

pub struct NativeHost {
    probe: mpsc::Sender<Sample>,
    hwnd: isize,
    tx: mpsc::Sender<(Settings, ShellUiSnapshot)>,
}
fn post(hwnd: isize, msg: u32) {
    unsafe {
        let _ = PostMessageW(HWND(hwnd as _), msg, WPARAM(0), LPARAM(0));
    }
}
impl NativeHost {
    pub fn start(
        settings: Settings,
        initial: ShellUiSnapshot,
        emit: impl Fn(ShellEvent) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        Self::start_with_menu(settings, initial, emit, false)
    }
    /// Use the operating system menu for GPUI; keep the existing desktop unchanged.
    pub fn start_with_menu(
        settings: Settings,
        initial: ShellUiSnapshot,
        emit: impl Fn(ShellEvent) + Send + Sync + 'static,
        system_menu: bool,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        let (probe, measure) = mpsc::channel();
        let (ready, start) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("windrop-shell".into())
            .spawn(move || {
                if let Err(e) = run(
                    settings,
                    initial,
                    Arc::new(emit),
                    rx,
                    measure,
                    &ready,
                    system_menu,
                ) {
                    let _ = ready.try_send(Err(e.to_string()));
                    eprintln!("native shell: {e}");
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            hwnd: start.recv().map_err(|e| e.to_string())??,
            tx,
            probe,
        })
    }
    pub fn update(&self, s: Settings, snap: ShellUiSnapshot) {
        if self.tx.send((s, snap)).is_ok() {
            post(self.hwnd, UPDATE);
        }
    }
    /// Called only on an isolated diagnostic host; timings include the STA queue,
    /// registration, layered submission and the nonactivating ShowWindow call.
    pub fn measure_panels(&self) -> Result<Vec<(&'static str, u128, bool)>, String> {
        let mut result = Vec::new();
        for (kind, name) in [
            (Panel::Menu, "tray"),
            (Panel::Pill, "pill"),
            (Panel::Expand, "expand"),
            (Panel::Staged, "staged"),
        ] {
            let (tx, rx) = mpsc::sync_channel(1);
            self.probe
                .send((kind, std::time::Instant::now(), tx))
                .map_err(|e| e.to_string())?;
            post(self.hwnd, PROBE);
            let (time, focus) = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|e| e.to_string())?;
            result.push((name, time, focus));
        }
        Ok(result)
    }
    pub fn stop(&self) {
        post(self.hwnd, STOP);
    }
}
type Emit = Arc<dyn Fn(ShellEvent) + Send + Sync>;
type Hotspots = Arc<std::sync::Mutex<Vec<(RECT, String)>>>;
struct Target(isize, Emit, Hotspots);
impl Target {
    fn emit_drop(&self, items: Vec<String>, pt: POINT) -> u32 {
        let target_ids = self
            .2
            .lock()
            .unwrap()
            .iter()
            .filter(|(r, _)| pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom)
            .map(|(_, id)| id.clone())
            .collect::<Vec<_>>();
        let message = if target_ids.is_empty() { STAGED } else { DIRECT_DROP };
        (self.1)(ShellEvent::DragFloatSend { target_ids, items });
        message
    }
}
impl DropCallback for Target {
    fn on_drag_enter(&self, ok: bool, pt: POINT) -> DROPEFFECT {
        post(self.0, if ok { EXPAND } else { INVALID_DROP });
        self.on_drag_over(ok, pt)
    }
    fn on_drag_over(&self, ok: bool, _: POINT) -> DROPEFFECT {
        if ok {
            DROPEFFECT_COPY
        } else {
            DROPEFFECT_NONE
        }
    }
    fn on_drag_leave(&self) {
        post(self.0, LEAVE_DROP);
    }
    fn on_drop(&self, data: ExtractedDrop, pt: POINT) -> DROPEFFECT {
        if data.items.is_empty() || data.too_many_virtual {
            post(self.0, INVALID_DROP);
            return DROPEFFECT_NONE;
        }
        post(self.0, self.emit_drop(data.items, pt));
        DROPEFFECT_COPY
    }
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Shell notifications can arrive via SendMessage, not just GetMessage.
    // Explorer broadcasts TaskbarCreated via SendMessage. Forward it to
    // the owning loop instead of mutating the tray in a reentrant callback.
    if taskbar_restart(msg, TASKBAR_CREATED.get().copied().unwrap_or(0)) {
        unsafe { let _ = PostMessageW(hwnd, RESTORE_TRAY, wp, lp); }
        return LRESULT(0);
    }
    if msg == WM_TRAY_CALLBACK {
        unsafe {
            let _ = PostMessageW(hwnd, TRAY_EVENT, wp, lp);
        }
        return LRESULT(0);
    }
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Menu,
    Modes,
    Pill,
    Expand,
    Staged,
}
// Staged-panel chip grid (WPF StagedChipsList): up to 6 chips, two per row, each with a ×.
const CHIP_MAX: usize = 6;
const CHIP_W: f32 = 190.;
const CHIP_H: f32 = 22.;
const CHIP_STEP: f32 = 26.;
const CHIP_REMOVE_W: f32 = 24.;
const BANNER_H: f32 = 30.;
const BANNER_STEP: f32 = 34.;
const CHIP_HIT_BASE: usize = 40;
const STRIP_INVALID_HIT: usize = 31;
fn chip_count(snap: &ShellUiSnapshot) -> usize {
    snap.staged.len().min(CHIP_MAX)
}
fn staged_chips_bottom(snap: &ShellUiSnapshot) -> f32 {
    let rows = chip_count(snap).div_ceil(2) as f32;
    114. + if rows > 0. { rows * CHIP_STEP + 2. } else { 0. }
}
fn staged_banner_y(snap: &ShellUiSnapshot) -> f32 {
    staged_chips_bottom(snap)
}
fn staged_pick_y(snap: &ShellUiSnapshot) -> f32 {
    staged_chips_bottom(snap)
        + if snap.invalid_staged.is_empty() { 0. } else { BANNER_STEP }
}
fn staged_devices_y(snap: &ShellUiSnapshot) -> f32 {
    staged_pick_y(snap) + 35.
}
#[derive(Clone, Copy, PartialEq)]
enum Feedback { Idle, Ready, Invalid }

impl Feedback {
    fn after_tick(self, elapsed_ms: u128, held: bool) -> Self {
        if self == Self::Invalid && !held && elapsed_ms >= ERROR_MS {
            Self::Idle
        } else {
            self
        }
    }

    fn heading(self, staged: bool) -> &'static str {
        match self {
            Self::Invalid => "send.unreadableShort",
            Self::Ready if staged => "drag.appendHint",
            _ => "drag.title",
        }
    }
}

fn drag_panel(current: Option<Panel>) -> Option<Panel> {
    match current {
        None => Some(Panel::Pill),
        Some(Panel::Staged) => Some(Panel::Staged),
        _ => None,
    }
}

fn expire_drag(kind: Panel, elapsed_ms: u128, held: bool) -> bool {
    matches!(kind, Panel::Pill | Panel::Expand) && !held && elapsed_ms >= RELEASE_GRACE_MS
}

// A press outside the card may still turn into a drag. Decide on release,
// and disarm the pending click as soon as either WinEvent or OLE sees a drag.
#[derive(Default)]
struct OutsideClick {
    down: bool,
    pending: bool,
}

impl OutsideClick {
    fn drag(&mut self) {
        self.down = true;
        self.pending = false;
    }

    fn tick(&mut self, down: bool, outside: bool) -> bool {
        if down && !self.down {
            self.pending = outside;
        }
        self.down = down;
        !down && std::mem::take(&mut self.pending) && outside
    }
}

struct Popup {
    kind: Panel,
    extra: Vec<(String, String, bool)>,
    rows: Vec<String>,
    menu_rows: Vec<String>,
    x: i32,
    y: i32,
    scale: f32,
    hover: Option<usize>,
    feedback: Feedback,
    width: f32,
    height: f32,
    snap: ShellUiSnapshot,
    selected: Vec<String>,
}
impl Popup {
    fn new(hwnd: HWND, kind: Panel, s: &Settings, snap: &ShellUiSnapshot) -> Self {
        let pt = cursor_position();
        let scale = dpi_scale_at(pt, hwnd) as f32;
        let (_, work) = monitor_rects_at(pt);
        let mut extra = Vec::new();
        let mut menu_rows = vec![
            L::t("tray.open"),
            format!(
                "{} {}",
                if s.discoverable { "✓" } else { "  " },
                L::t("tray.receive")
            ),
            format!(
                "{} {}",
                if s.auto_accept_mode != "off" {
                    "✓"
                } else {
                    "  "
                },
                L::t("tray.autoAccept")
            ),
            L::t("tray.mode") + "   ‹",
            L::t("wifi.tray"),
            L::t("tray.settings"),
            L::t("tray.report"),
            L::t("tray.quit"),
        ];
        let rows = match kind {
            Panel::Menu => vec![],
            Panel::Modes => ["concurrent", "ondemand", "dedicated", "off"]
                .iter()
                .map(|mode| {
                    format!(
                        "{} {}",
                        if snap.mode == *mode { "✓" } else { "  " },
                        L::t(&format!("mode.{mode}.short"))
                    )
                })
                .collect(),
            Panel::Pill => vec![L::t("drag.pill")],
            Panel::Expand => vec![L::t("drag.title"), L::t("drag.stageZoneHot")],
            Panel::Staged => vec![L::t("drag.pickDevices"), L::t("drag.appendHint")],
        };
        if matches!(kind, Panel::Menu | Panel::Modes) {
            for group in &snap.plugin_tray_menus {
                for item in &group.items {
                    menu_rows.insert(
                        5 + extra.len(),
                        format!(
                            "{}{} · {}",
                            if item.checked { "✓ " } else { "" },
                            group.display_name,
                            item.label
                        ),
                    );
                    extra.push((group.plugin_id.clone(), item.id.clone(), item.enabled));
                }
            }
        }
        let n = snap.devices.len().min(10).div_ceil(2).max(1) as f32;
        let (width, height): (f32, f32) = match kind {
            Panel::Menu => (216., 296. + 32. * extra.len() as f32),
            Panel::Modes => (458., 296. + 32. * extra.len() as f32),
            Panel::Pill => (if L::code() == "zh" {
                let extra=snap.default_targets.first().filter(|_|snap.default_targets.len()==1)
                    .map_or(0.,|t|t.name.chars().map(|c|if c.is_ascii(){7.}else{13.}).sum::<f32>()-42.).clamp(0.,120.);
                232.+extra+if snap.devices.is_empty() && snap.air_state!="standby"{0.}else{68.}
            } else { 390. }, 46.),
            Panel::Expand => (414., 242. + 60. * n),
            Panel::Staged => (414., staged_devices_y(snap) + 76. * n + 63.),
        };
        let w = (width * scale).ceil() as i32;
        let h = (height * scale).ceil() as i32;
        let (x, y) = if matches!(kind, Panel::Menu | Panel::Modes) {
            (
                (pt.x - w / 2).min(work.right - w).max(work.left),
                (pt.y - h).min(work.bottom - h).max(work.top),
            )
        } else {
            compute_float_position(
                &s.drag_float_dock,
                s.drag_float_anchor,
                s.drag_float_x,
                s.drag_float_y,
                taskbar_edge_at_cursor(),
                w,
                h,
                work.left,
                work.top,
                work.right,
                work.bottom,
                0, // Extend the drop surface all the way to the work-area edge.
            )
        };
        Self {
            kind,
            extra,
            rows,
            menu_rows,
            x,
            y,
            scale,
            hover: None,
            feedback: Feedback::Idle,
            width,
            height,
            snap: snap.clone(),
            selected: vec![],
        }
    }
    // Leave time for a release on the default shortcut before expanding.
    fn should_expand(&self, feedback: Feedback, elapsed_ms: u128) -> bool {
        self.kind == Panel::Pill && feedback == Feedback::Ready
            && (self.snap.default_targets.is_empty() || elapsed_ms >= DEFAULT_HOVER_MS)
    }

    fn update_targets(&self, targets: &mut Vec<(RECT, String)>) {
        targets.clear();
        for (i, d) in self.snap
            .devices
            .iter()
            .enumerate()
            .take(10)
            .filter(|(_, d)| !d.busy)
        {
            let (x, y, w, h) = match self.kind {
                Panel::Pill if d.is_default => (0., 0., self.width, self.height),
                Panel::Expand | Panel::Staged => self.cell(i),
                _ => continue,
            };
            let px = |x: f32| self.x + (x * self.scale) as i32;
            let py = |y: f32| self.y + (y * self.scale) as i32;
            targets.push((
                RECT {
                    left: px(x),
                    top: py(y),
                    right: px(x + w),
                    bottom: py(y + h),
                },
                d.id.clone(),
            ));
        }
    }

    fn cell(&self, i: usize) -> (f32, f32, f32, f32) {
        let staged = self.kind == Panel::Staged;
        (
            14. + (i % 2) as f32 * 196.,
            if staged { staged_devices_y(&self.snap) } else { 79. }
                + (i / 2) as f32 * if staged { 76. } else { 60. },
            190.,
            if staged { 68. } else { 52. },
        )
    }
    /// (index, x, y, w, h) of each visible staged chip, panel-local logical pixels.
    fn chips(&self) -> Vec<(usize, f32, f32, f32, f32)> {
        if self.kind != Panel::Staged {
            return Vec::new();
        }
        (0..chip_count(&self.snap))
            .map(|i| {
                (
                    i,
                    14. + (i % 2) as f32 * 196.,
                    114. + (i / 2) as f32 * CHIP_STEP,
                    CHIP_W,
                    CHIP_H,
                )
            })
            .collect()
    }
    fn menu_top(&self, i: usize) -> f32 {
        6. + i as f32 * 32.
            + if i > 0 { 10. } else { 0. }
            + if i >= 5 + self.extra.len() { 10. } else { 0. }
            + if i >= 7 + self.extra.len() { 10. } else { 0. }
    }
    fn hit(&self) -> Option<usize> {
        let p = cursor_position();
        let x = (p.x - self.x) as f32 / self.scale;
        let y = (p.y - self.y) as f32 / self.scale;
        if x < 0. || x >= self.width || y < 0. || y >= self.height {
            return None;
        }
        match self.kind {
            Panel::Modes if x < 242. => {
                return (y >= 100. && y < 228.).then(|| ((y - 100.) / 32.) as usize)
            }
            Panel::Modes | Panel::Menu => {
                return (0..8 + self.extra.len())
                    .find(|&i| y >= self.menu_top(i) && y < self.menu_top(i) + 32.)
                    .map(|i| {
                        if self.kind == Panel::Modes {
                            i + 100
                        } else {
                            i
                        }
                    })
            }
            Panel::Pill => return Some(0),
            _ => {}
        }
        if y < 42. {
            return Some(if x > 376. {
                20
            } else if x > 348. {
                21
            } else if x > 318. {
                22
            } else {
                27
            });
        }
        if y > self.height - 52. {
            return Some(if x > 221. { 23 } else { 24 });
        }
        if self.kind == Panel::Staged {
            // Summary card row: add / clear on the right, the card body itself sends with defaults.
            if y <= 110. {
                return Some(if x >= 352. {
                    29
                } else if x >= 288. {
                    28
                } else {
                    30
                });
            }
            // Staged chips: the right-hand × removes that one path, the rest keeps the panel open.
            for (i, cx, cy, cw, ch) in self.chips() {
                if x >= cx && x < cx + cw && y >= cy && y < cy + ch {
                    return Some(if x >= cx + cw - CHIP_REMOVE_W {
                        CHIP_HIT_BASE + i
                    } else {
                        27
                    });
                }
            }
            if !self.snap.invalid_staged.is_empty() {
                let by = staged_banner_y(&self.snap);
                if y >= by && y < by + BANNER_H {
                    return Some(if x >= 298. && x < 400. {
                        STRIP_INVALID_HIT
                    } else {
                        27
                    });
                }
            }
            if y < staged_devices_y(&self.snap) {
                let py = staged_pick_y(&self.snap);
                return Some(if y > py && x >= 275. {
                    25
                } else {
                    26
                });
            }
        }
        (0..self.snap.devices.len().min(10))
            .find(|&i| {
                let (a, b, w, h) = self.cell(i);
                x >= a && x < a + w && y >= b && y < b + h
            })
            .or(Some(26))
    }
    fn paint<'a>(
        &'a self,
        env: &'a D2dEnv,
        _dark: bool,
    ) -> windows::core::Result<impl Fn(&windows::Win32::Graphics::Direct2D::ID2D1RenderTarget) + 'a>
    {
        let w = self.width;
        let h = self.height;
        let theme = &self.snap.theme;
        let fg = theme.text;
        let accent = theme.accent;
        let muted = theme.text_2;
        let card = theme.card;
        let bg = theme.mica_solid;
        let fmt = env.text_format(
            "",
            13.,
            weight_normal(),
            align_left(),
            valign_center(),
            false,
        )?;
        let bold = env.text_format(
            if self.kind == Panel::Pill && L::code().starts_with("zh") {
                "Microsoft YaHei UI"
            } else { "" },
            if self.kind==Panel::Pill {13.}else{12.},
            if self.kind==Panel::Pill {weight_normal()}else{weight_semibold()},
            align_left(),
            valign_center(),
            false,
        )?;
        let small = env.text_format(
            "",
            11.,
            weight_normal(),
            align_left(),
            valign_center(),
            false,
        )?;
        let center = env.text_format(
            "",
            12.,
            weight_semibold(),
            align_center(),
            valign_center(),
            false,
        )?;
        let icon = env.text_format(
            "Segoe Fluent Icons",
            14.,
            weight_normal(),
            align_center(),
            valign_center(),
            false,
        )?;
        Ok(
            move |rt: &windows::Win32::Graphics::Direct2D::ID2D1RenderTarget| {
                let fill = |x, y, width, height, r, c| {
                    if let Ok(b) = brush(rt, c) {
                        unsafe { rt.FillRoundedRectangle(&rrect(x, y, width, height, r), &b) }
                    }
                };
                let label = |text: &str, x, y, width, height, c| {
                    draw_text(rt, text, &bold, rect_f(x, y, width, height), c)
                };
                let mid = |text: &str, x, y, width, height, c| {
                    draw_text(rt, text, &center, rect_f(x, y, width, height), c)
                };
                let glyph =
                    |text: &str, x, y, c| draw_text(rt, text, &icon, rect_f(x, y, 28., 30.), c);
                let mark=|x:f32,y:f32,size:f32|{
                    if theme.use_cat_mark{
                        draw_cat_mark(env,rt,x-size/2.,y-size/2.,size,accent,theme.on_accent);
                    }else{
                        draw_airdrop_mark(env,rt,x,y,size,accent);
                    }
                };
                let ready = self.feedback == Feedback::Ready;
                let invalid = self.feedback == Feedback::Invalid;
                if !matches!(self.kind, Panel::Menu | Panel::Modes) {
                    // Alpha-zero pixels on layered windows pass OLE hits through to the desktop.
                    fill(0., 0., w, h, 0., fg.with_alpha(0.02));
                }
                if self.kind == Panel::Pill {
                    let line=theme.skin_line.clamp(0.,3.);
                    fill(0.,0.,w,h,23.,theme.border_strong);
                    fill(line,line,w-2.*line,h-2.*line,23.-line,theme.float_pill_bg);
                    if self.hover==Some(0){fill(line,line,w-2.*line,h-2.*line,23.-line,theme.accent_subtle);}
                    fill(8., 8., 30., 30., 15., theme.accent_subtle);
                    mark(23.,23.,if theme.use_cat_mark{19.}else{17.});
                    if invalid {
                        label(&L::t(self.feedback.heading(false)), 44., 0., w - 46., 46., theme.error);
                        return;
                    }
                    let defaults = &self.snap.default_targets;
                    let txt = match defaults.len() {
                        0 => L::t("drag.pill"),
                        1 => L::f("drag.pillDefaultOne", &[&defaults[0].name]),
                        n => L::f("drag.pillDefaultMany", &[&n.to_string()]),
                    };
                    let badge=if !self.snap.devices.is_empty(){
                        L::f("drag.onlineCount", &[&self.snap.devices.len().to_string()])
                    } else if self.snap.air_state=="standby" {L::t("drag.standbyTag")}else{
                        label(&txt,48.,0.,w-56.,46.,fg);
                        return;
                    };
                    label(&txt, 48., 0., w - 120., 46., fg);
                    fill(w - 68., 12., 60., 20., 10., accent.with_alpha(0.12));
                    mid(
                        &badge,
                        w - 68.,
                        0.,
                        60.,
                        44.,
                        accent,
                    );
                    return;
                }
                if matches!(self.kind, Panel::Menu | Panel::Modes) {
                    let dx = w - 216.;
                    fill(dx, 0., 216., h, 10., bg);
                    if self.kind == Panel::Modes {
                        fill(0., 94., 234., 140., 9., bg);
                        for (i, row) in self.rows.iter().enumerate() {
                            let y = 100. + i as f32 * 32.;
                            let checked = row.contains('✓');
                            if checked || self.hover == Some(i) {
                                fill(
                                    6.,
                                    y,
                                    222.,
                                    30.,
                                    theme.menu_item_radius,
                                    accent.with_alpha(0.11),
                                );
                            }
                            glyph(
                                if checked { "\u{ECCB}" } else { "\u{ECCA}" },
                                26.,
                                y,
                                if checked { accent } else { muted },
                            );
                            label(
                                row.trim_start_matches('✓').trim(),
                                60.,
                                y,
                                170.,
                                32.,
                                if checked { accent } else { fg },
                            );
                        }
                    }
                    for (i, row) in self.menu_rows.iter().enumerate() {
                        let y = self.menu_top(i);
                        if i == 1 || i == 5 + self.extra.len() || i == 7 + self.extra.len() {
                            fill(dx + 10., y - 6., 196., 1., 0., fg.with_alpha(0.09));
                        }
                        if self.hover
                            == Some(if self.kind == Panel::Modes {
                                i + 100
                            } else {
                                i
                            })
                            || self.kind == Panel::Modes && i == 3
                        {
                            fill(dx + 6., y, 204., 31., 6., accent.with_alpha(0.11));
                        }
                        let ix = if i >= 5 + self.extra.len() {
                            i - self.extra.len()
                        } else {
                            i
                        };
                        if i == 0 {
                            draw_airdrop_mark(env, rt, dx + 24., y + 16., 14., accent);
                        } else {
                            glyph(
                                match ix {
                                    1 | 2 if row.contains('✓') => "\u{E73E}",
                                    3 => "\u{E774}",
                                    4 => "\u{E701}",
                                    5 => "\u{E713}",
                                    6 => "\u{E9D9}",
                                    7 => "\u{E7E8}",
                                    _ => "",
                                },
                                dx + 10.,
                                y,
                                accent,
                            );
                        }
                        draw_text(
                            rt,
                            row.trim_start_matches('✓').trim(),
                            if i == 0 { &bold } else { &fmt },
                            rect_f(dx + 42., y, 168., 32.),
                            fg,
                        );
                    }
                    return;
                }
                let staged = self.kind == Panel::Staged;
                fill(0., 0., w, h, theme.popup_radius, theme.float_card_bg);
                mark(24.,21.,15.);
                let heading = L::t(self.feedback.heading(staged));
                let ink = if invalid { theme.error } else if ready { accent } else { fg };
                label(&heading, 41., 0., if staged { 275. } else { 303. }, 42., ink);
                if staged {
                    glyph(
                        if self.snap.drag_float_pinned {
                            "\u{E77A}"
                        } else {
                            "\u{E718}"
                        },
                        320.,
                        6.,
                        muted,
                    );
                }
                glyph("\u{E713}", 348., 6., muted);
                glyph("\u{E711}", 376., 6., muted);
                fill(0., 41., w, 1., 0., fg.with_alpha(0.08));
                let n = self.snap.devices.len();
                if staged {
                    fill(14., 54., 386., 54., 14., if ready { theme.accent_subtle } else { card });
                    glyph("\u{E8A5}", 26., 65., accent);
                    let file = self
                        .snap
                        .staged
                        .first()
                        .and_then(|p| std::path::Path::new(p).file_name())
                        .unwrap_or_default()
                        .to_string_lossy();
                    let summary = if self.snap.staged.is_empty() {
                        L::t("drag.appendHint")
                    } else {
                        format!("{}  ·  {}", file, self.snap.staged.len())
                    };
                    label(
                        &summary,
                        64.,
                        57.,
                        211.,
                        44.,
                        fg,
                    );
                    fill(288., 68., 60., 26., 6., fg.with_alpha(0.06));
                    mid(&L::t("drag.add"), 288., 66., 60., 30., fg);
                    mid(&L::t("send.clear"), 352., 66., 48., 30., muted);
                    // Chips: one per staged path, red when the path no longer resolves; × removes that path.
                    let error = theme.error;
                    for (i, cx, cy, cw, ch) in self.chips() {
                        let path = &self.snap.staged[i];
                        let bad = self.snap.invalid_staged.contains(path);
                        fill(cx, cy, cw, ch, 6., if bad { theme.error_bg } else { theme.card_hover });
                        let name = std::path::Path::new(path)
                            .file_name()
                            .map(|v| v.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.clone());
                        draw_text(
                            rt,
                            &name,
                            &small,
                            rect_f(cx + 8., cy, cw - 10. - CHIP_REMOVE_W, ch),
                            if bad { error } else { fg },
                        );
                        draw_text(
                            rt,
                            "\u{E711}",
                            &icon,
                            rect_f(cx + cw - CHIP_REMOVE_W, cy, CHIP_REMOVE_W - 4., ch),
                            if bad { error } else { muted },
                        );
                    }
                    if !self.snap.invalid_staged.is_empty() {
                        let by = staged_banner_y(&self.snap);
                        fill(14., by, 386., BANNER_H, 8., theme.error_bg);
                        label(&L::t("drag.fixFilesFirst"), 24., by, 250., BANNER_H, error);
                        fill(298., by + 3., 94., BANNER_H - 6., 6., fg.with_alpha(0.06));
                        mid(&L::t("drag.removeInvalid"), 298., by, 94., BANNER_H, error);
                    }
                    let py = staged_pick_y(&self.snap);
                    label(&L::t("drag.pickDevices"), 14., py, 170., 34., fg);
                    label(
                        &L::f(
                            "drag.selectedRatio",
                            &[&self.selected.len().to_string(), &n.to_string()],
                        ),
                        170.,
                        py,
                        125.,
                        34.,
                        accent,
                    );
                    label(
                        &L::t(if self.selected.is_empty() {
                            "drag.selectAll"
                        } else {
                            "drag.unselectAll"
                        }),
                        303.,
                        py,
                        98.,
                        34.,
                        accent,
                    );
                    label(&L::t("send.more"), 16., h - 53., 186., 52., accent);
                    let ready = !self.snap.staged.is_empty() && !self.selected.is_empty();
                    fill(226., h - 41., 172., 30., 6., if ready { accent } else { muted });
                    mid(
                        &L::f("drag.sendMany", &[&self.selected.len().to_string()]),
                        226.,
                        h - 41.,
                        172.,
                        30.,
                        RgbaColor::rgb(255, 255, 255),
                    );
                } else {
                    label(&L::t("drag.directHint"), 14., 43., 286., 36., muted);
                    label(
                        &L::f("drag.nearbyCount", &[&n.to_string()]),
                        315.,
                        43.,
                        86.,
                        36.,
                        muted,
                    );
                    fill(14., h - 156., 386., 108., 16., if ready { theme.accent_subtle } else { card });
                    fill(190., h - 140., 34., 34., 17., accent.with_alpha(0.1));
                    glyph("\u{E898}", 193., h - 138., accent);
                    mid(&L::t(if ready { "drag.stageZoneHot" } else { "drag.stageZone" }), 18., h - 102., 378., 26., fg);
                    mid(&L::t("drag.stageSub"), 18., h - 80., 378., 22., muted);
                    label(&L::t("drag.disableHint"), 16., h - 36., 310., 36., muted);
                    label(&L::t("drag.goSettings"), 330., h - 36., 74., 36., accent);
                }
                if n == 0 {
                    mid(
                        &L::t("drag.scanningShort"),
                        14.,
                        if staged { 149. } else { 79. },
                        386.,
                        52.,
                        muted,
                    );
                }
                for (i, d) in self.snap.devices.iter().take(10).enumerate() {
                    let (x, y, cw, ch) = self.cell(i);
                    let checked = self.selected.contains(&d.id);
                    let color = if d.state == "sent" {
                        RgbaColor::rgb(18, 135, 32)
                    } else {
                        accent
                    };
                    fill(
                        x,
                        y,
                        cw,
                        ch,
                        14.,
                        if checked || (ready && self.hover == Some(i) && !d.busy) { accent } else { fg.with_alpha(0.1) },
                    );
                    fill(x + 1., y + 1., cw - 2., ch - 2., 13., card);
                    if checked || self.hover == Some(i) {
                        fill(
                            x + 1.,
                            y + 1.,
                            cw - 2.,
                            ch - 2.,
                            13.,
                            accent.with_alpha(0.12),
                        );
                    }
                    let cy = y + ch / 2.;
                    fill(x + 11., cy - 16., 32., 32., 16., accent.with_alpha(0.1));
                    glyph(
                        if d.state == "sent" {
                            "\u{E73E}"
                        } else {
                            d.device_glyph()
                        },
                        x + 13.,
                        cy - 15.,
                        color,
                    );
                    if d.progress > 0. {
                        draw_progress_arc(env, rt, x + 27., cy, 17., d.progress as f32, 2., color);
                    }
                    label(&d.name, x + 51., y + 6., 132., 23., fg);
                    draw_text(
                        rt,
                        &d.protocol_label,
                        &small,
                        rect_f(x + 51., y + 25., 128., 18.),
                        muted,
                    );
                    if staged {
                        draw_text(
                            rt,
                            &d.status,
                            &small,
                            rect_f(x + 51., y + 41., 128., 19.),
                            color,
                        );
                    }
                }
            },
        )
    }
    fn rasterize(&self, env: &D2dEnv, dark: bool) -> windows::core::Result<LayeredSurface> {
        let paint = self.paint(env, dark)?;
        LayeredSurface::render(
            env,
            (self.width * self.scale).ceil() as i32,
            (self.height * self.scale).ceil() as i32,
            self.scale * 96.,
            paint,
        )
    }
    fn present(&self, frame: &LayeredSurface, hwnd: HWND) -> windows::core::Result<()> {
        frame.present(hwnd, self.x, self.y)?;
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        Ok(())
    }
    fn draw(&self, env: &D2dEnv, hwnd: HWND) -> windows::core::Result<()> {
        self.present(&self.rasterize(env, self.snap.theme.dark)?, hwnd)
    }
}

// Pre-render resting frames only. Discard the staged bitmap when files change; never cache selections.
struct FirstFrame {
    dpi: f32,
    dark: bool,
    labels: Vec<String>,
    frame: LayeredSurface,
}
impl FirstFrame {
    fn labels(p: &Popup) -> Vec<String> {
        if p.kind == Panel::Menu {
            return p.menu_rows.clone();
        }
        let mut labels = vec![L::code().to_string(), p.snap.devices.len().to_string()];
        labels.push(p.snap.air_state.clone());
        labels.extend(p.snap.default_targets.iter().map(|v|v.name.clone()));
        labels
    }
    fn get<'a>(
        slot: &'a mut Option<Self>,
        p: &Popup,
        env: &D2dEnv,
    ) -> windows::core::Result<&'a LayeredSurface> {
        let dark = p.snap.theme.dark;
        let mut labels = Self::labels(p);
        labels.push(format!("{:?}", p.snap.theme));
        if matches!(p.kind, Panel::Expand | Panel::Staged) {
            labels.push(format!(
                "{:?}",
                p.snap.devices.iter().take(10).collect::<Vec<_>>()
            ));
            if p.kind == Panel::Staged {
                labels.push(format!(
                    "{}:{}:{:?}",
                    p.snap.drag_float_pinned,
                    p.snap.staged.join("|"),
                    p.snap.invalid_staged
                ));
            }
        }
        if !slot
            .as_ref()
            .is_some_and(|v| v.dpi == p.scale && v.dark == dark && v.labels == labels)
        {
            *slot = Some(Self {
                dpi: p.scale,
                dark,
                labels,
                frame: p.rasterize(env, dark)?,
            });
        }
        Ok(&slot.as_ref().unwrap().frame)
    }
}

fn run(
    mut settings: Settings,
    initial: ShellUiSnapshot,
    emit: Emit,
    rx: mpsc::Receiver<(Settings, ShellUiSnapshot)>,
    measure: mpsc::Receiver<Sample>,
    ready: &mpsc::SyncSender<Result<isize, String>>,
    system_menu: bool,
) -> windows::core::Result<()> {
    unsafe {
        OleInitialize(None)?;
        let env = D2dEnv::new()?;
        let class = HSTRING::from("Windrop.Shell.Native");
        register_window_class_hstring(&class, Some(proc));
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            &class,
            w!("Windrop"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            GetModuleHandleW(None)?,
            None,
        )?;
        let raw = hwnd.0 as isize;
        let mut tray = TrayIconHost::new(hwnd, &initial);
        let mut snapshot = initial;
        let mut keys = HotkeyHandle::new(hwnd);
        keys.update(settings.hotkey, &settings.hotkey_keys);
        let explorer = *TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
        let watcher = DragWatcher::new(
            || false,
            move || post(raw, PILL),
            move || post(raw, END_DRAG),
        );
        let zones = Hotspots::default();
        let target: IDropTarget =
            NativeDropTarget::new(Arc::new(Target(raw, emit.clone(), zones.clone()))).into();
        let mut registered = false;
        let mut panel: Option<Popup> = None;
        let mut selected = Vec::<String>::new();
        let mut msg = MSG::default();
        let started = std::time::Instant::now();
        let mut shown = started;
        let mut timer_running = false;
        let mut outside_click = OutsideClick::default();
        let mut feedback = Feedback::Idle;
        let mut feedback_at = started;
        let mut released = None::<std::time::Instant>;
        if settings.drag_float_window { SetTimer(hwnd, RECOVERY_TIMER, 80, None); }
        let mut moving = None::<(i32, i32)>;
        let mut menu_cache = None;
        let mut pill_cache = None;
        if !system_menu {
            let _ = FirstFrame::get(
                &mut menu_cache,
                &Popup::new(hwnd, Panel::Menu, &settings, &snapshot),
                &env,
            );
        }
        let _ = FirstFrame::get(
            &mut pill_cache,
            &Popup::new(hwnd, Panel::Pill, &settings, &snapshot),
            &env,
        );
        let mut expand_cache = None;
        let mut staged_cache = None;
        // Coalesce discovery bursts; warm panels on the STA outside the input path.
        SetTimer(hwnd, 2, 150, None);
        if !tray.ensure_registered() {
            SetTimer(hwnd, TRAY_RETRY_TIMER, 3000, None);
        }
        let _ = ready.send(Ok(raw));
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let mut probe = None;
            let mut hide = false;
            let mut show = None;
            if msg.hwnd == hwnd {
                match msg.message {
                    STOP => break,
                    PROBE => {
                        if let Ok((kind, t, tx)) = measure.try_recv() {
                            probe = Some((t, tx, GetForegroundWindow()));
                            show = Some(kind);
                        }
                    }
                    UPDATE => {
                        if let Some((new, snap)) = rx.try_iter().last() {
                            if settings.hotkey != new.hotkey
                                || settings.hotkey_keys != new.hotkey_keys
                            {
                                if !keys.update(new.hotkey, &new.hotkey_keys) {
                                    emit(ShellEvent::HotkeyRejected(new.hotkey_keys.clone()));
                                }
                            }
                            if settings.drag_float_window != new.drag_float_window {
                                if new.drag_float_window { SetTimer(hwnd, RECOVERY_TIMER, 80, None); }
                                else { let _ = KillTimer(hwnd, RECOVERY_TIMER); }
                            }
                            settings = new;
                            if tray.update(&snap, started.elapsed().as_millis() as u64, true) {
                                SetTimer(hwnd, TRAY_RETRY_TIMER, 3000, None);
                            }
                            if snapshot.staged != snap.staged
                                || snapshot.invalid_staged != snap.invalid_staged
                            {
                                staged_cache = None;
                            }
                            snapshot = snap;
                            SetTimer(hwnd, 2, 150, None);
                            if let Some(p) = panel
                                .as_ref()
                                .filter(|p| !matches!(p.kind, Panel::Menu | Panel::Modes))
                            {
                                if moving.is_none() {
                                    show = Some(p.kind);
                                }
                            }
                        }
                    }
                    TRAY_EVENT => match handle_tray_message(msg.wParam, msg.lParam) {
                        Some(TrayClick::Left) => {
                            hide = true;
                            emit(ShellEvent::TrayLeftClick);
                        }
                        Some(TrayClick::Right) if system_menu => {
                            hide = true;
                            if let Some(e) = native_menu(hwnd, &snapshot) {
                                emit(e);
                            }
                        }
                        Some(TrayClick::Right) => show = Some(Panel::Menu),
                        _ => {}
                    },
                    WM_HOTKEY => {
                        if HotkeyHandle::is_hotkey_message(msg.wParam, msg.lParam) {
                            emit(ShellEvent::HotkeyTriggered {
                                selected_files: explorer_selection(),
                            });
                        }
                    }
                    PILL if settings.drag_float_window && any_drag_button_down() && moving.is_none() => {
                        released = None;
                        outside_click.drag();
                        show = drag_panel(panel.as_ref().map(|p| p.kind));
                        if show == Some(Panel::Pill) {
                            emit(ShellEvent::DragFloatLookingChanged(true));
                        } else if show == Some(Panel::Staged) {
                            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0,
                                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                        }
                    }
                    EXPAND | INVALID_DROP | LEAVE_DROP => {
                        if let Some(p) = panel.as_ref().filter(|p| !matches!(p.kind, Panel::Menu | Panel::Modes)) {
                            outside_click.drag();
                            feedback_at = std::time::Instant::now();
                            feedback = match msg.message {
                                EXPAND => Feedback::Ready,
                                INVALID_DROP => Feedback::Invalid,
                                _ => Feedback::Idle,
                            };
                            // Keep geometry stable across child boundaries and brief leave/re-entry.
                            show = Some(if p.should_expand(feedback, 0) {
                                Panel::Expand
                            } else { p.kind });
                        }
                    }
                    STAGED | DIRECT_DROP => {
                        outside_click.drag();
                        feedback = Feedback::Idle;
                        released = None;
                        if msg.message == STAGED || panel.as_ref().is_some_and(|p| p.kind == Panel::Staged) {
                            // Direct delivery must not discard an already visible file list.
                            show = Some(Panel::Staged);
                        } else {
                            hide = panel.as_ref().is_some_and(|p| matches!(p.kind, Panel::Pill | Panel::Expand));
                        }
                    }
                    END_DRAG => {
                        released = Some(std::time::Instant::now());
                    }
                    WM_TIMER if msg.wParam.0 == RECOVERY_TIMER => {
                        if settings.drag_float_window && moving.is_none() { watcher.recover_drag(); }
                    }
                    WM_LBUTTONDOWN => {
                        if let Some(p) = panel
                            .as_ref()
                            .filter(|p| p.kind == Panel::Staged && p.hit() == Some(27))
                        {
                            let pt = cursor_position();
                            moving = Some((pt.x - p.x, pt.y - p.y));
                            SetCapture(hwnd);
                        }
                    }
                    WM_MOUSEMOVE if moving.is_some() => {
                        if let (Some((dx, dy)), Some(p)) = (moving, panel.as_mut()) {
                            let pt = cursor_position();
                            let (_, work) = monitor_rects_at(pt);
                            let w = (p.width * p.scale).ceil() as i32;
                            let h = (p.height * p.scale).ceil() as i32;
                            let (x, y) = clamp_float_origin(
                                pt.x - dx,
                                pt.y - dy,
                                w,
                                h,
                                work.left,
                                work.top,
                                work.right,
                                work.bottom,
                            );
                            let _ = SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                x,
                                y,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOACTIVATE,
                            );
                            for (rect, _) in zones.lock().unwrap().iter_mut() {
                                rect.left += x - p.x;
                                rect.right += x - p.x;
                                rect.top += y - p.y;
                                rect.bottom += y - p.y;
                            }
                            p.x = x;
                            p.y = y;
                        }
                    }
                    WM_LBUTTONUP if moving.is_some() => {
                        moving = None;
                        let _ = ReleaseCapture();
                        if let Some(p) = panel.as_ref() {
                            let (_, work) = monitor_rects_at(cursor_position());
                            let (x, y) = compute_free_ratio_from_origin(
                                p.x,
                                p.y,
                                (p.width * p.scale).ceil() as i32,
                                (p.height * p.scale).ceil() as i32,
                                work.left,
                                work.top,
                                work.right,
                                work.bottom,
                            );
                            emit(ShellEvent::DragFloatPlacementChanged {
                                dock: "custom".into(),
                                anchor: 0.,
                                x,
                                y,
                            });
                        }
                    }
                    WM_LBUTTONUP => {
                        if let Some(p) = &panel {
                            let click = match (p.kind, p.hit()) {
                                (Panel::Modes, Some(i)) if i >= 100 => (Panel::Menu, Some(i - 100)),
                                other => other,
                            };
                            match click {
                                (Panel::Menu, Some(0)) => emit(ShellEvent::TrayOpenMain),
                                (Panel::Menu, Some(1)) => {
                                    emit(ShellEvent::TrayToggleDiscoverable(!settings.discoverable))
                                }
                                (Panel::Menu, Some(2)) => emit(ShellEvent::TrayToggleAutoAccept),
                                (Panel::Menu, Some(3)) => show = Some(Panel::Modes),
                                (Panel::Menu, Some(4)) => emit(ShellEvent::TrayOpenWifi),
                                (Panel::Menu, Some(i)) if i >= 5 && i < 5 + p.extra.len() => {
                                    let (plugin_id, action_id, enabled) = p.extra[i - 5].clone();
                                    if enabled {
                                        emit(ShellEvent::TrayPluginAction {
                                            plugin_id,
                                            action_id,
                                        });
                                    }
                                }
                                (Panel::Menu, Some(i)) if i == 5 + p.extra.len() => {
                                    emit(ShellEvent::TrayOpenSettings("general".into()))
                                }
                                (Panel::Menu, Some(i)) if i == 6 + p.extra.len() => {
                                    emit(ShellEvent::TrayRunReport)
                                }
                                (Panel::Menu, Some(i)) if i == 7 + p.extra.len() => {
                                    emit(ShellEvent::TrayQuit)
                                }
                                (Panel::Modes, Some(i)) if i < 4 => {
                                    emit(ShellEvent::TraySelectMode(
                                        ["concurrent", "ondemand", "dedicated", "off"][i].into(),
                                    ))
                                }
                                (Panel::Staged, Some(22)) => {
                                    emit(ShellEvent::DragFloatPinChanged(
                                        !settings.drag_float_pinned,
                                    ));
                                    show = Some(Panel::Staged);
                                }
                                (Panel::Expand | Panel::Staged, Some(21))
                                | (Panel::Expand, Some(23)) => {
                                    emit(ShellEvent::TrayOpenSettings("general".into()))
                                }
                                (Panel::Staged, Some(24)) => emit(ShellEvent::TrayOpenMain),
                                (Panel::Staged, Some(26 | 27)) => show = Some(Panel::Staged),
                                (Panel::Staged, Some(28)) => {
                                    emit(ShellEvent::DragFloatAddFiles);
                                    show = Some(Panel::Staged);
                                }
                                (Panel::Staged, Some(29)) => emit(ShellEvent::DragFloatClear),
                                (Panel::Staged, Some(30)) => emit(ShellEvent::DragFloatSend {
                                    target_ids: vec![],
                                    items: vec![],
                                }),
                                (Panel::Staged, Some(25)) => {
                                    if selected.is_empty() {
                                        selected.extend(
                                            p.snap
                                                .devices
                                                .iter()
                                                .take(10)
                                                .filter(|d| !d.busy)
                                                .map(|d| d.id.clone()),
                                        );
                                    } else {
                                        selected.clear();
                                    }
                                    show = Some(Panel::Staged);
                                }
                                (Panel::Staged, Some(23)) => {
                                    if !selected.is_empty() && !p.snap.staged.is_empty() {
                                        emit(ShellEvent::DragFloatSend {
                                            target_ids: std::mem::take(&mut selected),
                                            items: vec![],
                                        });
                                    }
                                    show = Some(Panel::Staged);
                                }
                                (Panel::Staged, Some(i)) if i < 10 => {
                                    if let Some(d) = p.snap.devices.get(i) {
                                        if d.busy {
                                            emit(ShellEvent::DragFloatCancelDevice(d.id.clone()));
                                        } else if selected.contains(&d.id) {
                                            selected.retain(|v| v != &d.id);
                                        } else {
                                            selected.push(d.id.clone());
                                        }
                                    }
                                    show = Some(Panel::Staged);
                                }
                                (Panel::Staged, Some(i)) if i >= CHIP_HIT_BASE => {
                                    if let Some(path) = p.snap.staged.get(i - CHIP_HIT_BASE) {
                                        emit(ShellEvent::DragFloatRemoveStaged(path.clone()));
                                    }
                                    show = Some(Panel::Staged);
                                }
                                (Panel::Staged, Some(STRIP_INVALID_HIT)) => {
                                    emit(ShellEvent::DragFloatStripInvalid);
                                    show = Some(Panel::Staged);
                                }
                                _ => {}
                            }
                            hide = show.is_none();
                        }
                    }
                    WM_TIMER if msg.wParam.0 == TRAY_RETRY_TIMER => {
                        if tray.ensure_registered() {
                            let _ = KillTimer(hwnd, TRAY_RETRY_TIMER);
                        }
                    }
                    WM_TIMER if msg.wParam.0 == 2 => {
                        let _ = KillTimer(hwnd, 2);
                        if panel.is_none() && !snapshot.devices.iter().any(|d| d.busy) {
                            for (kind, slot) in [
                                (Panel::Menu, &mut menu_cache),
                                (Panel::Pill, &mut pill_cache),
                                (Panel::Expand, &mut expand_cache),
                                (Panel::Staged, &mut staged_cache),
                            ] {
                                if system_menu && kind == Panel::Menu {
                                    continue;
                                }
                                let _ = FirstFrame::get(
                                    slot,
                                    &Popup::new(hwnd, kind, &settings, &snapshot),
                                    &env,
                                );
                            }
                        }
                    }
                    WM_TIMER => {
                        if let Some(p) = &mut panel {
                            let hit = p.hit();
                            if p.kind == Panel::Menu && hit == Some(3) {
                                show = Some(Panel::Modes);
                            }
                            if hit != p.hover {
                                p.hover = hit;
                                let _ = p.draw(&env, hwnd);
                            }
                            let elapsed_ms = feedback_at.elapsed().as_millis();
                            let held = any_drag_button_down();
                            let next = feedback.after_tick(elapsed_ms, held);
                            if next != feedback {
                                feedback = next;
                                p.feedback = next;
                                let _ = p.draw(&env, hwnd);
                            }
                            if held && p.should_expand(feedback, elapsed_ms) {
                                show = Some(Panel::Expand);
                            }
                            let expired = released.is_some_and(|at| {
                                let elapsed = at.elapsed().as_millis();
                                expire_drag(p.kind, elapsed, held) && feedback != Feedback::Invalid
                            });
                            let down = left_button_down();
                            let outside = hit.is_none() && moving.is_none();
                            hide = expired || match p.kind {
                                Panel::Menu | Panel::Modes => (outside && down) || shown.elapsed().as_secs() > 30,
                                Panel::Staged => outside_click.tick(down, outside && !settings.drag_float_pinned),
                                _ => false,
                            };
                        }
                    }
                    m if m == RESTORE_TRAY || taskbar_restart(m, explorer) => {
                        if !tray.re_add_after_explorer_restart() {
                            SetTimer(hwnd, TRAY_RETRY_TIMER, 3000, None);
                        }
                    }
                    _ => {}
                }
            }
            // A queued drop or pinned panel must not survive uninstallation.
            if !settings.drag_float_window && probe.is_none() {
                show = show.filter(|k| matches!(k, Panel::Menu | Panel::Modes));
                if show.is_none() && panel.as_ref().is_some_and(|p| !matches!(p.kind, Panel::Menu | Panel::Modes)) {
                    hide = true;
                }
            }
            if let Some(kind) = show {
                if !matches!(kind, Panel::Menu | Panel::Modes) && !registered {
                    registered = RegisterDragDrop(hwnd, &target).is_ok();
                }
                if kind == Panel::Menu && registered {
                    let _ = RevokeDragDrop(hwnd);
                    registered = false;
                }
                let mut popup = Popup::new(hwnd, kind, &settings, &snapshot);
                if let Some(old) = panel.as_ref() {
                    if kind == Panel::Modes {
                        let (_, work) = monitor_rects_at(cursor_position());
                        popup.x = (old.x
                            - if old.kind == Panel::Modes {
                                0
                            } else {
                                (242. * old.scale) as i32
                            })
                        .max(work.left);
                        popup.y = old.y;
                    }
                }
                selected.retain(|id| snapshot.devices.iter().take(10).any(|d| d.id == *id && !d.busy));
                popup.selected = selected.clone();
                popup.feedback = feedback;
                if feedback != Feedback::Idle { popup.hover = popup.hit(); }
                let mut targets = zones.lock().unwrap();
                popup.update_targets(&mut targets);
                drop(targets);
                if probe.is_some() {
                    popup.x = -20000;
                    popup.y = -20000;
                }
                let draw = match kind {
                    _ if feedback != Feedback::Idle => popup.draw(&env, hwnd),
                    Panel::Menu => FirstFrame::get(&mut menu_cache, &popup, &env)
                        .and_then(|v| popup.present(v, hwnd)),
                    Panel::Pill => FirstFrame::get(&mut pill_cache, &popup, &env)
                        .and_then(|v| popup.present(v, hwnd)),
                    Panel::Expand
                        if popup.selected.is_empty()
                            && !snapshot.devices.iter().any(|d| d.busy) =>
                    {
                        FirstFrame::get(&mut expand_cache, &popup, &env)
                            .and_then(|v| popup.present(v, hwnd))
                    }
                    Panel::Staged
                        if popup.selected.is_empty()
                            && !snapshot.devices.iter().any(|d| d.busy) =>
                    {
                        FirstFrame::get(&mut staged_cache, &popup, &env)
                            .and_then(|v| popup.present(v, hwnd))
                    }
                    _ => popup.draw(&env, hwnd),
                };
                if let Some((t, tx, fg)) = probe {
                    let micros = t.elapsed().as_micros();
                    let focus = fg == GetForegroundWindow();
                    if draw.is_ok() {
                        let _ = tx.send((micros, focus));
                    }
                    hide = true;
                }
                if draw.is_ok() {
                    panel = Some(popup);
                    shown = std::time::Instant::now();
                }
            }
            if hide {
                if moving.take().is_some() {
                    let _ = ReleaseCapture();
                }
                let _ = ShowWindow(hwnd, SW_HIDE);
                if panel
                    .as_ref()
                    .is_some_and(|p| !matches!(p.kind, Panel::Menu | Panel::Modes))
                {
                    emit(ShellEvent::DragFloatLookingChanged(false));
                    selected.clear();
                }
                panel = None;
                outside_click = OutsideClick::default();
                released = None;
                feedback = Feedback::Idle;
                if registered {
                    let _ = RevokeDragDrop(hwnd);
                    registered = false;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if watcher.needs_poll() {
                watcher.poll_tick();
            }
            let need_timer = panel.is_some() || watcher.needs_poll();
            if need_timer != timer_running {
                if need_timer {
                    timer_running = SetTimer(hwnd, 1, 16, None) != 0;
                } else {
                    let _ = KillTimer(hwnd, 1);
                    timer_running = false;
                }
            }
        }
        if registered {
            let _ = RevokeDragDrop(hwnd);
        }
        drop(watcher);
        drop(tray);
        keys.unregister();
        let _ = DestroyWindow(hwnd);
        OleUninitialize();
    }
    Ok(())
}

pub fn snapshot(
    name: &str,
    theme: crate::contract::NativeThemeTokens,
) -> windows::core::Result<Vec<u8>> {
    ensure_com_sta();
    let env = D2dEnv::new()?;
    let kind = match name {
        "tray" => Panel::Modes,
        "drag-float-expand" => Panel::Expand,
        "drag-float-staged" | "drag-float-pinned" => Panel::Staged,
        _ => Panel::Pill,
    };
    let mut snap = ShellUiSnapshot::default();
    let dark = theme.dark;
    snap.theme = theme;
    snap.staged = vec!["IMG_2048.HEIC".into(), "IMG_2049.jpg".into()];
    snap.drag_float_pinned = name.ends_with("-pinned");
    for (i, device) in ["iPhone", "MacBook Air", "iPad Pro", "iPhone 15 Pro Max"]
        .iter()
        .enumerate()
    {
        snap.devices.push(crate::contract::ShellPeerCard {
            id: i.to_string(),
            name: device.to_string(),
            model: device.to_string(),
            protocol_label: "AirDrop".into(),
            is_default: i == 1 && name.ends_with("-default"),
            progress: if i == 1 && kind == Panel::Staged {
                0.42
            } else {
                0.
            },
            ..Default::default()
        });
    }
    if name.ends_with("-default") {
        let offline=name.ends_with("-offline-default");
        if offline {snap.devices.clear();}
        snap.default_targets.push(crate::contract::ShellDefaultTarget{
            name:if offline{"iPhone"}else{"MacBook Air"}.into(),
            protocol:"airdrop".into(),key:"fixture".into()
        });
    }
    let mut popup = Popup::new(HWND::default(), kind, &Settings::default(), &snap);
    if kind == Panel::Staged {
        popup.selected.push("0".into());
    }
    if name.ends_with("-pinned") {
        popup.rows[0].push_str(" · 📌");
    }
    let (bmp, rt) = env.create_wic_target(popup.width as u32, popup.height as u32, 96.)?;
    unsafe {
        rt.BeginDraw();
        rt.Clear(None);
        popup.paint(&env, dark)?(&rt);
        rt.EndDraw(None, None)?;
    }
    env.encode_wic_png(&bmp)
}

// Keep the Windows menu keyboard/accessibility behavior and WPF's grouping.
/// Height of the blank picture in a tray menu row, before Windows adds its margins.
const MENU_ROW: f64 = 30.;

/// Lets popup menus follow a dark theme. uxtheme exports this by ordinal only;
/// without it, or before Windows 10 1903, menus simply stay light.
fn dark_menus(dark: bool) {
    use windows::{core::{s, PCSTR}, Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA}};
    if windows_build_number() < 18362 {
        return;
    }
    unsafe {
        let Ok(lib) = LoadLibraryA(s!("uxtheme.dll")) else { return };
        let (Some(set), Some(flush)) = (
            GetProcAddress(lib, PCSTR(135 as *const u8)),
            GetProcAddress(lib, PCSTR(136 as *const u8)),
        ) else { return };
        let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set);
        let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
        set(if dark { 2 } else { 3 }); // ForceDark, ForceLight
        flush();
    }
}

struct TrayMenu<'a> {
    handle: HMENU,
    actions: Vec<(&'a String, &'a crate::contract::ShellPluginMenuItem)>,
    spacer: windows::Win32::Graphics::Gdi::HBITMAP,
}

impl Drop for TrayMenu<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.handle);
            if !self.spacer.is_invalid() {
                let _ = windows::Win32::Graphics::Gdi::DeleteObject(self.spacer);
            }
        }
    }
}

impl<'a> TrayMenu<'a> {
    fn build(snapshot: &'a ShellUiSnapshot) -> Option<Self> {
        let t = &snapshot.strings;
        let append = |menu, id, label: &str, flags| unsafe {
            let text = HSTRING::from(label.replace('&', "&&").as_str());
            AppendMenuW(menu, flags, id, &text).ok()
        };
        let check = |on| if on { MF_CHECKED } else { MF_STRING };
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let mut result = Self { handle: menu, actions: Vec::new(), spacer: Default::default() };
            append(menu, 1, &t.tray_open, MF_STRING)?;
            let _ = SetMenuDefaultItem(menu, 1, 0);
            AppendMenuW(menu, MF_SEPARATOR, 0, None).ok()?;
            append(menu, 2, &t.tray_receive, check(snapshot.allow_discoverable))?;
            append(menu, 3, &t.tray_auto_accept, check(snapshot.auto_accept_mode != "off"))?;
            let sub = CreatePopupMenu().ok()?;
            if append(menu, sub.0 as usize, &t.tray_mode, MF_POPUP).is_none() {
                let _ = DestroyMenu(sub);
                return None;
            }
            for (id, mode, title) in [
                (4, "concurrent", &t.mode_concurrent_short),
                (5, "ondemand", &t.mode_ondemand_short),
                (11, "dedicated", &t.mode_dedicated_short),
                (6, "off", &t.mode_off_short),
            ] {
                append(sub, id, title, check(snapshot.mode == mode))?;
            }
            append(menu, 7, &t.wifi_tray, MF_STRING)?;
            for group in &snapshot.plugin_tray_menus {
                if group.items.is_empty() { continue; }
                AppendMenuW(menu, MF_SEPARATOR, 0, None).ok()?;
                append(menu, 0, &group.display_name, MF_GRAYED)?;
                for item in &group.items {
                    let mut flags = check(item.checked);
                    if !item.enabled { flags |= MF_GRAYED; }
                    append(menu, 100 + result.actions.len(), &item.label, flags)?;
                    result.actions.push((&group.plugin_id, item));
                }
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, None).ok()?;
            append(menu, 8, &t.tray_settings, MF_STRING)?;
            append(menu, 10, &t.tray_report, MF_STRING)?;
            AppendMenuW(menu, MF_SEPARATOR, 0, None).ok()?;
            append(menu, 9, &t.tray_quit, MF_STRING)?;
            Some(result)
        }
    }
    /// Rows tall enough for a finger. A transparent picture sets the height, so
    /// Windows still draws the menu and keeps its corners, keyboard and Narrator.
    fn roomy(&mut self, scale: f64) -> windows::core::Result<()> {
        use windows::Win32::Graphics::Gdi::*;
        let px = |v: f64| (v * scale).round() as i32;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: px(16.),
                biHeight: -px(MENU_ROW),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // Windows zero-fills the section: every pixel is fully transparent.
        let mut bits = std::ptr::null_mut();
        self.spacer = unsafe {
            CreateDIBSection(HDC::default(), &info, DIB_RGB_COLORS, &mut bits, None, 0)?
        };
        self.space(self.handle)
    }
    fn space(&self, menu: HMENU) -> windows::core::Result<()> {
        unsafe {
            // Check marks and pictures share one column.
            SetMenuInfo(menu, &MENUINFO {
                cbSize: size_of::<MENUINFO>() as u32,
                fMask: MIM_STYLE,
                dwStyle: MNS_CHECKORBMP,
                ..Default::default()
            })?;
            for i in 0..GetMenuItemCount(menu).max(0) {
                let mut item = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_FTYPE | MIIM_SUBMENU,
                    ..Default::default()
                };
                GetMenuItemInfoW(menu, i as u32, true, &mut item)?;
                if item.fType.0 & MFT_SEPARATOR.0 != 0 { continue; }
                if !item.hSubMenu.is_invalid() { self.space(item.hSubMenu)?; }
                SetMenuItemInfoW(menu, i as u32, true, &MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_BITMAP,
                    hbmpItem: self.spacer,
                    ..Default::default()
                })?;
            }
        }
        Ok(())
    }
    fn event(&self, snapshot: &ShellUiSnapshot, cmd: i32) -> Option<ShellEvent> {
        let actions = &self.actions;
        Some(match cmd {
            1 => ShellEvent::TrayOpenMain,
            2 => ShellEvent::TrayToggleDiscoverable(!snapshot.allow_discoverable),
            3 => ShellEvent::TrayToggleAutoAccept,
            4..=6 => ShellEvent::TraySelectMode(
                ["concurrent", "ondemand", "off"][(cmd - 4) as usize].into(),
            ),
            11 => ShellEvent::TraySelectMode("dedicated".into()),
            7 => ShellEvent::TrayOpenWifi,
            8 => ShellEvent::TrayOpenSettings("general".into()),
            9 => ShellEvent::TrayQuit,
            10 => ShellEvent::TrayRunReport,
            k if k >= 100 => {
                let (id,item)=actions.get((k-100) as usize)?;
                if !item.enabled {return None;}
                ShellEvent::TrayPluginAction {plugin_id:id.to_string(),action_id:item.id.clone()}
            },
            _ => return None,
        })
    }
}

fn native_menu(hwnd: HWND, snapshot: &ShellUiSnapshot) -> Option<ShellEvent> {
    let mut menu = TrayMenu::build(snapshot)?;
    dark_menus(snapshot.theme.dark);
    if let Err(e) = menu.roomy(dpi_scale_at(cursor_position(), hwnd)) {
        tracing::debug!("tray menu spacing: {e}");
    }
    unsafe {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt).ok()?;
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(menu.handle, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            pt.x, pt.y, hwnd, None).0;
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        menu.event(snapshot, cmd)
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;
    fn drop_fixture() -> (Popup, Target, mpsc::Receiver<ShellEvent>) {
        let (tx, rx) = mpsc::channel();
        let target = Target(0, Arc::new(move |event| tx.send(event).unwrap()), Hotspots::default());
        let popup = Popup::new(HWND::default(), Panel::Pill, &Settings::default(), &ShellUiSnapshot::default());
        (popup, target, rx)
    }

    #[test]
    fn dragfloat_pill_sends_to_idle_defaults_but_expanded_blank_stages() {
        let (mut p, target, rx) = drop_fixture();
        for (id, is_default, busy) in [("one", true, false), ("two", true, false),
            ("occupied", true, true), ("other", false, false)] {
            p.snap.devices.push(crate::contract::ShellPeerCard {
                id: id.into(), is_default, busy, ..Default::default()
            });
            if is_default {
                p.snap.default_targets.push(crate::contract::ShellDefaultTarget {
                    name: id.into(), ..Default::default()
                });
            }
        }
        let point = POINT { x: p.x + 1, y: p.y + 1 };
        assert!(!p.should_expand(Feedback::Ready, DEFAULT_HOVER_MS - 1));
        assert!(p.should_expand(Feedback::Ready, DEFAULT_HOVER_MS));
        p.update_targets(&mut target.2.lock().unwrap());
        assert_eq!(target.emit_drop(vec!["a".into()], point), DIRECT_DROP);
        assert!(matches!(rx.try_recv(), Ok(ShellEvent::DragFloatSend { target_ids, .. })
            if target_ids == ["one", "two"]));
        p.kind = Panel::Expand;
        p.update_targets(&mut target.2.lock().unwrap());
        assert_eq!(target.emit_drop(vec!["b".into()], point), STAGED);
        assert!(matches!(rx.try_recv(), Ok(ShellEvent::DragFloatSend { target_ids, items })
            if target_ids.is_empty() && items == ["b"]));
    }

    #[test]
    fn dragfloat_without_defaults_routes_successive_drops_to_staging() {
        let (mut p, target, rx) = drop_fixture();
        assert!(p.should_expand(Feedback::Ready, 0));
        for (kind, file) in [(Panel::Pill, "a"), (Panel::Staged, "b")] {
            p.kind = kind;
            p.update_targets(&mut target.2.lock().unwrap());
            assert_eq!(target.emit_drop(vec![file.into()], POINT { x: p.x + 1, y: p.y + 1 }), STAGED);
            assert!(matches!(rx.try_recv(), Ok(ShellEvent::DragFloatSend { target_ids, items })
                if target_ids.is_empty() && items == [file]));
        }
    }

    #[test]
    fn dragfloat_invalid_feedback_restores_staged_heading_without_closing() {
        let invalid = Feedback::Invalid;
        assert_eq!(invalid.after_tick(ERROR_MS - 1, false).heading(true), "send.unreadableShort");
        assert!(invalid.after_tick(ERROR_MS, true) == invalid);
        assert_eq!(invalid.after_tick(ERROR_MS, false).heading(true), "drag.title");
        assert!(!expire_drag(Panel::Staged, ERROR_MS, false));
        assert!(Feedback::Ready.after_tick(ERROR_MS, false) == Feedback::Ready);
    }

    #[test]
    fn dragfloat_outside_press_waits_for_late_drag_detection() {
        let mut click = OutsideClick::default();
        for _ in 0..6 {
            assert!(!click.tick(true, true));
        }
        click.drag();
        assert!(!click.tick(true, true));
        assert!(!click.tick(false, true));
        assert!(!click.tick(true, true));
        assert!(click.tick(false, true));
        assert!(!click.tick(false, true));
    }
    #[test]
    fn dragfloat_reuses_staged_panel_without_replacing_menus() {
        assert!(drag_panel(None) == Some(Panel::Pill));
        assert!(drag_panel(Some(Panel::Staged)) == Some(Panel::Staged));
        assert!(drag_panel(Some(Panel::Expand)).is_none());
        assert!(drag_panel(Some(Panel::Menu)).is_none());
    }
    #[test]
    fn dragfloat_release_waits_for_ole_and_never_hides_staged_files() {
        for kind in [Panel::Pill, Panel::Expand] {
            assert!(!expire_drag(kind, RELEASE_GRACE_MS - 1, false));
            assert!(expire_drag(kind, RELEASE_GRACE_MS, false));
            assert!(!expire_drag(kind, 3000, true));
        }
        assert!(!expire_drag(Panel::Staged, 3000, false));
    }
    #[test]
    fn taskbar_restart_requires_a_registered_message() {
        assert!(!taskbar_restart(0, 0));
        assert!(!taskbar_restart(WM_TIMER, 0xc123));
        assert!(taskbar_restart(0xc123, 0xc123));
    }
    #[test]
    fn native_menu_groups_and_commands() {
        let mut snap = ShellUiSnapshot::default();
        snap.strings = crate::contract::ShellLocalizedStrings::from_core_l10n();
        snap.mode = "ondemand".into();
        let mut menu = TrayMenu::build(&snap).unwrap();
        menu.roomy(1.5).unwrap();
        unsafe {
            for (menu, i) in [(menu.handle, 2), (GetSubMenu(menu.handle, 4), 0)] {
                let mut item = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_BITMAP,
                    ..Default::default()
                };
                GetMenuItemInfoW(menu, i, true, &mut item).unwrap();
                assert!(!item.hbmpItem.is_invalid());
            }
            assert_eq!(GetMenuItemCount(menu.handle), 11);
            let sub = GetSubMenu(menu.handle, 4);
            assert!(!sub.is_invalid());
            assert_eq!(GetMenuItemCount(sub), 4);
            for (pos, id) in [4,5,11,6].into_iter().enumerate() {
                assert_eq!(GetMenuItemID(sub, pos as i32), id);
                let flags = GetMenuState(sub, id, MF_BYCOMMAND);
                assert_eq!(flags & MF_CHECKED.0 != 0, id == 5);
            }
            for (pos, id) in [(0,1),(2,2),(3,3),(5,7),(7,8),(8,10),(10,9)] {
                assert_eq!(GetMenuItemID(menu.handle, pos), id);
                assert!(menu.event(&snap,id as i32).is_some());
            }
        }
        assert!(matches!(menu.event(&snap,11), Some(ShellEvent::TraySelectMode(mode)) if mode=="dedicated"));
        assert!(matches!(menu.event(&snap,5), Some(ShellEvent::TraySelectMode(mode)) if mode=="ondemand"));
        assert!(matches!(menu.event(&snap,10),Some(ShellEvent::TrayRunReport)));
        assert!(menu.event(&snap,0).is_none());
    }
}
