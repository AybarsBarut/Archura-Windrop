// SPDX-License-Identifier: GPL-2.0-only
//! Everything a theme can replace beyond colours: shapes, art, icons, radar,
//! type and motion. A field that cannot be read is skipped on its own, and a
//! theme without these sections takes exactly the built-in drawing path.
use super::*;
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::Arc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Part {
    Card,
    Plate,
    Button,
    Input,
    Popup,
    Toggle,
    Thumb,
    Chip,
    Progress,
    Avatar,
    Hub,
    Dot,
}
pub const PARTS: [(Part, &str); 12] = [
    (Part::Card, "card"),
    (Part::Plate, "plate"),
    (Part::Button, "button"),
    (Part::Input, "input"),
    (Part::Popup, "popup"),
    (Part::Toggle, "toggle"),
    (Part::Thumb, "thumb"),
    (Part::Chip, "chip"),
    (Part::Progress, "progress"),
    (Part::Avatar, "avatar"),
    (Part::Hub, "hub"),
    (Part::Dot, "dot"),
];
impl Part {
    // These carry an outline of their own, so `shape.all` may recolour it.
    fn outlined(self) -> bool {
        matches!(
            self,
            Self::Card
                | Self::Button
                | Self::Input
                | Self::Popup
                | Self::Toggle
                | Self::Avatar
                | Self::Hub
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drop {
    x: f32,
    y: f32,
    blur: f32,
    spread: f32,
    color: u32,
    alpha: f32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shape {
    radius: Option<f32>,
    /// Side of one stair in a pixel corner. Zero keeps the round corner.
    step: f32,
    steps: u8,
    border: Option<[f32; 4]>,
    line: Option<u32>,
    fill: Option<u32>,
    drop: Option<Drop>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Outline {
    #[default]
    Circle,
    Square,
    Diamond,
    Hexagon,
    Octagon,
}
impl Outline {
    /// Distance to the edge at `angle`, for a polygon inscribed in radius 1.
    pub fn reach(self, angle: f32) -> f32 {
        let (sides, turn) = match self {
            Self::Circle => return 1.,
            Self::Square => (4., TAU / 8.),
            Self::Diamond => (4., 0.),
            Self::Hexagon => (6., TAU / 12.),
            Self::Octagon => (8., TAU / 16.),
        };
        let sector = TAU / sides;
        let half = sector * 0.5;
        half.cos() / ((angle - turn).rem_euclid(sector) - half).cos()
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Line {
    #[default]
    Solid,
    Dashed,
    Dotted,
    Pixel,
    None,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radar {
    pub outline: Outline,
    pub line: Line,
    pub count: usize,
    pub width: f32,
    pub alpha: f32,
    pub color: Option<u32>,
    pub fill: Option<u32>,
    pub fill_alpha: f32,
    pub pulse: bool,
    pub hub_size: f32,
    pub hub_disc: bool,
}
impl Default for Radar {
    fn default() -> Self {
        Self {
            outline: Outline::Circle,
            line: Line::Solid,
            count: 2,
            width: 1.,
            alpha: 0.85,
            color: None,
            fill: None,
            fill_alpha: 0.2,
            pulse: true,
            hub_size: 40.,
            hub_disc: true,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub off: bool,
    pub speed: f32,
    pub pulse: f32,
    pub steps: u8,
}
impl Default for Motion {
    fn default() -> Self {
        Self { off: false, speed: 1., pulse: 1., steps: 0 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Fit {
    #[default]
    Cover,
    Contain,
    Stretch,
    Tile,
}
#[derive(Clone)]
pub struct Art {
    image: Arc<RenderImage>,
    /// Size of the drawing in its own pixels, set for hard-edged pixel art.
    grid: Option<(u32, u32)>,
    size: (u32, u32),
    fit: Fit,
    opacity: f32,
}

struct Store {
    shapes: [Option<Shape>; PARTS.len()],
    radar: Radar,
    motion: Motion,
    text: f32,
    frame: u32,
    theme: Value,
    source: Option<(String, Option<std::time::SystemTime>, u64)>,
    files: HashMap<String, Vec<u8>>,
    icons: HashMap<char, Value>,
    icon_scale: f32,
    images: HashMap<(String, u32), Option<Art>>,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            shapes: [None; PARTS.len()],
            radar: Radar::default(),
            motion: Motion::default(),
            text: 1.,
            frame: 0,
            theme: Value::Null,
            source: None,
            files: HashMap::new(),
            icons: HashMap::new(),
            icon_scale: 1.,
            images: HashMap::new(),
        }
    }
}
// GPUI draws every window on one thread, which also owns the active palette.
thread_local! { static STORE: RefCell<Store> = RefCell::new(Store::default()); }

fn number(v: &Value, low: f32, high: f32) -> Option<f32> {
    v.as_f64()
        .map(|n| n as f32)
        .filter(|n| n.is_finite())
        .map(|n| n.clamp(low, high))
}
/// `#RRGGBB`, `#AARRGGBB`, `@Token` or `@Token:0.4` (mixed over the background).
fn paint(v: &Value) -> Option<(u32, f32)> {
    let s = v.as_str()?.trim();
    if let Some(name) = s.strip_prefix('@') {
        let (token, amount) = name.split_once(':').unwrap_or((name, "1"));
        let amount = amount.trim().parse::<f32>().ok().filter(|n| n.is_finite())?;
        let color = skin::raw(skin::token(token.trim())?);
        return Some((skin::mix(skin::raw(BG), color, amount), 1.));
    }
    let h = s.strip_prefix('#')?;
    let c = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        6 => Some((c, 1.)),
        8 => Some((c & 0xffffff, (c >> 24) as f32 / 255.)),
        _ => None,
    }
}
fn solid(v: &Value) -> Option<u32> {
    let (c, a) = paint(v)?;
    Some(skin::mix(skin::raw(BG), c, a))
}
fn shape(t: &Value, tone: &str, part: Part, key: &str) -> Option<Shape> {
    let own: Vec<&str> = if part == Part::Thumb { vec![key, "toggle"] } else { vec![key] };
    let find = |field: &str, shared: bool| {
        own.iter()
            .copied()
            .chain(shared.then_some("all"))
            .flat_map(|name| [&t[tone]["shape"][name][field], &t["shape"][name][field]])
            .find(|v| !v.is_null())
            .unwrap_or(&Value::Null)
    };
    // `all` styles outlines and shadows only where a control already has one.
    let edges = part.outlined();
    let mut s = Shape {
        radius: number(find("radius", true), 0., 48.),
        line: solid(find("borderColor", edges)),
        fill: solid(find("fill", false)),
        ..Shape::default()
    };
    if find("corner", true) == "step" {
        s.step = number(find("step", true), 1., 8.).unwrap_or(2.);
        s.steps = number(find("steps", true), 1., 5.).unwrap_or(1.) as u8;
    }
    let border = find("border", edges);
    s.border = number(border, 0., 8.).map(|n| [n; 4]).or_else(|| {
        let sides = border.as_array().filter(|a| a.len() == 4)?;
        let mut out = [0.; 4];
        for (slot, v) in out.iter_mut().zip(sides) {
            *slot = number(v, 0., 8.)?;
        }
        Some(out)
    });
    let shadow = find("shadow", edges);
    if shadow.is_object() {
        let (color, alpha) = paint(&shadow["color"]).unwrap_or((skin::raw(skin::FRAME), 1.));
        s.drop = Some(Drop {
            x: number(&shadow["x"], -24., 24.).unwrap_or(0.),
            y: number(&shadow["y"], -24., 24.).unwrap_or(0.),
            blur: number(&shadow["blur"], 0., 48.).unwrap_or(0.),
            spread: number(&shadow["spread"], -24., 24.).unwrap_or(0.),
            color,
            alpha: number(&shadow["opacity"], 0., 1.).unwrap_or(1.) * alpha,
        });
    }
    (s != Shape::default()).then_some(s)
}
fn radar(t: &Value, tone: &str) -> Radar {
    let get = |key: &str| {
        let v = &t[tone]["radar"][key];
        if v.is_null() { &t["radar"][key] } else { v }
    };
    let mut r = Radar::default();
    r.outline = match get("shape").as_str() {
        Some("square") => Outline::Square,
        Some("diamond") => Outline::Diamond,
        Some("hexagon") => Outline::Hexagon,
        Some("octagon") => Outline::Octagon,
        _ => r.outline,
    };
    r.line = match get("line").as_str() {
        Some("dashed") => Line::Dashed,
        Some("dotted") => Line::Dotted,
        Some("pixel") => Line::Pixel,
        Some("none") => Line::None,
        _ => r.line,
    };
    r.count = number(get("rings"), 0., 5.).map_or(r.count, |n| n as usize);
    r.width = number(get("width"), 0.5, 8.).unwrap_or(if r.line == Line::Pixel { 3. } else { r.width });
    r.alpha = number(get("opacity"), 0., 1.).unwrap_or(r.alpha);
    r.color = solid(get("color"));
    r.fill = solid(get("fill"));
    r.fill_alpha = number(get("fillOpacity"), 0., 1.).unwrap_or(r.fill_alpha);
    r.pulse = get("pulse").as_bool().unwrap_or(r.pulse);
    r.hub_size = number(get("hubSize"), 16., 96.).unwrap_or(r.hub_size);
    r.hub_disc = get("hubDisc").as_bool().unwrap_or(r.hub_disc);
    r
}
fn motion_of(t: &Value) -> Motion {
    let m = &t["motion"];
    Motion {
        off: m["style"] == "off",
        speed: number(&m["speed"], 1., 4.).unwrap_or(1.),
        pulse: number(&m["pulse"], 0.25, 4.).unwrap_or(1.),
        steps: if m["style"] == "steps" {
            number(&m["steps"], 2., 24.).unwrap_or(6.) as u8
        } else {
            0
        },
    }
}

/// Single pictures under `art`, and the states of `art.hub`.
pub const PICTURES: [&str; 4] = ["windowBackground", "radarBackground", "avatarFrame", "brandMark"];
pub const HUB: [&str; 4] = ["idle", "empty", "transferring", "done"];
/// Friendly icon names. Any other glyph can be named by its code, `"e713"`.
pub const ICONS: [(&str, char); 53] = [
    ("home", '\u{e80f}'),
    ("settings", '\u{e713}'),
    ("network", '\u{e774}'),
    ("account", '\u{e77b}'),
    ("share", '\u{e8ab}'),
    ("plugins", '\u{e74c}'),
    ("store", '\u{e719}'),
    ("info", '\u{e946}'),
    ("assistant", '\u{e945}'),
    ("desktop", '\u{e7f4}'),
    ("laptop", '\u{e7f8}'),
    ("tablet", '\u{e70a}'),
    ("phone", '\u{e8ea}'),
    ("history", '\u{e81c}'),
    ("wifi", '\u{e701}'),
    ("wifiGood", '\u{e874}'),
    ("wifiFair", '\u{e873}'),
    ("wifiWeak", '\u{e872}'),
    ("send", '\u{e93c}'),
    ("close", '\u{e8bb}'),
    ("cancel", '\u{e711}'),
    ("check", '\u{e73e}'),
    ("star", '\u{e735}'),
    ("starOutline", '\u{e734}'),
    ("warning", '\u{e7ba}'),
    ("down", '\u{e70d}'),
    ("up", '\u{e70e}'),
    ("menu", '\u{e700}'),
    ("moon", '\u{e708}'),
    ("sun", '\u{e706}'),
    ("folder", '\u{e8b7}'),
    ("note", '\u{e70b}'),
    ("chart", '\u{e9d2}'),
    ("cloud", '\u{e753}'),
    ("tools", '\u{e90f}'),
    ("speed", '\u{e7c1}'),
    ("file", '\u{e7c3}'),
    ("download", '\u{e896}'),
    ("link", '\u{e71b}'),
    ("copy", '\u{e8c8}'),
    ("add", '\u{e710}'),
    ("radar", '\u{eb44}'),
    ("list", '\u{e8fd}'),
    ("grid", '\u{f0e2}'),
    ("lock", '\u{e72e}'),
    ("open", '\u{e8a7}'),
    ("package", '\u{e724}'),
    ("log", '\u{e9d9}'),
    ("library", '\u{e8f1}'),
    ("feedback", '\u{e8bd}'),
    ("document", '\u{e8a5}'),
    ("radioOn", '\u{eccb}'),
    ("radioOff", '\u{ecca}'),
];
/// The same glyphs as text, for `icon`, which takes a static string.
pub fn glyph_text(index: usize) -> &'static str {
    static TEXT: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    &TEXT.get_or_init(|| ICONS.iter().map(|(_, c)| c.to_string()).collect())[index]
}
pub fn glyph(name: &str) -> Option<char> {
    ICONS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, c)| *c)
        .or_else(|| {
            let code = name.trim_start_matches("u+").trim_start_matches("U+");
            (code.len() == 4)
                .then(|| u32::from_str_radix(code, 16).ok())
                .flatten()
                .and_then(char::from_u32)
        })
}

/// Called right after the palette, so `@Token` colours resolve against it.
pub fn activate(t: &Value, dark: bool) -> bool {
    let tone = if dark { "dark" } else { "light" };
    STORE.with_borrow_mut(|s| {
        let source = t["_source"].as_str().map(|path| {
            let meta = std::fs::metadata(path).ok();
            (
                path.to_owned(),
                meta.as_ref().and_then(|m| m.modified().ok()),
                meta.map_or(0, |m| m.len()),
            )
        });
        let reload = s.source != source;
        if reload {
            s.files = source
                .as_ref()
                .map(|(path, ..)| commands::packs::resources(std::path::Path::new(path)))
                .unwrap_or_default();
            s.source = source;
        }
        for (part, key) in PARTS {
            s.shapes[part as usize] = shape(t, tone, part, key);
        }
        s.radar = radar(t, tone);
        s.motion = motion_of(t);
        s.text = number(&t["text"]["scale"], 0.85, 1.2).unwrap_or(1.);
        s.frame = skin::raw(skin::FRAME);
        s.icon_scale = number(&t["iconScale"], 0.5, 2.).unwrap_or(1.);
        s.icons.clear();
        for section in [&t["art"]["devices"], &t["icons"], &t[tone]["icons"]] {
            for (name, v) in section.as_object().into_iter().flatten() {
                if let Some(c) = glyph(name) {
                    s.icons.insert(c, v.clone());
                }
            }
        }
        s.images.clear();
        let changed = reload || s.theme != *t;
        s.theme = t.clone();
        changed
    })
}
/// The font file or family the theme asks for, with its bytes when bundled.
pub fn font() -> Option<(String, Option<Vec<u8>>)> {
    STORE.with_borrow(|s| {
        let wanted = s.theme["text"]["font"].as_str()?.trim().to_owned();
        if wanted.is_empty() || wanted.len() > 200 {
            return None;
        }
        let file = wanted.split('#').next().unwrap_or_default();
        let bytes = s.files.get(file).cloned();
        Some((wanted, bytes))
    })
}
pub fn get(part: Part) -> Option<Shape> {
    STORE.with_borrow(|s| s.shapes[part as usize])
}
pub fn radar_look() -> Radar {
    STORE.with_borrow(|s| s.radar)
}
pub fn motion_look() -> Motion {
    STORE.with_borrow(|s| s.motion)
}
pub fn text_scale() -> f32 {
    STORE.with_borrow(|s| s.text)
}

/// GPUI has no custom outlines. A square drawn over hard copies of itself,
/// each moved along a diamond, leaves the stairs of a pixel corner.
fn stairs(step: f32, steps: u8) -> Vec<(f32, f32)> {
    let n = i32::from(steps);
    let mut out = Vec::with_capacity(4 * steps as usize);
    for i in -n..=n {
        let j = n - i.abs();
        out.push((i as f32 * step, j as f32 * step));
        if j != 0 {
            out.push((i as f32 * step, -j as f32 * step));
        }
    }
    out
}
fn copy(color: u32, alpha: f32, x: f32, y: f32, blur: f32, spread: f32) -> BoxShadow {
    let mut c: Hsla = gpui::rgb(color).into();
    c.a = alpha;
    BoxShadow {
        inset: false,
        color: c,
        offset: point(px(x), px(y)),
        // The shader divides by the blur radius; this is still a hard edge.
        blur_radius: px(blur.max(0.05)),
        spread_radius: px(spread),
    }
}
impl Shape {
    pub fn stepped(&self) -> bool {
        self.step > 0.
    }
    fn shadows(&self, edge: Option<u32>, fade: f32) -> Vec<BoxShadow> {
        let edge = edge.filter(|_| self.stepped());
        let mut out = Vec::new();
        if let Some(d) = self.drop {
            if edge.is_some() && d.blur == 0. {
                for (x, y) in stairs(self.step, self.steps) {
                    out.push(copy(d.color, d.alpha * fade, x + d.x, y + d.y, 0., 0.));
                }
            } else {
                out.push(copy(d.color, d.alpha * fade, d.x, d.y, d.blur, d.spread));
            }
        }
        if let Some(color) = edge {
            for (x, y) in stairs(self.step, self.steps) {
                out.push(copy(color, fade, x, y, 0., 0.));
            }
        }
        out
    }
    fn edge(&self, part: Part) -> Option<u32> {
        self.line
            .or_else(|| part.outlined().then(|| STORE.with_borrow(|s| s.frame)))
    }
}
/// Pixel corners and hard shadows are drawn outside a card. A list that clips
/// its cards leaves this much room for them; the standard look needs none.
pub fn card_trim() -> f32 {
    get(Part::Card).filter(|_| skin::user_radius().is_none()).map_or(0., |s| {
        let stairs = if s.stepped() { s.step * f32::from(s.steps) } else { 0. };
        let drop = s.drop.map_or(0., |d| d.x.abs().max(d.y.abs()));
        (stairs + drop).min(6.)
    })
}
/// How heavy the theme draws: 0 with the usual 1 px line around a card, 1 from
/// 4 px on. Pixel corners and hard shadows count, for they look like more line.
/// The wordmark follows it, so it never outweighs what is around it.
pub fn weight() -> f32 {
    let line = get(Part::Card).map_or(1., |s| {
        let border = s.border.map_or(1., |b| b.iter().sum::<f32>() / 4.);
        let stairs = if skin::user_radius().is_none() { s.step * f32::from(s.steps) } else { 0. };
        let shadow = s.drop.filter(|d| d.blur == 0.)
            .map_or(0., |d| (d.x.abs() + d.y.abs()) / 4. * d.alpha);
        border + stairs + shadow
    });
    ((line - 1.) / 3.).clamp(0., 1.)
}
/// `None` keeps the standard soft shadow of a popup.
pub fn popup_shadow(fade: f32) -> Option<Vec<BoxShadow>> {
    let s = get(Part::Popup)?;
    (s.stepped() || s.drop.is_some()).then(|| s.shadows(s.edge(Part::Popup), fade))
}

pub const ROUND: f32 = 9999.;
pub trait Shaped: Styled + Sized {
    /// Corner, outline and shadow of a named part. Call it after the element's
    /// own border so the theme has the last word.
    fn shape(self, part: Part, radius: f32) -> Self {
        let Some(mut s) = get(part) else {
            return self.rounded(px(radius));
        };
        // The user's own corner slider beats the theme.
        if matches!(part, Part::Card | Part::Plate) && let Some(own) = skin::user_radius() {
            s.radius = Some(own);
            s.step = 0.;
        }
        let mut d = if s.stepped() {
            self.rounded(px(0.))
        } else {
            self.rounded(px(s.radius.unwrap_or(radius)))
        };
        if let Some(c) = s.fill {
            d = d.bg(gpui::rgb(c));
        }
        if let Some([l, t, r, b]) = s.border {
            d = d.border_l(px(l)).border_t(px(t)).border_r(px(r)).border_b(px(b));
        }
        if let Some(c) = s.line {
            d = d.border_color(gpui::rgb(c));
        }
        let shadows = s.shadows(s.edge(part), 1.);
        if shadows.is_empty() { d } else { d.shadow(shadows) }
    }
    /// The same, for elements whose standard look is set elsewhere.
    fn restyle(self, part: Part) -> Self {
        if part == Part::Popup {
            self.shape(part, skin::popup_radius())
        } else if get(part).is_some() { self.shape(part, 8.) } else { self }
    }
}
impl<T: Styled + Sized> Shaped for T {}

/// A filled stair shape that ends exactly at the given box.
fn stair_box(x: f32, y: f32, side: f32, s: &Shape, color: Rgba, drop: bool) -> Div {
    let most = ((side * 0.3 / s.step).floor() as u8).max(1);
    let s = Shape { steps: s.steps.min(most), drop: s.drop.filter(|_| drop), ..*s };
    let cut = s.step * f32::from(s.steps);
    let c: Hsla = color.into();
    let mut shadows = s.shadows(Some(0), 1.);
    let own = shadows.len() - stairs(s.step, s.steps).len();
    for copy in &mut shadows[own..] {
        copy.color = c;
    }
    at(x + cut, y + cut, side - 2. * cut, side - 2. * cut)
        .bg(color)
        .shadow(shadows)
}
/// Device circles and the hub. `state` is an outline that carries meaning
/// (declined, received) and therefore always wins over the theme.
#[allow(clippy::too_many_arguments)]
pub fn badge(
    part: Part, x: f32, y: f32, r: f32, fill: u32, border: f32, line: u32, state: Option<u32>,
) -> Div {
    let Some(s) = get(part) else {
        return at(x - r, y - r, r * 2., r * 2.)
            .rounded_full()
            .bg(rgb(fill))
            .border(px(border))
            .border_color(rgb(state.unwrap_or(line)));
    };
    outline(s, x, y, r, fill, border, line, state)
}
/// A plain backdrop with the corner of `part` and none of its trim.
pub fn halo(part: Part, x: f32, y: f32, r: f32, color: u32) -> Div {
    match get(part) {
        Some(s) => {
            let bare = Shape { border: None, line: None, fill: None, drop: None, ..s };
            outline(bare, x, y, r, color, 0., color, None)
        }
        None => at(x - r, y - r, r * 2., r * 2.).rounded_full().bg(rgb(color)),
    }
}
#[allow(clippy::too_many_arguments)]
fn outline(
    s: Shape, x: f32, y: f32, r: f32, fill: u32, border: f32, line: u32, state: Option<u32>,
) -> Div {
    let ground = s.fill.map_or_else(|| rgb(fill), gpui::rgb);
    let edge = match (state, s.line) {
        (Some(key), _) => rgb(key),
        (None, Some(c)) => gpui::rgb(c),
        _ => rgb(line),
    };
    let border = s.border.map_or(border, |b| b[0]);
    if s.stepped() {
        return at(x - r, y - r, r * 2., r * 2.)
            .child(stair_box(0., 0., 2. * r, &s, edge, true))
            .child(stair_box(border, border, 2. * (r - border), &s, ground, false));
    }
    let d = at(x - r, y - r, r * 2., r * 2.)
        // Radii are written for the 50 px avatar and scale with it.
        .rounded(px(s.radius.map_or(ROUND, |v| v * r / 25.)))
        .bg(ground)
        .border(px(border))
        .border_color(edge);
    let shadows = s.shadows(None, 1.);
    if shadows.is_empty() { d } else { d.shadow(shadows) }
}

fn pixels(v: &Value, tint: u32) -> Option<image::RgbaImage> {
    let rows: Vec<Vec<char>> = v["rows"]
        .as_array()?
        .iter()
        .take(96)
        .map(|r| r.as_str().unwrap_or_default().chars().take(96).collect())
        .collect();
    let w = rows.iter().map(Vec::len).max().filter(|n| *n > 0)?;
    let mut out = image::RgbaImage::new(w as u32, rows.len() as u32);
    let colors: HashMap<char, [u8; 4]> = v["palette"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, c)| {
            let (rgb, a) = if c == "@icon" { (tint, 1.) } else { paint(c)? };
            let [_, r, g, b] = rgb.to_be_bytes();
            Some((k.chars().next()?, [r, g, b, (a * 255.).round() as u8]))
        })
        .collect();
    let [_, r, g, b] = tint.to_be_bytes();
    for (y, row) in rows.iter().enumerate() {
        for (x, c) in row.iter().enumerate() {
            let color = match colors.get(c) {
                Some(color) => *color,
                None if matches!(c, '.' | ' ') => continue,
                None => [r, g, b, 255],
            };
            out.put_pixel(x as u32, y as u32, image::Rgba(color));
        }
    }
    Some(out)
}
fn decode(bytes: &[u8]) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let decoded = if decoded.width().max(decoded.height()) > 2560 {
        decoded.thumbnail(2560, 2560)
    } else {
        decoded
    };
    Some(decoded.into_rgba8())
}
impl Store {
    /// A reference is a packed file, a `data:` URL, the name of a drawing in
    /// `images`, or a drawing written in place.
    fn bitmap(&self, v: &Value, tint: u32, depth: u8) -> Option<(image::RgbaImage, bool)> {
        if v["rows"].is_array() {
            return pixels(v, tint).map(|p| (p, true));
        }
        if let Some(name) = v.as_str() {
            // Older packs write `asset://bg.png` for `assets/bg.png`.
            let packed = name.strip_prefix("asset://").map(|n| format!("assets/{n}"));
            if let Some(bytes) = self.files.get(packed.as_deref().unwrap_or(name)) {
                return decode(bytes).map(|p| (p, false));
            }
            if let Some((head, body)) = name.split_once(";base64,") {
                use base64::Engine;
                let bytes = head
                    .starts_with("data:image/")
                    .then(|| base64::engine::general_purpose::STANDARD.decode(body).ok())??;
                return decode(&bytes).map(|p| (p, false));
            }
            let named = &self.theme["images"][name];
            return (depth < 2 && !named.is_null())
                .then(|| self.bitmap(named, tint, depth + 1))?;
        }
        (depth < 2 && !v["src"].is_null()).then(|| self.bitmap(&v["src"], tint, depth + 1))?
    }
    fn build(&self, v: &Value, tint: u32) -> Option<Art> {
        let (mut bits, drawn) = self.bitmap(v, tint, 0)?;
        let size = bits.dimensions();
        let small = size.0.max(size.1) <= 64;
        let hard = v["pixelated"].as_bool().unwrap_or(drawn || small);
        if v["tint"] == true {
            let [_, r, g, b] = tint.to_be_bytes();
            for p in bits.pixels_mut() {
                p.0 = [r, g, b, p.0[3]];
            }
        }
        if hard {
            // GPUI samples linearly. Enlarge first so each pixel stays square.
            let k = (512 / size.0.max(size.1).max(1)).clamp(1, 16);
            bits = image::imageops::resize(
                &bits,
                size.0 * k,
                size.1 * k,
                image::imageops::FilterType::Nearest,
            );
        }
        for p in bits.pixels_mut() {
            p.0.swap(0, 2);
        }
        let fit = match v["fit"].as_str().or_else(|| v["stretch"].as_str()) {
            Some("contain" | "uniform") => Fit::Contain,
            Some("fill" | "stretch") => Fit::Stretch,
            Some("tile") => Fit::Tile,
            _ if v["tile"] == true => Fit::Tile,
            _ => Fit::Cover,
        };
        Some(Art {
            image: Arc::new(RenderImage::new(vec![image::Frame::new(bits)])),
            grid: hard.then_some(size),
            size,
            fit,
            opacity: number(&v["opacity"], 0., 1.).unwrap_or(1.),
        })
    }
    /// A picture made earlier. Look here before copying its source, which can
    /// be a data URL of several megabytes.
    fn made(&self, name: &str, tint: u32) -> Option<Option<Art>> {
        self.images.get(&(name.to_owned(), tint)).cloned()
    }
    fn art(&mut self, name: &str, v: Value, tint: u32) -> Option<Art> {
        if v.is_null() {
            return None;
        }
        let key = (name.to_owned(), tint);
        if let Some(hit) = self.images.get(&key) {
            return hit.clone();
        }
        let made = self.build(&v, tint);
        self.images.insert(key, made.clone());
        made
    }
    fn slot(&self, name: &str) -> &Value {
        let tone = if skin::style().dark { "dark" } else { "light" };
        let own = &self.theme[tone]["art"][name];
        if own.is_null() { &self.theme["art"][name] } else { own }
    }
}
fn slot(name: &str) -> Option<Art> {
    STORE.with_borrow_mut(|s| {
        let tint = skin::raw(TEAL);
        if let Some(hit) = s.made(name, tint) {
            return hit;
        }
        let v = s.slot(name).clone();
        s.art(name, v, tint)
    })
}
impl Art {
    fn fill(&self, w: f32, h: f32) -> Div {
        let d = at(0., 0., w, h).overflow_hidden().opacity(self.opacity);
        if self.fit == Fit::Tile {
            let image = self.image.clone();
            let k = if self.grid.is_some() { 2. } else { 1. };
            let (tw, th) = (self.size.0.max(8) as f32 * k, self.size.1.max(8) as f32 * k);
            return d.child(canvas(|_, _, _| (), move |b, _, win, _| {
                let (cols, rows) = ((w / tw).ceil() as usize, (h / th).ceil() as usize);
                for i in 0..(cols * rows).min(8000) {
                    let (x, y) = ((i % cols) as f32 * tw, (i / cols) as f32 * th);
                    let tile = Bounds::new(b.origin + point(px(x), px(y)), size(px(tw), px(th)));
                    let _ = win.paint_image(tile, tile, Corners::default(), image.clone(), 0, false);
                }
            }).size_full());
        }
        d.child(img(self.image.clone()).size_full().object_fit(match self.fit {
            Fit::Contain => ObjectFit::Contain,
            Fit::Stretch => ObjectFit::Fill,
            _ => ObjectFit::Cover,
        }))
    }
    /// Centred on a point. Pixel art snaps to whole multiples when one is near.
    pub fn centred(&self, x: f32, y: f32, side: f32) -> Div {
        let long = self.size.0.max(self.size.1).max(1) as f32;
        let mut k = side / long;
        if self.grid.is_some() {
            let whole = k.round().max(1.);
            if (0.75..=1.3).contains(&(whole / k)) {
                k = whole;
            }
        }
        let (w, h) = (self.size.0 as f32 * k, self.size.1 as f32 * k);
        at(x - w / 2., y - h / 2., w, h)
            .opacity(self.opacity)
            .child(img(self.image.clone()).size_full().object_fit(ObjectFit::Fill))
    }
}
/// The theme's picture behind a whole window.
pub fn window_art(w: f32, h: f32) -> Option<Div> {
    slot("windowBackground").map(|a| a.fill(w, h))
}
/// The theme's picture inside the radar card.
pub fn radar_art(w: f32, h: f32) -> Option<Div> {
    slot("radarBackground")
        .or_else(|| slot("radarOverlay"))
        .map(|a| a.fill(w, h))
}
pub fn frame_art(x: f32, y: f32, r: f32) -> Option<Div> {
    slot("avatarFrame").map(|a| a.centred(x, y, 2. * r))
}
pub fn brand_art(x: f32, y: f32, side: f32) -> Option<Div> {
    slot("brandMark").map(|a| a.centred(x, y, side))
}
pub fn brand_is_cat() -> bool {
    STORE.with_borrow(|s| s.theme["brandMark"] == "cat")
}
/// Centre picture for a radar state, falling back to the idle picture.
pub fn hub_art(state: &str) -> Option<Art> {
    STORE.with_borrow_mut(|s| {
        let hub = s.slot("hub");
        // A state map, unless the value is itself one picture.
        let states = hub.is_object() && hub["rows"].is_null() && hub["src"].is_null();
        let (name, v) = if !states {
            let v = if hub.is_null() { s.slot("hubIcon") } else { hub };
            ("hub".to_owned(), v)
        } else if hub[state].is_null() {
            ("hub.idle".to_owned(), &hub["idle"])
        } else {
            (format!("hub.{state}"), &hub[state])
        };
        let tint = skin::raw(TEAL);
        if let Some(hit) = s.made(&name, tint) {
            return hit;
        }
        let v = v.clone();
        s.art(&name, v, tint)
    })
}
pub fn icon_art(glyph: &str, x: f32, y: f32, size: f32, color: u32) -> Option<Div> {
    STORE.with_borrow_mut(|s| {
        let c = glyph.chars().next()?;
        let (name, tint) = (format!("icon.{c}"), skin::raw(color));
        let v = s.icons.get(&c)?;
        let art = match s.made(&name, tint) {
            Some(hit) => hit,
            None => {
                let v = v.clone();
                s.art(&name, v, tint)
            }
        }?;
        Some(art.centred(x, y, size * 1.2 * s.icon_scale))
    })
}

/// Names what will be skipped, for authors. Nothing here stops a theme.
pub fn lint(t: &Value) -> Vec<String> {
    const FIELDS: [&str; 8] = ["radius", "corner", "step", "steps", "border", "borderColor", "fill", "shadow"];
    let mut out = Vec::new();
    let refer = |place: String, v: &Value, out: &mut Vec<String>| {
        let Some(name) = v.as_str().or_else(|| v["src"].as_str()) else { return };
        if !["assets/", "asset://", "data:image/"].iter().any(|p| name.starts_with(p)) && t["images"][name].is_null() {
            out.push(format!("{place}: no drawing called {name:?} in images"));
        }
    };
    for (prefix, t) in [("", t), ("light.", &t["light"]), ("dark.", &t["dark"])] {
        for (part, v) in t["shape"].as_object().into_iter().flatten() {
            if part != "all" && !PARTS.iter().any(|(_, k)| k == part) {
                out.push(format!("{prefix}shape.{part}: unknown part"));
            }
            for (field, value) in v.as_object().into_iter().flatten() {
                if !FIELDS.contains(&field.as_str()) {
                    out.push(format!("{prefix}shape.{part}.{field}: unknown field"));
                }
                let color = if field == "shadow" { &value["color"] } else { value };
                if matches!(field.as_str(), "borderColor" | "fill" | "shadow") && !color.is_null() && paint(color).is_none() {
                    out.push(format!("{prefix}shape.{part}.{field}: not a colour"));
                }
            }
        }
        for (name, v) in t["icons"].as_object().into_iter().flatten() {
            if glyph(name).is_none() {
                out.push(format!("{prefix}icons.{name}: unknown icon name"));
            }
            refer(format!("{prefix}icons.{name}"), v, &mut out);
        }
        for (name, v) in t["art"].as_object().into_iter().flatten() {
            if matches!(name.as_str(), "hub" | "devices") && v.is_object() && v["src"].is_null() {
                for (state, v) in v.as_object().into_iter().flatten() {
                    refer(format!("{prefix}art.{name}.{state}"), v, &mut out);
                }
            } else {
                refer(format!("{prefix}art.{name}"), v, &mut out);
            }
        }
    }
    for (name, v) in t["images"].as_object().into_iter().flatten() {
        if v["rows"].is_array() && pixels(v, 0).is_none() {
            out.push(format!("images.{name}: empty drawing"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn with(t: Value, f: impl FnOnce()) {
        activate(&t, false);
        f();
        activate(&Value::Null, false);
    }
    #[::core::prelude::v1::test]
    fn plain_themes_use_the_built_in_drawing() {
        with(json!({"id":"old","colors":{"Card":"#ffffff"},"geometry":{"cardRadius":4}}), || {
            assert!(PARTS.iter().all(|(p, _)| get(*p).is_none()));
            assert_eq!(radar_look(), Radar::default());
            assert_eq!(motion_look(), Motion::default());
            assert_eq!(text_scale(), 1.);
            assert!(popup_shadow(1.).is_none() && window_art(10., 10.).is_none());
            assert!(icon_art("\u{e713}", 0., 0., 14., INK).is_none());
        });
    }
    #[::core::prelude::v1::test]
    fn the_wordmark_weighs_as_much_as_the_lines_around_it() {
        let weight = |shape: Value| {
            let mut out = 0.;
            with(json!({"id":"t","shape":shape}), || out = weight());
            out
        };
        // Built-in looks and thin borders keep the light word.
        assert_eq!(weight(json!({})), 0.);
        assert_eq!(weight(json!({"card":{"border":0}})), 0.);
        assert_eq!(weight(json!({"card":{"border":1}})), 0.);
        assert_eq!(weight(json!({"card":{"border":2.5}})), 0.5);
        // A pixel theme: 2 px of border and 2 px of stairs.
        assert_eq!(weight(json!({"all":{"corner":"step","step":2,"steps":1},"card":{"border":2}})), 1.);
        assert_eq!(weight(json!({"card":{"border":8}})), 1.);
        // A thin border over a hard shadow lies in between.
        let hard = weight(json!({"card":{"border":1,"shadow":{"x":2,"y":3,"blur":0,"color":"#000000","opacity":0.84}}}));
        assert!((0.3..0.4).contains(&hard), "{hard}");
    }
    #[::core::prelude::v1::test]
    fn one_bad_field_does_not_cost_the_rest() {
        with(json!({
            "shape":{"button":{"radius":"big","border":3,"borderColor":"#12"},"nonsense":7},
            "radar":{"shape":"blob","line":"pixel","rings":99},
            "text":{"scale":"huge"}
        }), || {
            let s = get(Part::Button).unwrap();
            assert_eq!((s.radius, s.border, s.line), (None, Some([3.; 4]), None));
            let r = radar_look();
            assert_eq!((r.outline, r.line, r.count), (Outline::Circle, Line::Pixel, 5));
            assert_eq!(text_scale(), 1.);
        });
    }
    #[::core::prelude::v1::test]
    fn shared_and_dark_values_layer_in_order() {
        let t = json!({
            "shape":{"all":{"radius":0,"border":2},"card":{"radius":6}},
            "dark":{"shape":{"card":{"radius":9}}}
        });
        with(t.clone(), || {
            assert_eq!(get(Part::Card).unwrap().radius, Some(6.));
            assert_eq!(get(Part::Button).unwrap().border, Some([2.; 4]));
            // Small fills follow the corner, not the outline.
            assert_eq!(get(Part::Chip).unwrap().radius, Some(0.));
            assert_eq!(get(Part::Chip).unwrap().border, None);
            activate(&t, true);
            assert_eq!(get(Part::Card).unwrap().radius, Some(9.));
        });
    }
    #[::core::prelude::v1::test]
    fn only_themed_cards_ask_for_room() {
        with(Value::Null, || assert_eq!(card_trim(), 0.));
        with(json!({"shape":{"card":{"corner":"step","step":2,"steps":1,"shadow":{"x":0,"y":2}}}}), || {
            assert_eq!(card_trim(), 4.);
        });
    }
    #[::core::prelude::v1::test]
    fn stairs_are_symmetric() {
        for n in 1..=5 {
            let p = stairs(2., n);
            assert_eq!(p.len(), 4 * n as usize);
            assert!(p.iter().all(|(x, y)| x.abs() + y.abs() == 2. * f32::from(n)));
            assert!(p.iter().all(|(x, y)| p.contains(&(-x, -y))));
        }
    }
    #[::core::prelude::v1::test]
    fn outlines_touch_the_orbit_and_never_leave_it() {
        for o in [Outline::Square, Outline::Diamond, Outline::Hexagon, Outline::Octagon] {
            let all: Vec<_> = (0..720).map(|i| o.reach(TAU * i as f32 / 720.)).collect();
            assert!(all.iter().all(|v| *v > 0.7 && *v <= 1.0001));
            assert!(all.iter().any(|v| *v > 0.999));
        }
    }
    #[::core::prelude::v1::test]
    fn drawings_follow_the_icon_colour() {
        let cat = json!({"palette":{"o":"@icon","x":"#80ff0000"},"rows":["o.","xo"]});
        let p = pixels(&cat, 0x123456).unwrap();
        assert_eq!(p.dimensions(), (2, 2));
        assert_eq!(p.get_pixel(0, 0).0, [0x12, 0x34, 0x56, 255]);
        assert_eq!(p.get_pixel(1, 0).0[3], 0);
        assert_eq!(p.get_pixel(0, 1).0, [255, 0, 0, 128]);
        with(json!({"images":{"cat":cat},"icons":{"settings":"cat","e8bb":"missing"}}), || {
            assert!(icon_art("\u{e713}", 0., 0., 14., INK).is_some());
            assert!(icon_art("\u{e8bb}", 0., 0., 14., INK).is_none());
        });
    }
    #[::core::prelude::v1::test]
    fn icon_names_are_unique() {
        for (i, (name, c)) in ICONS.iter().enumerate() {
            assert!(ICONS[i + 1..].iter().all(|(n, g)| n != name && g != c), "{name}");
        }
        assert_eq!(glyph("E713"), Some('\u{e713}'));
        assert_eq!(glyph("nothing"), None);
    }
}
