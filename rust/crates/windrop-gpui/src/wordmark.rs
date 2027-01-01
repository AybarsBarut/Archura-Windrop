// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
//! The name in the title bar. Its two o's are cat eyes, and the eyes show
//! what the app is doing. A click opens the quick menu.
use super::*;
use windrop_core::l10n::L;
use std::{collections::HashMap, sync::atomic::{AtomicU32, Ordering::Relaxed}, time::Duration};

/// How long after launch a missing service or protocol still counts as starting.
const GRACE: f32 = 8.;
/// How long the eyes react to a finished or failed transfer.
const FLASH: f32 = 2.4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mood {
    /// Nothing can be sent or received.
    #[default]
    Asleep,
    /// Starting, switching or connecting: the eyes open in turns.
    Waking,
    Ready,
    /// Ready, with nobody around yet.
    Looking,
    /// AirDrop is on demand and idle.
    Drowsy,
    /// Receiving over AirDrop is off, the rest works.
    Wink,
    /// Someone wants to send something.
    Offered,
    Receiving,
    Sending,
    Happy,
    Sad,
    Trouble,
}

const MOODS: [Mood; 12] = {
    use Mood::*;
    [Asleep, Waking, Ready, Looking, Drowsy, Wink, Offered, Receiving, Sending, Happy, Sad, Trouble]
};

/// Everything the resting mood depends on, taken from the snapshot.
#[derive(Clone, Debug, Default)]
struct Facts {
    demo: bool,
    preview: bool,
    /// Every channel is switched off.
    closed: bool,
    /// No snapshot from the running app yet.
    loading: bool,
    /// Launched only a moment ago.
    fresh: bool,
    receive: bool,
    lan_only: bool,
    no_card: bool,
    mode_off: bool,
    switching: bool,
    no_service: bool,
    issue: bool,
    radio: String,
    /// The AirDrop engine answers.
    air: bool,
    /// Any other protocol answers.
    others: bool,
    alone: bool,
}

/// The mood and, unless everything is ready, the words beside it.
fn resting(f: &Facts) -> (Mood, Option<&'static str>) {
    use Mood::*;
    let ready = (if f.alone { Looking } else { Ready }, None);
    if f.closed {
        return (Asleep, Some("pill.off"));
    }
    if f.demo {
        return ready;
    }
    if f.preview {
        return (Ready, Some("pill.preview"));
    }
    if f.loading {
        return (Waking, Some("status.starting"));
    }
    if f.switching {
        return (Waking, Some("mode.switching"));
    }
    if f.lan_only || f.no_card || f.mode_off {
        // This PC has no AirDrop to wait for. The other protocols decide.
        return if f.others {
            ready
        } else if f.fresh {
            (Waking, Some("status.starting"))
        } else {
            (Asleep, Some(if f.mode_off { "pill.airPaused" } else { "lan.noAir" }))
        };
    }
    if f.issue {
        return (Trouble, Some("pill.airPaused"));
    }
    if f.no_service {
        return if f.fresh {
            (Waking, Some("status.starting"))
        } else {
            (Trouble, Some("status.noService"))
        };
    }
    match f.radio.as_str() {
        "error" => (Trouble, Some("status.error")),
        "starting" => (Waking, Some("status.starting")),
        _ if !f.receive => (Wink, Some("recv.off")),
        "on" | "ready" if f.air || f.others => ready,
        "on" | "ready" => (Waking, Some("pill.waiting")),
        _ => (Drowsy, Some("pill.standby")),
    }
}

/// What a transfer in progress makes of the resting mood.
fn active(devices: &[serde_json::Value]) -> Option<Mood> {
    let any = |f: &dyn Fn(&serde_json::Value) -> bool| devices.iter().any(f);
    let offer = |p: &serde_json::Value| p["ask"]["id"].as_str().is_some_and(|v| !v.is_empty());
    if any(&|p| offer(p) && p["ask"]["receiving"] != true) {
        Some(Mood::Offered)
    } else if any(&|p| p["ask"]["receiving"] == true) {
        Some(Mood::Receiving)
    } else if any(&|p| p["state"] == "asking" || nearby::transferring(p)) {
        Some(Mood::Sending)
    } else {
        None
    }
}

