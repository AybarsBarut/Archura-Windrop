// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_core::l10n::L;
use windrop_win_shell::chrome;
use serde_json::{json, Value};
use std::cell::Cell;

pub const DIALOG: u32 = 0x1000001;
pub const FAILED: u32 = 0x1000002;
pub const DECLINED: u32 = 0x1000003;
pub const ASKING: u32 = 0x1000004;
pub const SENDING: u32 = 0x1000005;
pub const ON_ACCENT: u32 = 0x1000000;
pub const FRAME: u32 = 0x1000006;
pub const FILL: u32 = 0x1000007;
pub const THUMB: u32 = 0x1000008;
pub const PICKED: u32 = 0x1000009;
pub const OFF: u32 = 0x100000a;
/// Palette names a theme may write as `@Name`.
pub fn token(name: &str) -> Option<u32> {
    Some(match name {
        "Accent" => TEAL,
        "OnAccent" => ON_ACCENT,
        "AccentSubtle" => TINT,
        "Text" => INK,
        "Text2" => SUB,
        "MicaSolid" => BG,
        "Card" => CARD,
        "CardHover" => 0xffffff,
        "RadarBg" => PANEL,
        "DialogSurface" => DIALOG,
        "Border" => EDGE,
        "BorderStrong" => 0xd1d1d1,
        "Frame" => FRAME,
        "BubbleFrame" => 0x45958f,
        "Highlight" => 0xe0eceb,
        "Success" => GREEN,
        "SuccessBg" => 0xdff6dd,
        "Error" => RED,
        _ => return None,
    })
}
pub fn system() -> (bool, u32) {
    (chrome::apps_use_dark_theme(), chrome::system_accent_rgb())
}
pub fn builtins() -> Vec<Value> {
    let mut all = commands::theme::builtins().to_vec();
    all.sort_by_key(|t| t["order"].as_i64().unwrap_or(100));
    all
}
pub fn id(t: &Value) -> &str {
    t["id"].as_str().unwrap_or_default()
}
pub fn title(t: &Value) -> &str {
    let v = &t["name"];
    v[L::code()]
        .as_str()
        .or_else(|| v["en"].as_str())
        .or_else(|| v["zh"].as_str())
        .or_else(|| v.as_str())
        .unwrap_or_else(|| id(t))
}
pub(super) fn mix(a: u32, b: u32, k: f32) -> u32 {
    let channel = |shift: u32| {
        let (x, y) = (((a >> shift) & 255) as f32, ((b >> shift) & 255) as f32);
        (x + (y - x) * k.clamp(0., 1.)).round() as u32
    };
    channel(16) << 16 | channel(8) << 8 | channel(0)
}
fn hex(v: &Value, base: u32) -> Option<u32> {
    let h = v.as_str()?.strip_prefix('#')?;
    let c = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        6 => Some(c),
        8 => Some(mix(base, c & 0xffffff, (c >> 24) as f32 / 255.)),
        _ => None,
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RailPosition {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
}
impl RailPosition {
    pub const fn is_horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HeaderPosition {
    #[default]
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainSection {
    Nearby,
    Files,
    Recent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridColumns {
    Auto,
    Fixed(u8),
}
impl Default for GridColumns {
    fn default() -> Self {
        Self::Fixed(2)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Density {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub rail: RailPosition,
    pub header: HeaderPosition,
    pub sections: [MainSection; 3],
    pub grid_columns: GridColumns,
    pub density: Density,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            rail: RailPosition::Left,
            header: HeaderPosition::Top,
            sections: [MainSection::Nearby, MainSection::Files, MainSection::Recent],
            grid_columns: GridColumns::default(),
            density: Density::Comfortable,
        }
    }
}
impl Layout {
    pub fn resolve(t: &Value) -> Self {
        let mut out = Self::default();
        let l = &t["layout"];
        if !l.is_object() {
            return out;
        }
        out.rail = match l["rail"].as_str() {
            Some("right") => RailPosition::Right,
            Some("top") => RailPosition::Top,
            Some("bottom") => RailPosition::Bottom,
            _ => RailPosition::Left,
        };
        out.header = match l["header"].as_str() {
            Some("bottom") => HeaderPosition::Bottom,
            _ => HeaderPosition::Top,
        };
        out.density = match l["density"].as_str() {
            Some("compact") => Density::Compact,
            Some("spacious") => Density::Spacious,
            _ => Density::Comfortable,
        };
        out.grid_columns = if l["gridColumns"].as_str() == Some("auto") {
            GridColumns::Auto
        } else if let Some(n) = l["gridColumns"].as_u64().filter(|n| (1..=4).contains(n)) {
            GridColumns::Fixed(n as u8)
        } else {
            GridColumns::default()
        };
        if let Some(arr) = l["sections"].as_array() {
            let mut ordered = Vec::with_capacity(3);
            for item in arr {
                let sec = match item.as_str() {
                    Some("nearby") => MainSection::Nearby,
                    Some("files") => MainSection::Files,
                    Some("recent") => MainSection::Recent,
                    _ => continue,
                };
                if !ordered.contains(&sec) {
                    ordered.push(sec);
                }
            }
            for sec in [MainSection::Nearby, MainSection::Files, MainSection::Recent] {
                if !ordered.contains(&sec) {
                    ordered.push(sec);
                }
            }
            out.sections = [ordered[0], ordered[1], ordered[2]];
        }
        out
    }
    pub fn header_y(self, height: f32) -> f32 {
        match self.header {
            HeaderPosition::Top => 0.,
            HeaderPosition::Bottom => (height - 40.).max(0.),
        }
    }
    pub fn vertical_insets(self, nav_bar_h: f32) -> (f32, f32) {
        let h = if self.rail.is_horizontal() {
            nav_bar_h.max(0.)
        } else {
            0.
        };
        match (self.header, self.rail) {
            (HeaderPosition::Top, RailPosition::Top) => (40. + h, 0.),
            (HeaderPosition::Top, RailPosition::Bottom) => (40., h),
            (HeaderPosition::Top, _) => (40., 0.),
            (HeaderPosition::Bottom, RailPosition::Top) => (h, 40.),
            (HeaderPosition::Bottom, RailPosition::Bottom) => (0., 40. + h),
            (HeaderPosition::Bottom, _) => (0., 40.),
        }
    }
    pub fn horizontal_bar_y(self, height: f32, nav_bar_h: f32) -> f32 {
        match (self.header, self.rail) {
            (HeaderPosition::Top, RailPosition::Top) => 40.,
            (HeaderPosition::Bottom, RailPosition::Top) => 0.,
            (HeaderPosition::Top, RailPosition::Bottom) => (height - nav_bar_h).max(0.),
            (HeaderPosition::Bottom, RailPosition::Bottom) => (height - 40. - nav_bar_h).max(0.),
            _ => 40.,
        }
    }
    pub fn side_rail_band(self, height: f32) -> (f32, f32) {
        let h = (height - 40.).max(1.);
        match self.header {
            HeaderPosition::Top => (40., h),
            HeaderPosition::Bottom => (0., h),
        }
    }
    pub fn grid_metrics(self) -> (f32, f32) {
        match self.density {
            Density::Compact => (128., 8.),
            Density::Comfortable => (144., 12.),
            Density::Spacious => (158., 14.),
        }
    }
    pub fn list_metrics(self) -> (f32, f32) {
        match self.density {
            Density::Compact => (52., 8.),
            Density::Comfortable => (60., 12.),
            Density::Spacious => (68., 14.),
        }
    }
    pub fn section_gap(self) -> f32 {
        match self.density {
            Density::Compact => 8.,
            Density::Comfortable => 12.,
            Density::Spacious => 16.,
        }
    }
    pub fn resolve_grid_columns(self, width: f32) -> usize {
        let (_, gap) = self.grid_metrics();
        let max_fit = ((width + gap) / 116.).floor().max(1.) as usize;
        match self.grid_columns {
            GridColumns::Auto => ((width + gap) / 140.).floor().clamp(1., 4.) as usize,
            GridColumns::Fixed(n) => (n.clamp(1, 4) as usize).min(max_fit).max(1),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Palette {
    style: material::Style,
    layout: Layout,
    failed: u32,
    declined: u32,
    asking: u32,
    sending: u32,
    mac: bool,
    framed: bool,
    frame: u32,
    line: [f32; 4],
    radius: f32,
    button_radius: f32,
    popup_radius: f32,
    accent: u32,
    iris: u32,
    on: u32,
    subtle: u32,
    bg: u32,
    panel: u32,
    card: u32,
    hover: u32,
    ink: u32,
    sub: u32,
    edge: u32,
    strong: u32,
    success: u32,
    error: u32,
    success_bg: u32,
    bubble: u32,
    highlight: u32,
    dialog: u32,
    /// Borderless cards, grey controls and raised segments. Themes that draw
    /// their own frames or control surfaces keep their outlines.
    soft: bool,
    fill: u32,
    thumb: u32,
    off: u32,
}
impl Palette {
    fn new(t: &Value, system: (bool,u32)) -> Self {
        Self::with_material(t,system,false)
    }
    fn with_material(t: &Value, (windows_dark, system): (bool, u32), enabled: bool) -> Self {
        let dark = match t["mode"].as_str() {
            Some("dark") => true,
            Some("light") => false,
            _ => windows_dark,
        };
        let tone = if dark { "dark" } else { "light" };
        let raw = |key: &str| {
            [&t[tone]["colors"][key], &t[tone][key], &t["colors"][key]]
                .into_iter()
                .find(|v| v.is_string())
                .unwrap_or(&Value::Null)
        };
        let choose = |light, night| if dark { night } else { light };
        let bg = hex(raw("MicaSolid"), 0).unwrap_or(choose(0xf5f5f7, 0x1c1c1e));
        let a = &t["accent"];
        let light = hex(&a["light"], bg)
            .or_else(|| hex(&a["dark"], bg))
            .unwrap_or(system);
        let orig = if dark {
            hex(&a["dark"], bg).unwrap_or_else(|| mix(light, 0xffffff, 0.45))
        } else {
            light
        };
        let accent = hex(raw("Accent"), bg).unwrap_or(orig);
        let ink = hex(raw("Text"), bg).unwrap_or(choose(0x1d1d1f, 0xf5f5f7));
        // Eyes glow in the bright form of the accent, which light themes keep
        // for their dark half.
        let iris = if dark { accent } else {
            [&t["dark"]["colors"]["Accent"], &t["dark"]["Accent"], &a["dark"]]
                .into_iter()
                .find_map(|v| hex(v, bg))
                .unwrap_or_else(|| mix(accent, 0xffffff, 0.45))
        };
        let color = |key: &str, fallback: u32| {
            let v = raw(key);
            if let Some(s) = v.as_str().and_then(|s| s.strip_prefix('@')) {
                let (token, amount) = s.split_once(':').unwrap_or((s, "1"));
                let c = match token {
                    "Accent" => accent,
                    "Text" => ink,
                    "MicaSolid" => bg,
                    _ => return fallback,
                };
                return mix(
                    bg,
                    c,
                    amount
                        .parse::<f32>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .unwrap_or(1.),
                );
            }
            hex(v, bg).unwrap_or(fallback)
        };
        let fg = hex(&a[if dark { "darkOn" } else { "lightOn" }], bg).unwrap_or_else(|| {
            choose(
                0xffffff,
                mix(if a["system"] == true { system } else { accent }, 0, 0.75),
            )
        });
        let card = color("Card", mix(bg, 0xffffff, if dark { 0.07 } else { 1. }));
        let colourful = t["colourful"] == true;
        let text3 = color("Text3", choose(0x6e6e73, 0x98989d));
        let error = color("Error", choose(0xd70015, 0xff7a72));
        let framed = t["framedCards"].as_bool().unwrap_or(t["base"] == "framed");
        let mut line = [1.; 4];
        if let Some(v) = t["metrics"]["skinCardBorder"].as_str() {
            let mut parts = v
                .split(',')
                .filter_map(|p| p.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite());
            if let Some(first) = parts.next() {
                line.fill(first.clamp(0., 8.));
                for (slot, value) in line.iter_mut().skip(1).zip(parts) {
                    *slot = value.clamp(0., 8.);
                }
            }
        }
        let radius = |key: &str, default: f64| {
            t["geometry"][key]
                .as_f64()
                .unwrap_or(default)
                .clamp(0., 48.) as f32
        };
        let mac = t["chrome"]["titleBar"] == "macos";
        let soft = !framed && (mac || !raw("DialogSurface").is_string());
        let dialog = color("DialogSurface", choose(0xffffff, 0x2c2c2e));
        let subtle = color(
            "AccentSubtle",
            mix(card, accent, if dark { 0.16 } else { 0.11 }),
        );
        Self {
            soft,
            fill: if soft { mix(card, ink, if dark { 0.12 } else { 0.1 }) } else { dialog },
            thumb: if !soft { subtle } else if dark { mix(card, ink, 0.28) } else { 0xffffff },
            off: if soft { mix(card, ink, 0.24) } else { card },
            style: material::Style::resolve(t, dark, enabled),
            layout: Layout::resolve(t),
            mac,
            framed,
            line,
            frame: color("Frame", color("BorderStrong", ink)),
            radius: radius("cardRadius", 14.),
            button_radius: radius("buttonRadius", 9.),
            popup_radius: radius("popupRadius", 12.),
            failed: color("Failed", if colourful { error } else { text3 }),
            declined: color(
                "Declined",
                if colourful {
                    choose(0x9d5d00, 0xfce100)
                } else {
                    text3
                },
            ),
            asking: color("Asking", accent),
            sending: color("Sending", accent),
            accent,
            iris,
            on: color("OnAccent", fg),
            bg,
            ink,
            card,
            panel: color("RadarBg", mix(bg, 0xffffff, if dark { 0.032 } else { 0.5 })),
            hover: color(
                "CardHover",
                mix(bg, 0xffffff, if dark { 0.11 } else { 0.96 }),
            ),
            dialog,
            subtle,
            sub: color("Text2", choose(0x636366, 0xaeaeb2)),
            edge: color(
                "Border",
                mix(bg, choose(0, 0xffffff), if dark { 0.16 } else { 0.09 }),
            ),
            strong: color("BorderStrong", choose(0xc7c7cc, 0x545458)),
            success: color("Success", choose(0x1f7f36, 0x30d158)),
            error,
            success_bg: color("SuccessBg", choose(0xdff6dd, 0x0f3214)),
            bubble: color("BubbleFrame", mix(bg, accent, 0.76)),
            highlight: color("Highlight", mix(bg, accent, 0.11)),
        }
    }
    fn map(self, key: u32) -> u32 {
        match key {
            BG => self.bg,
            PANEL => self.panel,
            CARD => self.card,
            INK => self.ink,
            SUB => self.sub,
            EDGE => self.edge,
            TEAL => self.accent,
            TINT => self.subtle,
            ON_ACCENT => self.on,
            GREEN => self.success,
            RED => self.error,
            0xdff6dd => self.success_bg,
            0x45958f => self.bubble,
            0xffffff => self.hover,
            DIALOG => self.dialog,
            FILL => self.fill,
            THUMB => self.thumb,
            OFF => self.off,
            PICKED => if self.soft { self.ink } else { self.accent },
            FRAME => self.frame,
            FAILED => self.failed,
            DECLINED => self.declined,
            ASKING => self.asking,
            SENDING => self.sending,
            0xd1d1d1 | 0xd6d6d6 | 0xcecece => self.strong,
            0xe0eceb | 0xdbe7e8 => self.highlight,
            _ => key,
        }
    }
}
// GPUI uses a single UI thread. Resolve once per settings/system transition;
// all windows (including text editors and modal dialogs) share this palette.
thread_local! {static CURRENT:Cell<Option<Palette>>=const{Cell::new(None)};}
pub fn changed(prev: &live::Snapshot, s: &live::Snapshot) -> bool {
    prev.accent != s.accent || prev.color_mode!=s.color_mode || prev.ui_font != s.ui_font
        || prev.system != s.system
        || prev.materials != s.materials
        || !std::sync::Arc::ptr_eq(&prev.themes, &s.themes)
}
fn selected(s: &live::Snapshot) -> &Value {
    s.themes
        .iter()
        .find(|t| id(t).eq_ignore_ascii_case(&s.accent))
        .unwrap_or(&Value::Null)
}
fn appearance(s:&live::Snapshot)->(bool,u32){
    // Palette::with_material still honors a fixed-tone theme's own mode.
    let dark=match s.color_mode.as_str(){
        "light"=>false,
        "dark"=>true,
        _=>s.system.0,
    };
    (dark,s.system.1)
}
/// WCAG contrast of the pairs people read most, light and dark.
pub fn contrast(t: &Value) -> Value {
    let light = |c: u32| {
        let part = |shift: u32| {
            let v = ((c >> shift) & 255) as f32 / 255.;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
    };
    let ratio = |a: u32, b: u32| {
        let (a, b) = (light(a), light(b));
        let v = (a.max(b) + 0.05) / (a.min(b) + 0.05);
        (f64::from(v) * 100.).round() / 100.
    };
    let mut out = json!({});
    for (tone, dark) in [("light", false), ("dark", true)] {
        let p = Palette::new(t, (dark, 0x0067c0));
        out[tone] = json!({
            "Text on Card":ratio(p.ink,p.card), "Text on MicaSolid":ratio(p.ink,p.bg),
            "Text2 on Card":ratio(p.sub,p.card), "Text2 on RadarBg":ratio(p.sub,p.panel),
            "OnAccent on Accent":ratio(p.on,p.accent), "Accent on Card":ratio(p.accent,p.card),
            "Accent on AccentSubtle":ratio(p.accent,p.subtle), "Error on Card":ratio(p.error,p.card),
        });
    }
    out["readable_from"] = json!(4.5);
    out
}
pub fn native(s: &live::Snapshot) -> windrop_win_shell::contract::NativeThemeTokens {
    use windrop_win_shell::contract::{NativeThemeTokens as Tokens, RgbaColor};
    let t = selected(s);
    let p = Palette::with_material(t, appearance(s), s.materials);
    let dark = p.style.dark;
    let mut v = if p.mac {
        Tokens::macos(dark)
    } else if p.framed {
        Tokens::ink_manga()
    } else {
        Tokens::fluent(dark)
    };
    let c = |key: u32| RgbaColor::from_argb(0xff000000 | key);
    let tone = if dark { "dark" } else { "light" };
    let col = |k: &str, def: u32| {
        [&t[tone]["colors"][k], &t[tone][k], &t["colors"][k]]
            .into_iter()
            .find_map(|value| hex(value, p.bg))
            .unwrap_or(def)
    };
    p.style.apply(&mut v);
    v.theme_id = id(t).into();
    v.dark = dark;
    v.use_cat_mark = t["brandMark"].as_str().map_or(p.framed, |k| k == "cat");
    v.skin_step = t["skinStep"].as_bool().unwrap_or(p.framed);
    v.shadow_scale = t["shadowScale"].as_f64().unwrap_or(v.shadow_scale);
    v.framed_cards = p.framed;
    v.window = c(col("Window", p.bg));
    v.mica_solid = c(p.bg);
    v.dialog_surface = c(p.dialog);
    v.card = c(p.card);
    v.card_hover = c(p.hover);
    v.text = c(p.ink);
    v.text_2 = c(p.sub);
    v.border = c(p.edge);
    v.border_strong = c(p.strong);
    v.accent = c(p.accent);
    v.on_accent = c(p.on);
    v.accent_subtle = c(p.subtle);
    v.success = c(p.success);
    v.error = c(p.error);
    v.sending = c(p.sending);
    v.asking = c(p.asking);
    v.declined = c(p.declined);
    v.frame = c(if p.framed { p.frame } else { p.edge });
    v.float_pill_bg = c(col("FloatPillBg", if p.framed { p.bg } else { p.dialog }));
    v.float_card_bg = c(col("FloatCardBg", col("Window", p.bg)));
    v.card_radius = p.radius;
    v.button_radius = p.button_radius;
    if t["geometry"]["popupRadius"].as_f64().is_some() {
        v.popup_radius = p.popup_radius;
    }
    v
}
pub fn activate(s: &live::Snapshot) -> bool {
    let t = selected(s);
    let next = Some(Palette::with_material(t, appearance(s), s.materials));
    let dark = next.is_some_and(|p| p.style.dark);
    let font_changed = super::fonts::activate(&s.ui_font);
    let palette_changed = CURRENT.replace(next) != next;
    // `@Token` colours read the palette above, so the order matters.
    let parts_changed = parts::activate(t, dark);
    super::fonts::request(parts::font());
    palette_changed || font_changed || parts_changed
}
pub fn style() -> material::Style {
    CURRENT.get().map(|p| p.style).unwrap_or_default()
}
pub fn raw(key: u32) -> u32 {
    CURRENT.get().map_or_else(
        || match key {
            FAILED | DECLINED => SUB,
            ASKING | SENDING => TEAL,
            FRAME | PICKED => INK,
            FILL | OFF => EDGE,
            THUMB | DIALOG => CARD,
            _ => key,
        },
        |p| p.map(key),
    )
}
pub fn rgb(key: u32) -> Rgba {
    gpui::rgb(raw(key))
}
fn luminance(c: u32) -> f32 {
    [(16, 0.2126), (8, 0.7152), (0, 0.0722)].into_iter().map(|(shift, share)| {
        let v = ((c >> shift) & 255) as f32 / 255.;
        share * if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    }).sum()
}
/// Brighten an eye colour until the pupil stands out. A grey accent has no
/// colour to keep, so those eyes are white.
fn glow(mut c: u32, pupil: u32) -> u32 {
    let channels = |c: u32| [(c >> 16) & 255, (c >> 8) & 255, c & 255];
    let [r, g, b] = channels(c);
    if r.max(g).max(b) - r.min(g).min(b) < 12 {
        return 0xffffff;
    }
    for _ in 0..80 {
        if (luminance(c) + 0.05) / (luminance(pupil) + 0.05) >= 5. {
            break;
        }
        c = if channels(c).into_iter().all(|v| v < 250) {
            channels(c).into_iter().fold(0, |all, v| all << 8 | ((v as f32 * 1.06).ceil() as u32).min(255))
        } else {
            mix(c, 0xffffff, 0.04)
        };
    }
    c
}
/// Iris and pupil of the wordmark's eyes, and the resting half-width of the
/// pupil: light letters around it need a wider one.
pub fn eyes(trouble: bool) -> (u32, u32, f32) {
    let ink = raw(INK);
    let light = luminance(ink) > 0.4;
    let pupil = if light { 0x0b0a12 } else { ink };
    let iris = if trouble { raw(RED) } else { CURRENT.get().map_or(0x2dd4bf, |p| p.iris) };
    (glow(iris, pupil), pupil, if light { 15. } else { 10. })
}
#[cfg(test)]
#[::core::prelude::v1::test]
fn eyes_stay_readable_in_every_colour() {
    let ratio = |a: u32, b: u32| (luminance(a) + 0.05) / (luminance(b) + 0.05);
    for iris in [0x2dd4bf, 0x4cc2ff, 0x0a84ff, 0xe5383b, 0x000080, 0xc42b1c, 0x111111, 0x7f7f7f] {
        for pupil in [0x0b0a12, 0x1c1b2e, 0x1b1f3b] {
            assert!(ratio(glow(iris, pupil), pupil) >= 5., "{iris:06x} on {pupil:06x}");
        }
    }
    assert_eq!(glow(0x2dd4bf, 0x0b0a12), 0x2dd4bf);
    assert_eq!(glow(0x111111, 0x0b0a12), 0xffffff);
}
pub fn soft() -> bool {
    CURRENT.get().is_none_or(|p| p.soft)
}
/// Outline of a list card: none where the surface itself is enough.
pub fn hairline() -> Rgba {
    let mut c = rgb(EDGE);
    if soft() { c.a = 0.; }
    c
}
pub fn mac() -> bool {
    CURRENT.get().is_some_and(|p| p.mac)
}
pub fn layout() -> Layout {
    CURRENT.get().map(|p| p.layout).unwrap_or_default()
}
pub fn popup_radius() -> f32 {
    CURRENT.get().map_or(12., |p| p.popup_radius)
}
pub fn button_radius() -> f32 {
    CURRENT.get().map_or(9., |p| p.button_radius)
}
// Scope a draft to one render. Other windows keep the saved radius.
thread_local! { static RADIUS:Cell<Option<u8>>=const{Cell::new(None)}; }
pub struct RadiusScope(Option<u8>);
impl Drop for RadiusScope {
    fn drop(&mut self){RADIUS.set(self.0);}
}
pub fn radius_scope(value:Option<u8>)->RadiusScope{RadiusScope(RADIUS.replace(value))}
pub fn user_radius()->Option<f32>{RADIUS.get().map(|v|f32::from(v.min(20)))}
pub fn default_radius()->f32{CURRENT.get().map_or(14.,|p|p.radius)}
pub fn card_radius(default:f32)->f32{RADIUS.get().map_or(default,|v|f32::from(v.min(20)))}
pub fn card(d: Div) -> Div {
    let Some(p) = CURRENT.get() else { return d };
    d.rounded(px(card_radius(p.radius))).when(p.framed, |s| {
        s.border_color(gpui::rgb(p.frame))
            .border_l(px(p.line[0]))
            .border_t(px(p.line[1]))
            .border_r(px(p.line[2]))
            .border_b(px(p.line[3]))
    })
}
fn text_width(t: &str, size: f32) -> f32 {
    let size = size * parts::text_scale() * super::fonts::arabic_scale(t);
    t.chars()
        .map(|c| if (c as u32) >= 0x2E80 { size } else { 0.55 * size })
        .sum()
}
fn swatch(t: &Value, sys: (bool, u32)) -> Div {
    let v = &t["swatch"];
    let palette = Palette::new(t, sys);
    let base = hex(v, palette.bg)
        .or_else(|| hex(&v[if sys.0 { "dark" } else { "light" }], palette.bg))
        .unwrap_or(palette.accent);
    let dot = div()
        .size(px(18.))
        .rounded_full()
        .overflow_hidden()
        .bg(gpui::rgb(base));
    if let Some(stops) = v["stops"].as_array() {
        if v["type"] == "bands" {
            // In GPUI overflow_hidden clips to a rectangle, not the corner
            // radius. Clip a complete round quad to each vertical band instead.
            let mut start = 0.;
            let mut bands = Vec::new();
            for stop in stops {
                let end = (stop["end"].as_f64().unwrap_or(1.) as f32).clamp(start, 1.);
                if end > start {
                    bands.push((start, end, hex(&stop["color"], base).unwrap_or(base)))
                }
                start = end;
            }
            if start < 1. {
                bands.push((start, 1., base));
            }
            return div().size(px(18.)).child(
                canvas(
                    |_, _, _| (),
                    move |b, _, window, _| {
                        let dpi = window.scale_factor();
                        let edge = |t: f32| {
                            px(
                                ((f32::from(b.left()) + f32::from(b.size.width) * t) * dpi).round()
                                    / dpi,
                            )
                        };
                        for (lo, hi, color) in bands {
                            let (x, right) = (edge(lo), edge(hi));
                            let mask = ContentMask {
                                bounds: Bounds::new(
                                    point(x, b.top()),
                                    size(right - x, b.size.height),
                                ),
                            };
                            window.with_content_mask(Some(mask), |w| {
                                w.paint_quad(
                                    fill(b, gpui::rgb(color)).corner_radii(b.size.width * 0.5),
                                );
                            });
                        }
                    },
                )
                .size_full(),
            );
        } else if !stops.is_empty() {
            // A GPUI linear_gradient has only two stops. Generate a local vector
            // disc from numeric channels, never concatenate supplied XML.
            let coord = |key: &str, i: usize, default: f64| {
                v[key][i].as_f64().unwrap_or(default).clamp(0., 1.)
            };
            let mut svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="72" height="72" viewBox="0 0 18 18"><defs><linearGradient id="g" x1="{}" y1="{}" x2="{}" y2="{}">"#,
                coord("start", 0, 0.),
                coord("start", 1, 0.),
                coord("end", 0, 1.),
                coord("end", 1, 1.)
            );
            for stop in stops.iter().take(128) {
                let offset = stop["offset"].as_f64().unwrap_or_default().clamp(0., 1.);
                // GPUI 0.2.2 SVG ImageDecoder hands RGBA to the BGRA atlas
                // without the channel swap used by its PNG path.
                let color = hex(&stop["color"], base).unwrap_or(base).swap_bytes() >> 8;
                svg.push_str(&format!(
                    r##"<stop offset="{offset}" stop-color="#{color:06x}"/>"##
                ));
            }
            svg.push_str(
                r#"</linearGradient></defs><circle cx="9" cy="9" r="9" fill="url(#g)"/></svg>"#,
            );
            return div().size(px(18.)).child(
                img(std::sync::Arc::new(Image::from_bytes(
                    ImageFormat::Svg,
                    svg.into_bytes(),
                )))
                .size_full(),
            );
        }
    }
    dot
}
impl Ui {
    pub fn theme_controls(&self, cx: &mut Context<Self>) -> (Div,f32) {
        let selected = self
            .state
            .themes
            .iter()
            .find(|t| id(t).eq_ignore_ascii_case(&self.accent));
        let choice = selected.map_or("", id);
        let custom = selected.is_some_and(|v| v["_custom"] == true);

        let import_label = L::t("set.themeImport");
        let import_w = text_width(&import_label, 12.) + 16.;
        let import_x = 520. - import_w;
        let remove_label = if custom {
            Some(L::t("set.themeRemove"))
        } else {
            None
        };
        let remove_w = remove_label
            .as_deref()
            .map_or(0., |t| text_width(t, 12.) + 16.);
        let remove_x = import_x - 6. - remove_w;
        let hint_w = (if custom { remove_x } else { import_x }) - 6. - 31.;
        let system_label = L::t("set.accent.system");
        let system_w = text_width(&system_label, 12.) + 14.;
        let mut x=32.;
        let mut y=52.;
        let mut dots=div();
        let mut cards=div();
        // Measure the actual swatches rather than guessing at ten per row.

                for (i, t) in self.state.themes.iter().enumerate() {
            let key = id(t).to_owned();
            let active = key == choice;
            let width = if key.is_empty() { system_w } else { 26. };
            if x + width > 520. {
                y += 32.;
                x = 32.;
            }
            let control = if key.is_empty() {
                at(x, y, width, 26.)
                    .rounded(px(6.))
                    .when(active, |s| s.bg(rgb(TINT)))
                    .child(center(
                        width / 2.,
                        13.,
                        width,
                        system_label.clone(),
                        12.,
                        if active { TEAL } else { SUB },
                    ))
            } else {
                at(x, y, width, 26.)
                    .rounded_full()
                    .when(active, |s| s.border_2().border_color(rgb(INK)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(swatch(t, appearance(&self.state)))
            };
            x += width
                + if key == "colourful" {
                    10.
                } else if key.is_empty() {
                    4.
                } else {
                    6.
                };
            let spoken = if key.is_empty() { system_label.clone() } else { title(t).to_owned() };
            dots = dots.child(click(control, 18000 + i, cx, move |s, _, _| {
                s.accent = key.clone()
            }).aria_label(format!("{} · {}", L::t("set.accent"), spoken))
              .aria_toggled(if active { Toggled::True } else { Toggled::False }));
        }
        let dy=y-52.;
        let h=124.+dy;
        cards=cards.child(at(0.,0.,forms::WIDTH,h)
             .drag_over::<ExternalPaths>(|style,drop,_,_| {
                 let paths=Ui::paths(drop);
                 if paths.len()==1 && [".windroptheme",".windroptheme.json"].iter().any(|ext|paths[0].to_ascii_lowercase().ends_with(ext)){
                     style.bg(rgb(TINT))
                 }else{style}
             })).child(forms::rule(32.,0.)).child(dots)
            .child(strong(txt(32., 20., 188., L::t("set.accent"), 13., INK)))
            .child(txt(220., 20., 180., selected.map(title).unwrap_or_default().to_owned(), 12., SUB).justify_end())
            .child(txt(32., 40., 490., L::t("set.accentHint"), 12., SUB))
            .child(click(
                txt(410., 20., 110., L::t("set.themeFolder"), 12., TEAL).justify_end(),
                17002,
                cx,
                |s, _, cx| s.perform("open_themes", Value::Null, cx),
            ))
            .child(txt(
                31.,
                100. + dy,
                hint_w,
                L::t("set.themeDropHint"),
                11.,
                SUB,
            ))
            .child(click(
                button(import_x, 86. + dy, import_w, 28., import_label, false),
                17001,
                cx,
                |s, _, cx| s.perform("import_theme_dialog", Value::Null, cx),
            ));
        if let Some(remove_label) = remove_label {
            let key = choice.to_owned();
            let caption = title(selected.unwrap()).to_string();
            cards = cards.child(click(
                button(remove_x, 86. + dy, remove_w, 28., remove_label, false),
                17003,
                cx,
                move |_s, w, cx| {
                    let payload = json!({"id": key});
                    confirm::open(
                        cx,
                        w,
                        L::f("set.themeRemoveAsk", &[&caption]),
                        L::t("set.themeRemove"),
                        move |s, cx| s.perform("remove_custom_theme", payload, cx),
                    );
                },
            ));
        }
        self.art_controls(cards, h, selected, cx)
    }
    /// Pictures, icons and font of the current theme, each replaceable alone.
    fn art_controls(&self, mut d: Div, top: f32, theme: Option<&Value>, cx: &mut Context<Self>) -> (Div, f32) {
        let none = Value::Null;
        let theme = theme.unwrap_or(&none);
        let open = self.prefs.art_open;
        let label = L::t("set.art");
        let w = text_width(&label, 12.) + 40.;
        d = d.child(click(
            button(32., top, w, 28., "", false)
                .child(txt(12., 13., w - 34., label, 12., INK))
                .child(icon(w - 15., 13., if open { "\u{e70e}" } else { "\u{e70d}" }, 9., SUB)),
            17010, cx, |s, _, _| s.prefs.art_open = !s.prefs.art_open,
        ));
        if theme["_custom"] == true {
            let label = L::t("set.artExport");
            let w = text_width(&label, 12.) + 16.;
            d = d.child(click(button(520. - w, top, w, 28., label, false), 17011, cx,
                |s, _, cx| s.perform("theme_export", json!({"theme":s.accent}), cx)));
        }
        if !open { return (d, top + 40.); }
        let mut y = top + 48.;
        d = d.child(txt(32., y, 488., L::t("set.artHint"), 11., SUB));
        y += 18.;
        let reset = L::t("set.artReset");
        let reset_w = text_width(&reset, 11.) + 8.;
        let slots: [(&'static str, &str, &[&str]); 9] = [
            ("windowBackground", "art.window", &["art", "windowBackground"]),
            ("radarBackground", "art.radar", &["art", "radarBackground"]),
            ("hub:idle", "art.hubIdle", &["art", "hub", "idle"]),
            ("hub:empty", "art.hubEmpty", &["art", "hub", "empty"]),
            ("hub:transferring", "art.hubBusy", &["art", "hub", "transferring"]),
            ("hub:done", "art.hubDone", &["art", "hub", "done"]),
            ("avatarFrame", "art.avatar", &["art", "avatarFrame"]),
            ("brandMark", "art.brand", &["art", "brandMark"]),
            ("font", "art.font", &["text", "font"]),
        ];
        for (i, (slot, name, path)) in slots.into_iter().enumerate() {
            let set = path.iter().fold(theme, |v, k| &v[*k]) != &Value::Null;
            let (x, top) = (32. + (i % 2) as f32 * 248., y + (i / 2) as f32 * 36.);
            let room = if set { 240. - reset_w - 8. } else { 240. };
            d = d.child(click(
                at(x, top, room, 30.).shape(Part::Chip, 6.).bg(rgb(if set { TINT } else { BG }))
                    .child(icon(16., 15., if set { "\u{e73e}" } else { "\u{e710}" }, 10., if set { TEAL } else { SUB }))
                    .child(txt(32., 15., room - 38., L::t(name), 12., INK)),
                17020 + i, cx, move |_, w, cx| Self::pick_art(slot, w, cx),
            ));
            if set {
                d = d.child(click(txt(x + 240. - reset_w, top + 15., reset_w, reset.clone(), 11., TEAL), 17040 + i, cx,
                    move |s, _, cx| s.perform("theme_asset", json!({"slot":slot,"path":null,"theme":s.accent}), cx)));
            }
        }
        y += 5. * 36. + 12.;
        d = d.child(txt(32., y, 488., L::t("set.artIcons"), 11., SUB));
        y += 16.;
        let used = |c: char| [&theme["icons"], &theme["art"]["devices"]].into_iter()
            .filter_map(Value::as_object).flatten().any(|(k, _)| parts::glyph(k) == Some(c));
        for (i, (name, c)) in parts::ICONS.iter().enumerate() {
            let set = used(*c);
            let (x, top) = (32. + (i % 15) as f32 * 32.5, y + (i / 15) as f32 * 32.);
            let slot = format!("icon:{name}");
            d = d.child(click(
                at(x, top, 28., 28.).shape(Part::Chip, 6.).bg(rgb(if set { TINT } else { BG }))
                    .child(icon(14., 14., parts::glyph_text(i), 14., if set { TEAL } else { INK })),
                17060 + i, cx, move |s, w, cx| if set {
                    s.perform("theme_asset", json!({"slot":slot,"path":null,"theme":s.accent}), cx)
                } else {
                    Self::pick_art(&slot, w, cx)
                },
            ));
        }
        y += parts::ICONS.len().div_ceil(15) as f32 * 32. + 8.;
        (d, y)
    }
    fn pick_art(slot: &str, w: &mut Window, cx: &mut Context<Self>) {
        let types: &[&str] = if slot == "font" { &["ttf", "otf"] } else { &["png", "jpg", "jpeg", "webp", "gif"] };
        let slot = slot.to_owned();
        pick_path(w, cx, rfd::AsyncFileDialog::new().add_filter("windrop", types), false, move |s, path, cx| {
            s.perform("theme_asset", json!({"slot":slot,"path":path.to_string_lossy(),"theme":s.accent}), cx)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{builtins, id, json, mix, Palette, BG, EDGE, ON_ACCENT, TEAL};
    #[test]
    fn floating_panel_follows_all_builtin_palettes() {
        let mut s = crate::live::Snapshot {
            themes: std::sync::Arc::new(builtins()),
            ..Default::default()
        };
        for dark in [false, true] {
            s.system = (dark, 0x4183f5);
            for t in s.themes.iter() {
                s.accent = id(t).to_string();
                let p = Palette::new(t, s.system);
                let v = super::native(&s);
                assert_eq!(
                    v.accent,
                    windrop_win_shell::contract::RgbaColor::from_argb(0xff000000 | p.accent)
                );
                assert_eq!(v.use_cat_mark, matches!(s.accent.as_str(), "ink" | "comic"));
                assert_eq!(v.theme_id, s.accent);
                if !dark && matches!(id(t), "teal" | "ink" | "comic" | "macos") {
                    if let Some(dir) = std::env::var_os("WINDROP_PILL_QA") {
                        let bytes =
                            windrop_win_shell::host::snapshot("drag-float-offline-default", v)
                                .unwrap();
                        std::fs::write(
                            std::path::Path::new(&dir).join(format!("pill-{}.png", id(t))),
                            bytes,
                        )
                        .unwrap();
                    }
                }
            }
        }
    }
    #[test]
    fn explicit_color_mode_and_windows_changes(){
        let mut s=crate::live::Snapshot::default();
        for dark in [true,false]{
            s.system=(dark,0x778899);
            for (mode,expected) in [("dark",true),("light",false),("system",dark),("",dark)]{
                s.color_mode=mode.into();
                assert_eq!(super::native(&s).dark,expected);
                assert_eq!(super::appearance(&s).1,0x778899);
            }
        }
    }
    #[test]
    fn mode_system_and_palette() {
        let find = |key: &str| builtins().into_iter().find(|v| id(v) == key).unwrap();
        let light = (false, 0x113355);
        let dark = (true, 0x113355);
        assert_eq!(Palette::new(&find(""), light).map(TEAL), 0x113355);
        let rose = Palette::new(&find("rose"), dark);
        assert_eq!(rose.map(TEAL), 0xfb7185);
        assert_eq!(rose.map(ON_ACCENT), 0x2e050e);
        let ink = Palette::new(&find("ink"), dark);
        assert_eq!(ink.map(BG), 0xffffff);
        assert_eq!(ink.map(TEAL), 0x111111);
        let overrides = json!({"mode":"dark","colors":{"Text":"#FFFFFF","Accent":"#112233"},
            "dark":{"colors":{"Accent":"#123ABC","Border":"@Text:0.18"}}});
        let p = Palette::new(&overrides, light);
        assert_eq!(p.map(TEAL), 0x123abc);
        assert_eq!(p.map(EDGE), mix(0x1c1c1e, 0xffffff, 0.18));
        assert_eq!(
            builtins().iter().map(id).collect::<Vec<_>>(),
            [
                "colourful",
                "",
                "blue",
                "indigo",
                "teal",
                "rose",
                "ink",
                "comic",
                "macos"
            ]
        );
    }
    #[test]
    fn layout_resolution_and_geometry_helpers() {
        use super::{Density, GridColumns, HeaderPosition, Layout, MainSection, RailPosition};
        assert_eq!(Layout::resolve(&json!({})), Layout::default());
        let l = Layout::resolve(&json!({
            "layout": {
                "rail": "top",
                "header": "bottom",
                "sections": ["files"],
                "gridColumns": "auto",
                "density": "compact"
            }
        }));
        assert_eq!(l.rail, RailPosition::Top);
        assert_eq!(l.header, HeaderPosition::Bottom);
        assert_eq!(
            l.sections,
            [MainSection::Files, MainSection::Nearby, MainSection::Recent]
        );
        assert_eq!(l.grid_columns, GridColumns::Auto);
        assert_eq!(l.density, Density::Compact);
        assert_eq!(l.header_y(700.), 660.);
        assert_eq!(l.vertical_insets(44.), (44., 40.));
        assert_eq!(l.horizontal_bar_y(700., 44.), 0.);
        assert_eq!(l.resolve_grid_columns(396.), 2);
        assert_eq!(l.resolve_grid_columns(560.), 4);

        let bottom_both = Layout::resolve(&json!({
            "layout": {"rail": "bottom", "header": "bottom", "gridColumns": 4}
        }));
        assert_eq!(bottom_both.vertical_insets(44.), (0., 84.));
        assert_eq!(bottom_both.horizontal_bar_y(700., 44.), 616.);
        // Fixed(4) clamps safely on a narrow 396px column, expands on a wide panel.
        assert_eq!(bottom_both.resolve_grid_columns(396.), 3);
        assert_eq!(bottom_both.resolve_grid_columns(620.), 4);
    }
}
