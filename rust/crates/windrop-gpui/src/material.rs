// SPDX-License-Identifier: GPL-2.0-only
//! One compositor backdrop per window. The other surfaces are ordinary GPUI
//! fills, not nested blur passes. Never fade a parent containing text/controls.
use super::*;
use windrop_win_shell::{chrome, contract::NativeThemeTokens};
use serde_json::Value;
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Solid,
    Mica,
    Tabbed,
    Acrylic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub mode: Mode,
    pub dark: bool,
    corners: &'static str,
    auto: bool,
}

impl Style {
    pub fn resolve(t: &Value, dark: bool, enabled: bool) -> Self {
        let name = t["chrome"]["backdrop"]
            .as_str()
            .or_else(|| t["backdrop"].as_str());
        let mode = if !enabled || t["base"] == "framed" {
            Mode::Solid
        } else {
            match name {
                Some("acrylic") => Mode::Acrylic,
                Some("tabbed") => Mode::Tabbed,
                Some("mica") | None => Mode::Mica,
                _ => Mode::Solid,
            }
        };
        let corners = match t["chrome"]["corners"].as_str() {
            Some("square") => "square",
            Some("roundSmall") => "roundSmall",
            _ => "round",
        };
        Self {
            mode,
            dark,
            corners,
            auto: name.is_none(),
        }
    }

    // Only automatic Fluent themes use frosted flyouts. A pack explicitly
    // asking for Mica / Mica Alt / solid must keep it on every window.
    fn for_window(mut self, floating: bool) -> Self {
        if floating && self.auto && self.mode == Mode::Mica {
            self.mode = Mode::Acrylic;
        }
        self
    }

    pub fn apply(self, t: &mut NativeThemeTokens) {
        t.use_mica = self.mode != Mode::Solid;
        t.backdrop_mode = match self.mode {
            Mode::Solid => "solid",
            Mode::Mica => "mica",
            Mode::Tabbed => "tabbed",
            Mode::Acrylic => "acrylic",
        }
        .into();
        t.window_corners = self.corners.into();
    }
}

// Read on the existing system theme tick, not on every animation frame.
pub fn supported() -> bool {
    use windows_sys::Win32::UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW},
    };
    if std::env::var("GPUI_DISABLE_DIRECT_COMPOSITION").is_ok_and(|v| v == "1" || v == "true")
        || !chrome::mica_allowed(
            chrome::windows_build_number(),
            chrome::transparency_enabled(),
            chrome::accent_on_title_bars(),
        )
    {
        return false;
    }
    let mut hc: HIGHCONTRASTW = unsafe { std::mem::zeroed() };
    hc.cbSize = std::mem::size_of::<HIGHCONTRASTW>() as u32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            (&mut hc as *mut HIGHCONTRASTW).cast(),
            0,
        ) != 0
            && hc.dwFlags & HCF_HIGHCONTRASTON == 0
    }
}

fn sync(w: &Window, style: Style) -> Mode {
    let hwnd = placement::handle(w);
    if hwnd == 0 {
        return Mode::Solid;
    }
    let mut native = NativeThemeTokens::fluent(style.dark);
    style.apply(&mut native);
    // Do not stack the GPUI acrylic accent policy over the DWM backdrop.
    w.set_background_appearance(WindowBackgroundAppearance::Opaque);
    if style.mode == Mode::Acrylic {
        native.use_mica = false;
        chrome::sync_window_chrome(hwnd, &native);
        w.set_background_appearance(WindowBackgroundAppearance::Blurred);
        return Mode::Acrylic;
    }
    if chrome::sync_window_chrome(hwnd, &native) {
        style.mode
    } else {
        Mode::Solid
    }
}

pub fn background(w: &mut Window, cx: &mut App) -> Rgba {
    root(w, cx, false)
}

/// Popups may lack a usable DWM backdrop. Sync the native chrome as usual,
/// but always paint the theme's opaque background behind the dialog text.
pub fn dialog_background(w: &mut Window, cx: &mut App) -> Rgba {
    Rgba {
        a: 1.,
        ..background(w, cx)
    }
}