/// Left and right openness, pupil half-width, gaze x and y, lid curve
/// (1 asleep, -1 smiling) and squint.
type Pose = [f32; 7];

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    x * x * (3. - 2. * x)
}
/// Rises over the first 40% of `length`, falls over the rest.
fn bump(t: f32, start: f32, length: f32) -> f32 {
    let x = (t - start) / length;
    if !(0. ..=1.).contains(&x) {
        0.
    } else if x < 0.4 {
        smooth(x / 0.4)
    } else {
        1. - smooth((x - 0.4) / 0.6)
    }
}
/// Up during the first `edge` seconds of a stay, down during its last.
fn stay(t: f32, from: f32, to: f32, edge: f32) -> f32 {
    smooth((t - from) / edge) * (1. - smooth((t - to + edge) / edge))
}

const OPENING: f32 = 0.9;
const BLINK: f32 = 0.32;
/// Period of the idle loop and the spans that move in it.
fn idle(mood: Mood) -> Option<(f32, &'static [(f32, f32)])> {
    match mood {
        Mood::Ready | Mood::Wink | Mood::Trouble => Some((5.4, &[(4., 4. + BLINK)])),
        Mood::Looking => Some((7.6, &[(1.4, 4.6), (6., 6. + BLINK)])),
        Mood::Drowsy => Some((6.4, &[(4., 5.4)])),
        _ => None,
    }
}
fn loops(mood: Mood) -> bool {
    use Mood::*;
    matches!(mood, Waking | Offered | Receiving | Sending)
}
/// Seconds from `t` until the mood moves by itself again, 0 while it moves.
fn rest(mood: Mood, t: f32) -> Option<f32> {
    if loops(mood) || (t < OPENING && matches!(mood, Mood::Ready | Mood::Looking)) {
        return Some(0.);
    }
    let (period, spans) = idle(mood)?;
    let c = t % period;
    for &(from, to) in spans {
        if c < from {
            return Some(from - c);
        }
        if c <= to {
            return Some(0.);
        }
    }
    Some(period - c + spans[0].0)
}

/// `t` is None for the still picture of a mood.
fn pose(mood: Mood, t: Option<f32>, slit: f32) -> Pose {
    use Mood::*;
    let still = t.is_none();
    let t = t.unwrap_or(0.);
    let c = idle(mood).map_or(0., |(period, _)| t % period);
    let blink = |at: f32| if still { 0. } else { bump(c, at, BLINK) };
    let wide = if still || t >= OPENING { 0. } else { 16. * (std::f32::consts::PI * t / OPENING).sin() };
    match mood {
        Asleep => [0., 0., slit, 0., 0., 1., 0.],
        Waking => {
            // One eye opens while the other closes, 1.8 s for both turns.
            let c = t % 1.8;
            let left = if still { 1. } else { smooth(c / 0.3) - smooth((c - 0.9) / 0.3) };
            [left, 1. - left, slit, 0., 0., 1., 0.]
        }
        Ready => {
            let o = 1. - blink(4.);
            [o, o, slit + wide, 0., 0., 1., 0.]
        }
        Looking => {
            let o = 1. - blink(6.);
            let x = if still { 0. } else { stay(c, 2.8, 4.6, 0.4) - stay(c, 1.4, 3.2, 0.4) };
            [o, o, slit + wide, 17. * x, 0., 1., 0.]
        }
        Drowsy => {
            let o = 0.52 * (1. - if still { 0. } else { bump(c, 4., 1.4) });
            [o, o, slit, 0., 3., 1., 0.]
        }
        Wink => [1. - blink(4.), 0., slit, 0., 0., 1., 0.],
        Offered => {
            let p = if still { 22. } else { 22. + 3. * (TAU * t / 1.2).sin() };
            [1., 1., p, 0., 0., 1., 0.]
        }
        Receiving => {
            let y = if still { 8. } else { 7. + 2.5 * (TAU * t / 1.4).sin() };
            [1., 1., 26., 0., y, 1., 0.]
        }
        Sending => {
            let y = if still { -8. } else { -7. - 2.5 * (TAU * t / 1.4).sin() };
            [1., 1., 20., 0., y, 1., 0.]
        }
        Happy => [0., 0., slit, 0., 0., -1., 0.],
        Sad => [0., 0., slit, 0., 0., 0., 1.],
        Trouble => {
            let o = 0.6 * (1. - blink(4.));
            [o, o, slit * 0.8, 0., 0., 1., 0.]
        }
    }
}

/// The eyes of one window: where they are and what they last reacted to.
#[derive(Clone, Default)]
pub struct Gaze {
    mood: Mood,
    since: Option<Instant>,
    last: Option<Instant>,
    pose: Option<Pose>,
    seen: HashMap<String, String>,
    flash: Option<(Mood, Instant)>,
    stored: Option<Instant>,
    wake: Option<Instant>,
    forced: Option<Mood>,
}
impl Gaze {
    /// Hold one mood, for `--demo --mood=receiving`.
    pub fn force(&mut self, name: &str) {
        self.forced = MOODS.into_iter().find(|m| format!("{m:?}").eq_ignore_ascii_case(name));
    }
    /// Eyes for a new window: they open again, from the start.
    pub fn restarted(&self) -> Self {
        Self { forced: self.forced, ..Self::default() }
    }
    /// Note transfers that ended since the last frame. A row that is already
    /// finished when it first appears is old news.
    fn notice(&mut self, devices: &[serde_json::Value], stored: Option<Instant>, now: Instant) {
        let mut seen = HashMap::new();
        for p in devices {
            let id = p["id"].as_str().unwrap_or_default().to_owned();
            let state = p["state"].as_str().unwrap_or_default().to_owned();
            if self.seen.get(&id).is_some_and(|old| *old != state) {
                match state.as_str() {
                    "sent" => self.flash = Some((Mood::Happy, now)),
                    "failed" => self.flash = Some((Mood::Sad, now)),
                    _ => {}
                }
            }
            seen.insert(id, state);
        }
        self.seen = seen;
        if self.stored != stored {
            self.stored = stored;
            if let Some(at) = stored {
                self.flash = Some((Mood::Happy, at));
            }
        }
        self.flash = self.flash.filter(|(_, at)| age(now, *at) < FLASH);
    }
    /// One frame. Returns the pose, whether another frame should follow at
    /// once, and otherwise how long the eyes keep still.
    fn frame(&mut self, mood: Mood, slit: f32, animate: bool, still: bool, now: Instant)
        -> (Pose, bool, Option<f32>)
    {
        if self.mood != mood || self.since.is_none() {
            self.mood = mood;
            self.since = Some(now);
        }
        let t = age(now, self.since.unwrap_or(now));
        let aim = pose(mood, (animate && !still).then_some(t), slit);
        let dt = self.last.replace(now).map_or(0., |last| age(now, last).min(0.05));
        if still {
            self.pose = Some(aim);
            return (aim, false, None);
        }
        // Start asleep, so a launch always shows the eyes opening.
        let mut at = self.pose.unwrap_or_else(|| pose(Mood::Asleep, None, slit));
        let share = 1. - (-22. * dt).exp();
        let mut settled = true;
        for (i, (v, to)) in at.iter_mut().zip(aim).enumerate() {
            *v += (to - *v) * share;
            let near = if matches!(i, 2..=4) { 0.15 } else { 0.004 };
            if (to - *v).abs() < near { *v = to } else { settled = false }
        }
        self.pose = Some(at);
        let pause = if animate { rest(mood, t) } else { None };
        (at, !settled || pause == Some(0.), pause)
    }
}
fn age(now: Instant, then: Instant) -> f32 {
    now.saturating_duration_since(then).as_secs_f32()
}