pub fn root(w: &mut Window, cx: &mut App, floating: bool) -> Rgba {
    let style = skin::style().for_window(floating);
    // This state belongs to the rendered window (never a reused HWND). Reapply
    // only on a material or appearance transition, even while radar animates.
    let cache = w.use_keyed_state("windrop-backdrop", cx, |_, _| Cell::new(None));
    let applied = cache.read(cx);
    let mode = match applied.get() {
        Some((previous, mode)) if previous == style => mode,
        _ => {
            let mode = sync(w, style);
            applied.set(Some((style, mode)));
            mode
        }
    };
    // GPUI 0.2.2 uses additive destination alpha on Windows. A second
    // low-opacity fill over a tinted root would give the cards dark edges.
    // DWM tints Mica itself. Only GPUI blur needs a contrast-preserving wash.
    let mut fill = rgb(BG);
    fill.a = wash(mode, style.dark, w.is_window_active());
    fill
}

// DWM turns Mica solid by itself when a window loses the focus. The GPUI blur
// never changes, so do for it what WinUI does for its acrylic surfaces.
fn wash(mode: Mode, dark: bool, active: bool) -> f32 {
    match mode {
        Mode::Solid => 1.,
        Mode::Acrylic if !active => 1.,
        Mode::Acrylic if dark => 0.95,
        Mode::Acrylic => 0.925,
        Mode::Mica | Mode::Tabbed => 0.,
    }
}

pub fn surface(key: u32) -> Background {
    let style = skin::style();
    let mut base = rgb(key);
    if style.mode == Mode::Solid || !matches!(key, CARD | PANEL) {
        return solid_background(base);
    }
    // A single fill per surface. The falloff is intentionally subtle so
    // neighbouring cards don't look like separate panes of coloured glass.
    let mut top = base;
    let amount = if style.dark { 0.012 } else { 0.34 };
    top.r += (1. - base.r) * amount;
    top.g += (1. - base.g) * amount;
    top.b += (1. - base.b) * amount;
    top.a = 0.98;
    base.a = if key == PANEL { 0.945 } else { 0.93 };
    linear_gradient(
        160.,
        linear_color_stop(top, 0.),
        linear_color_stop(base, 1.),
    )
}

#[cfg(test)]
mod tests {
    use super::{Mode, NativeThemeTokens, Style, skin, wash};
    use serde_json::json;
    #[test]
    fn only_automatic_flyouts_switch_to_blur() {
        let style = |t| Style::resolve(&t, false, true);
        assert_eq!(style(json!({})).for_window(true).mode, Mode::Acrylic);
        assert_eq!(style(json!({})).for_window(false).mode, Mode::Mica);
        for (name, mode) in [
            ("mica", Mode::Mica),
            ("tabbed", Mode::Tabbed),
            ("solid", Mode::Solid),
            ("acrylic", Mode::Acrylic),
            ("other", Mode::Solid),
        ] {
            assert_eq!(style(json!({"backdrop":name})).for_window(true).mode, mode);
        }
        for dark in [false, true] {
            for active in [false, true] {
                assert_eq!(wash(Mode::Solid, dark, active), 1.);
                assert_eq!(wash(Mode::Mica, dark, active), 0.);
            }
            assert!((0.9..0.98).contains(&wash(Mode::Acrylic, dark, true)));
            assert_eq!(wash(Mode::Acrylic, dark, false), 1.);
        }
    }
    #[test]
    fn builtins_and_overrides_respect_system_policy() {
        for t in skin::builtins() {
            let expected = match skin::id(&t) {
                "macos" => Mode::Acrylic,
                "ink" | "comic" => Mode::Solid,
                _ => Mode::Mica,
            };
            assert_eq!(Style::resolve(&t, false, true).mode, expected);
            assert_eq!(Style::resolve(&t, true, false).mode, Mode::Solid);
        }
        let custom =
            json!({"backdrop":"solid","chrome":{"backdrop":"tabbed","corners":"roundSmall"}});
        let mut native = NativeThemeTokens::fluent(true);
        Style::resolve(&custom, true, true).apply(&mut native);
        assert_eq!(native.backdrop_mode, "tabbed");
        assert_eq!(native.window_corners, "roundSmall");
        assert!(native.use_mica);
        Style::resolve(&custom, true, false).apply(&mut native);
        assert!(!native.use_mica);
        assert_eq!(native.backdrop_mode, "solid");
    }
}