// Legacy stroke constants retained for reference; word() now renders Archura Windrop.
#[allow(dead_code)]
const LEFT: f32 = 12.;
#[allow(dead_code)]
const TOP: f32 = 34.;
#[allow(dead_code)]
const WIDE: f32 = 861.;
#[allow(dead_code)]
const TALL: f32 = 206.;
#[allow(dead_code)]
const EYES: [f32; 2] = [368., 680.];
#[allow(dead_code)]
const LEVEL: f32 = 140.;

/// The cut of the word: thin, small and a little grey among hairlines, bold
/// among thick borders.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cut {
    stroke: f32,
    /// Radius of an open eye, a little over the letters so that it looks as tall.
    eye: f32,
    ring: f32,
    /// Width of the whole word in pixels.
    width: f32,
    /// How far the letters fade from the text colour to the secondary one.
    fade: f32,
}
impl Cut {
    fn new(weight: f32) -> Self {
        let mix = |light: f32, bold: f32| light + (bold - light) * weight;
        Self {
            stroke: mix(17., 24.),
            eye: mix(51., 54.),
            ring: mix(8.5, 10.),
            width: mix(84., 100.).round(),
            fade: mix(0.5, 0.),
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy)]
enum Pen {
    To(f32, f32),
    Line(f32, f32),
    /// An arc: radius, end point, long way round, clockwise.
    Arc(f32, f32, f32, bool, bool),
}
use Pen::{Arc, Line, To};
#[allow(dead_code)]
#[rustfmt::skip]
const LETTERS: [&[Pen]; 10] = [
    // n. Its arch, like every bowl here, runs into the stem without a spur.
    &[To(0., 180.), Line(0., 138.), Arc(38., 76., 138., false, true), Line(76., 180.)],
    // e
    &[To(116., 140.), Line(196., 140.)],
    &[To(196., 140.), Arc(40., 177.2, 173.9, true, false)],
    // k
    &[To(237., 46.), Line(237., 180.)],
    &[To(237., 141.), Line(250., 141.)],
    &[To(294., 100.), Line(250., 141.)],
    &[To(250., 141.), Line(294., 180.)],
    // d
    &[To(525., 46.), Line(525., 140.), Arc(40., 445., 140., false, true), Arc(40., 525., 140., false, true)],
    // r
    &[To(570., 180.), Line(570., 140.), Arc(40., 612., 100.05, false, true)],
    // p
    &[To(757., 228.), Line(757., 140.), Arc(40., 837., 140., false, true), Arc(40., 757., 140., false, true)],
];

#[allow(dead_code)]
#[derive(Clone, Copy)]
struct Board {
    origin: Point<Pixels>,
    k: f32,
    cut: Cut,
}
#[allow(dead_code)]
impl Board {
    fn at(self, x: f32, y: f32) -> Point<Pixels> {
        self.origin + point(px((x + LEFT) * self.k), px((y - TOP) * self.k))
    }
    fn ellipse(self, win: &mut Window, x: f32, y: f32, rx: f32, ry: f32, c: Rgba) {
        if rx <= 0.5 || ry <= 0.5 {
            return;
        }
        let radii = point(px(rx * self.k), px(ry * self.k));
        let mut path = PathBuilder::fill();
        path.move_to(self.at(x - rx, y));
        path.arc_to(radii, px(0.), false, true, self.at(x + rx, y));
        path.arc_to(radii, px(0.), false, true, self.at(x - rx, y));
        path.close();
        if let Ok(shape) = path.build() {
            win.paint_path(shape, c)
        }
    }
    fn dot(self, win: &mut Window, x: f32, y: f32, c: Rgba) {
        self.ellipse(win, x, y, self.cut.stroke / 2., self.cut.stroke / 2., c)
    }
    fn stroke(self, win: &mut Window, pens: &[Pen], c: Rgba) {
        let mut path = PathBuilder::stroke(px(self.cut.stroke * self.k));
        let (mut first, mut last) = ((0., 0.), (0., 0.));
        for pen in pens {
            match *pen {
                To(x, y) => {
                    path.move_to(self.at(x, y));
                    first = (x, y);
                    last = first;
                }
                Line(x, y) => {
                    path.line_to(self.at(x, y));
                    last = (x, y);
                }
                Arc(r, x, y, long, sweep) => {
                    let radii = point(px(r * self.k), px(r * self.k));
                    path.arc_to(radii, px(0.), long, sweep, self.at(x, y));
                    last = (x, y);
                }
            }
        }
        if let Ok(shape) = path.build() {
            win.paint_path(shape, c)
        }
        // Round ends: GPUI's stroke has square ones.
        for (x, y) in [first, last] {
            self.dot(win, x, y, c)
        }
    }
    /// A closed eye: an arc, or a bracket while it squints.
    fn lid(self, win: &mut Window, x: f32, bow: f32, squint: f32, left: bool, c: Rgba) {
        let (from, mid, to) = if squint > 0.02 {
            let (tip, back) = if left { (x + 32., x - 32.) } else { (x - 32., x + 32.) };
            ((back, LEVEL - 28. * squint), (tip, LEVEL), (back, LEVEL + 28. * squint))
        } else {
            // A smile sits lower at its ends, so both arcs look centred.
            let y = LEVEL - bow * 0.35;
            ((x - 43., y), (x, y + bow), (x + 43., y))
        };
        let mut path = PathBuilder::stroke(px(self.cut.stroke * self.k));
        path.move_to(self.at(from.0, from.1));
        if squint > 0.02 {
            path.line_to(self.at(mid.0, mid.1));
            self.dot(win, mid.0, mid.1, c);
            if let Ok(shape) = path.build() {
                win.paint_path(shape, c)
            }
            path = PathBuilder::stroke(px(self.cut.stroke * self.k));
            path.move_to(self.at(mid.0, mid.1));
            path.line_to(self.at(to.0, to.1));
        } else {
            path.curve_to(self.at(to.0, to.1), self.at(mid.0, mid.1));
        }
        if let Ok(shape) = path.build() {
            win.paint_path(shape, c)
        }
        for (x, y) in [from, to] {
            self.dot(win, x, y, c)
        }
    }
    fn eye(self, win: &mut Window, i: usize, p: &Pose, ink: Rgba, iris: Rgba, pupil: Rgba) {
        // Below this the eye is a line, and the line bends.
        const LINE: f32 = 0.15;
        let Cut { stroke, eye, ring, .. } = self.cut;
        let (x, open) = (EYES[i], p[i]);
        if open < LINE {
            let shut = 1. - open / LINE;
            return self.lid(win, x, 44. * shut * p[5], shut * p[6], i == 0, ink);
        }
        let ry = stroke / 2. + (eye - stroke / 2.) * ((open - LINE) / (1. - LINE)).min(1.);
        let inner = ry - ring;
        self.ellipse(win, x, LEVEL, eye, ry, ink);
        self.ellipse(win, x, LEVEL, eye - ring, inner, iris);
        // The pupil never leaves the iris, however far the eye looks.
        let tall = (35. - p[4].abs() * 0.6).min(inner - 5.);
        let dy = p[4].clamp(-(inner - tall).max(0.), (inner - tall).max(0.));
        self.ellipse(win, x + p[3], LEVEL + dy, p[2], tall, pupil);
    }
}

/// The word itself, centred on `y` — original Archura Windrop mood indicator and title.
#[allow(dead_code)]
fn word(x: f32, y: f32, cut: Cut, pose: Pose, iris: u32, pupil: u32) -> Div {
    let _ = (cut, pose, pupil);
    let dot = 8.;
    at(x, y - 10., 128., 20.)
        .flex()
        .items_center()
        .gap(px(6.))
        .child(div().w(px(dot)).h(px(dot)).rounded(px(dot / 2.)).bg(rgb(iris)).flex_shrink_0())
        .child(strong(label("Archura Windrop", 13., INK)))
}

/// Left edge of the title button; the quick menu lines up with it.
pub fn left() -> f32 {
    if skin::mac() { 98. } else { 42. }
}

/// Right edge of the title button. The window procedure reads it to tell
/// where the bar can be dragged.
static RIGHT: AtomicU32 = AtomicU32::new(0);
pub fn right() -> f32 {
    f32::from_bits(RIGHT.load(Relaxed)).max(left() + 132.)
}

impl Ui {
    fn facts(&self, now: Instant) -> Facts {
        static LAUNCHED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let wifi = &self.state.wifi;
        let mode = wifi["effectiveMode"].as_str().or_else(|| wifi["mode"].as_str()).unwrap_or("");
        let protocol = |air: bool| self.state.protocols.iter().any(|p| (p == "airdrop") == air);
        Facts {
            demo: self.demo,
            preview: self.live.is_none(),
            closed: self.channels_closed(),
            loading: self.state.version == 0,
            fresh: age(now, *LAUNCHED.get_or_init(|| now)) < GRACE,
            receive: self.options.first() != Some(&false),
            lan_only: wifi["lanOnly"] == true,
            no_card: wifi["card"].as_str() == Some(""),
            mode_off: mode == "off",
            switching: wifi["modeChanging"] == true,
            no_service: wifi.is_null() || wifi["radio"] == "service_stopped",
            issue: self.state.airdrop_issue.is_some(),
            radio: wifi["radio"].as_str().unwrap_or_default().to_owned(),
            air: protocol(true),
            others: protocol(false),
            alone: self.state.devices.is_empty(),
        }
    }
    /// The wordmark, its status words and the menu arrow as one button.
    pub(super) fn title_button(
        &mut self, root: Div, width: f32, height: f32, win: &mut Window, cx: &mut Context<Self>,
    ) -> Div {
        let now = Instant::now();
        let facts = self.facts(now);
        let (calm, words) = resting(&facts);
        self.gaze.notice(&self.state.devices, self.state.stored, now);
        let flash = self.gaze.flash;
        let mood = flash.map(|f| f.0).or_else(|| active(&self.state.devices)).unwrap_or(calm);
        let mood = self.gaze.forced.unwrap_or(mood);
        let (iris, pupil, slit) = skin::eyes(mood == Mood::Trouble);
        let dot_color = match mood {
            Mood::Ready | Mood::Happy => TEAL,
            Mood::Trouble | Mood::Sad => RED,
            Mood::Asleep => SUB,
            _ => iris,
        };
        let animate = win.is_window_active();
        let (pose, moving, pause) = self.gaze.frame(mood, slit, animate, self.still, now);
        if moving {
            win.request_animation_frame();
        }
        // Between two blinks nothing is drawn. One timer ends the pause.
        let limit = flash.map(|(_, at)| FLASH - age(now, at))
            .or_else(|| (facts.fresh && calm == Mood::Waking).then_some(GRACE));
        let next = [pause.filter(|_| !moving), limit].into_iter().flatten().reduce(f32::min);
        if let Some(next) = next.filter(|_| !self.frozen) {
            let due = now + Duration::from_secs_f32(next.max(0.) + 0.01);
            if self.gaze.wake.is_none_or(|at| at <= now || at > due + Duration::from_millis(50)) {
                self.gaze.wake = Some(due);
                cx.spawn(async move |weak, cx| {
                    cx.background_executor().timer(due.saturating_duration_since(Instant::now())).await;
                    let _ = weak.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
        }
        let header_y = skin::layout().header_y(height);
        let opened = self.quick_popup.is_some();
        // A theme with its own brand picture keeps it, in front of the name.
        let art = parts::brand_art(17., 14., 22.);
        let start = if art.is_some() { 32. } else { 8. };
        let cut = Cut::new(parts::weight());
        let brand_w = (pages::measure_text(cx, "Archura Windrop", 13., FontWeight::SEMIBOLD) + 18.).ceil();
        let text = words.map(|key| L::t(key)).unwrap_or_default();
        let text_w = if text.is_empty() { 0. } else {
            (pages::measure_text(cx, &text, 12., FontWeight::NORMAL) + 10.).clamp(24., 112.)
        };
        let full = start + brand_w + text_w + 20.;
        let x = left();
        RIGHT.store((x + full).to_bits(), Relaxed);
        let entry = at(x, header_y + 6., full, 28.)
            .shape(Part::Chip, 7.)
            .when(opened, |d| d.bg(rgb(TINT)))
            .hover(|s| s.bg(rgb(TINT)))
            .children(art)
            .child(word(start, 14., cut, pose, dot_color, pupil))
            .when(text_w > 0., |d| {
                let color = if calm == Mood::Trouble { RED } else { SUB };
                d.child(txt(start + brand_w + 6., 14., text_w - 6., text, 12., color))
            })
            .child(icon(full - 10., 14., if opened { "\u{e70e}" } else { "\u{e70d}" }, 8., SUB));
        // The rest of the bar, up to the appearance button, moves the window.
        let grip = (width - if skin::mac() { 40. } else { 76. + touch::close_gap() } - x - full).max(0.);
        root.child(
            at(x + full, header_y, grip, 39.).window_control_area(WindowControlArea::Drag),
        )
        .child(press(entry, 2, cx, |s, _, _| {
            if s.quick_popup.take().is_none() {
                s.quick_popup = Some(Instant::now())
            }
        }).aria_label(L::t("tray.settings")).aria_expanded(self.quick_popup.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn up() -> Facts {
        Facts { receive: true, radio: "on".into(), air: true, others: true, ..Facts::default() }
    }
    #[::core::prelude::v1::test]
    fn every_state_has_its_eyes() {
        let is = |f: Facts, mood, words| assert_eq!(resting(&f), (mood, words), "{f:?}");
        is(up(), Mood::Ready, None);
        is(Facts { alone: true, ..up() }, Mood::Looking, None);
        is(Facts { closed: true, ..up() }, Mood::Asleep, Some("pill.off"));
        is(Facts { loading: true, ..up() }, Mood::Waking, Some("status.starting"));
        is(Facts { switching: true, ..up() }, Mood::Waking, Some("mode.switching"));
        is(Facts { issue: true, ..up() }, Mood::Trouble, Some("pill.airPaused"));
        is(Facts { radio: "error".into(), ..up() }, Mood::Trouble, Some("status.error"));
        is(Facts { radio: "off".into(), ..up() }, Mood::Drowsy, Some("pill.standby"));
        is(Facts { receive: false, ..up() }, Mood::Wink, Some("recv.off"));
        is(Facts { no_service: true, ..up() }, Mood::Trouble, Some("status.noService"));
        is(Facts { no_service: true, fresh: true, ..up() }, Mood::Waking, Some("status.starting"));
        is(Facts { air: false, others: false, ..up() }, Mood::Waking, Some("pill.waiting"));
    }
    #[::core::prelude::v1::test]
    fn another_protocol_does_not_hide_airdrop_starting() {
        let f = Facts { radio: "starting".into(), air: false, ..up() };
        assert_eq!(resting(&f), (Mood::Waking, Some("status.starting")));
    }
    #[::core::prelude::v1::test]
    fn a_card_without_airdrop_waits_for_the_other_protocols() {
        for f in [
            Facts { no_card: true, radio: "error".into(), air: true, ..up() },
            Facts { lan_only: true, mode_off: true, radio: "lan_only".into(), air: false, ..up() },
        ] {
            assert_eq!(resting(&f), (Mood::Ready, None));
            let none = Facts { others: false, ..f.clone() };
            assert_eq!(resting(&Facts { fresh: true, ..none.clone() }).0, Mood::Waking);
            assert_eq!(resting(&none).0, Mood::Asleep);
        }
    }
    #[::core::prelude::v1::test]
    fn transfers_come_before_the_resting_mood() {
        assert_eq!(active(&[json!({"id":"a","state":""})]), None);
        assert_eq!(active(&[json!({"ask":{"id":"1"}})]), Some(Mood::Offered));
        assert_eq!(active(&[json!({"ask":{"id":"1","receiving":true}})]), Some(Mood::Receiving));
        assert_eq!(active(&[json!({"busy":true,"state":"sending"})]), Some(Mood::Sending));
    }
    #[::core::prelude::v1::test]
    fn only_new_results_are_celebrated() {
        let now = Instant::now();
        let mut g = Gaze::default();
        let row = |state: &str| [json!({"id":"a","state":state})];
        g.notice(&row("sent"), None, now);
        assert!(g.flash.is_none());
        g.notice(&row("sending"), None, now);
        g.notice(&row("failed"), None, now);
        assert_eq!(g.flash.map(|f| f.0), Some(Mood::Sad));
        g.notice(&row("failed"), Some(now), now);
        assert_eq!(g.flash.map(|f| f.0), Some(Mood::Happy));
        g.notice(&row("failed"), Some(now), now + Duration::from_secs(3));
        assert!(g.flash.is_none());
    }
    #[::core::prelude::v1::test]
    fn eyes_open_at_launch_then_rest_between_blinks() {
        let start = Instant::now();
        let mut g = Gaze::default();
        let (first, moving, _) = g.frame(Mood::Ready, 10., true, false, start);
        assert!(first[0] < 0.01 && moving);
        let mut idle = 0;
        for ms in (16..12_000).step_by(16) {
            let (p, moving, pause) = g.frame(Mood::Ready, 10., true, false, start + Duration::from_millis(ms));
            assert!(p[..2].iter().all(|o| (0. ..=1.).contains(o)));
            if ms == 2000 {
                assert_eq!((p[0], p[1], moving), (1., 1., false));
                assert!((pause.unwrap() - 2.).abs() < 0.01);
            }
            idle += usize::from(!moving);
        }
        // Most of the time no frame is requested at all.
        assert!(idle > 500, "{idle}");
        // Reduced motion and an inactive window hold one plain picture.
        assert_eq!(Gaze::default().frame(Mood::Waking, 10., true, true, start).0[..2], [1., 0.]);
        assert!(!g.frame(Mood::Ready, 10., false, false, start + Duration::from_secs(13)).1);
    }
    #[::core::prelude::v1::test]
    fn moods_are_continuous_and_pauses_are_real() {
        let still = |mood, t| rest(mood, t).is_none_or(|r| r > 0.01);
        for mood in MOODS {
            let mut last = pose(mood, Some(0.), 10.);
            for i in 1..4000 {
                let t = i as f32 * 0.005;
                let p = pose(mood, Some(t), 10.);
                for (a, b) in p.iter().zip(last) {
                    assert!((a - b).abs() < 1.2, "{mood:?} jumps at {t}");
                }
                if still(mood, t) && still(mood, t - 0.005) {
                    let same = p.iter().zip(last).all(|(a, b)| (a - b).abs() < 1e-3);
                    assert!(same, "{mood:?} moves at {t} while resting");
                }
                last = p;
            }
        }
    }
}
