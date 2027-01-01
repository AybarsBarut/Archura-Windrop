// SPDX-License-Identifier: GPL-2.0-only
use serde_json::Value;
use std::{collections::HashMap, time::Instant};

pub fn enabled() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SystemParametersInfoW(action: u32, param: u32, out: *mut i32, flags: u32) -> i32;
        }
        let mut yes = 1;
        // SPI_GETCLIENTAREAANIMATION reads a BOOL, no system setting is changed.
        unsafe {
            SystemParametersInfoW(0x1042, 0, &mut yes, 0);
        }
        yes != 0
    }
    #[cfg(not(windows))]
    {
        true
    }
}
pub fn ease(u: f32) -> f32 {
    let look = super::parts::motion_look();
    let v = super::placement::fluent((u * look.speed).min(1.), true);
    if look.steps == 0 { v } else { (v * f32::from(look.steps)).floor() / f32::from(look.steps) }
}
pub fn breathe(t: f32) -> f32 {
    1.02 - 0.08 * (std::f32::consts::TAU * t / 2.4).cos()
}
#[derive(Clone)]
struct Track {
    velocity: f32,
    since: Instant,
    from: f32,
    to: f32,
}
impl Track {
    // Cubic Hermite with zero terminal speed. Preserve the current speed on
    // each packet instead of restarting a linear ramp at every notification.
    const SPAN: f32 = 0.24;
    fn sample(&self, now: Instant) -> (f32, f32) {
        let t = (now.saturating_duration_since(self.since).as_secs_f32() / Self::SPAN).min(1.);
        if t >= 1. { return (self.to, 0.); }
        let gap = self.to - self.from;
        let m = self.velocity * Self::SPAN;
        let u = 1. - t;
        let value = self.from + gap * t * t * (3. - 2. * t) + m * t * u * u;
        let speed = (6. * gap * t * u + m * u * (1. - 3. * t)) / Self::SPAN;
        (value.clamp(self.from, self.to), speed.max(0.))
    }
    fn at(&self, now: Instant) -> f32 {
        self.sample(now).0
    }
    fn aim(&mut self, to: f32, now: Instant) {
        if self.to == to { return; }
        let (from, velocity) = if to < self.to { (to, 0.) } else { self.sample(now) };
        self.from = from;
        self.velocity = velocity.min(3. * (to - from) / Self::SPAN);
        self.to = to;
        self.since = now;
    }
}
// Reuse the radar's velocity-preserving interpolation. Never block verification
// or installer launch for the fade, even on a fast local mirror.
#[derive(Clone)]
pub struct Download {
    pub tag: String,
    pub finished: bool,
    start: Instant,
    fill: Track,
}
impl Download {
    const FADE: std::time::Duration = std::time::Duration::from_millis(260);
    pub fn new(tag: String, now: Instant) -> Self {
        Self {
            tag,
            start: now,
            finished: false,
            fill: Track { velocity: 0., since: now, from: 0., to: 0. },
        }
    }
    pub fn aim(&mut self, percent: u8, now: Instant) {
        self.fill.aim(percent.min(100) as f32 / 100., now.max(self.start + Self::FADE));
    }
    pub fn frame(&self, now: Instant, still: bool) -> (f32, f32, f32) {
        if still { return (1., self.fill.to, 0.); }
        let t = now.saturating_duration_since(self.start).as_secs_f32();
        let u = (t / Self::FADE.as_secs_f32()).min(1.);
        (u * u * (3. - 2. * u), self.fill.at(now), t)
    }
    pub fn filling(&self, level: f32) -> bool {
        self.fill.to > 0. && level < 1.
    }
    pub fn settled(&self, now: Instant) -> bool {
        self.finished && self.fill.at(now) >= 1.
    }
}
#[test]
fn download_fades_before_filling_and_resets_on_fallback() {
    let start = Instant::now();
    let at = |ms| start + std::time::Duration::from_millis(ms);
    let mut d = Download::new(String::new(), start);
    d.aim(50, at(10));
    assert_eq!(d.frame(at(130), false), (0.5, 0., 0.13));
    assert_eq!(d.frame(at(130), true).1, 0.5);
    assert!((0.0..0.5).contains(&d.frame(at(380), false).1));
    assert_eq!(d.frame(at(510), false).1, 0.5);
    d.aim(0, at(520));
    assert_eq!(d.frame(at(520), false).1, 0.);
    d.aim(100, at(530));
    d.finished = true;
    assert!(!d.settled(at(540)));
    assert!(d.settled(at(800)));
}
#[derive(Clone)]
pub struct Peer {
    pub completed: Instant,
    done: bool,
    position_start: Instant,
    from: (f32, f32),
    to: (f32, f32),
    pub born: Instant,
    pub offer: Instant,
    id: String,
    hover: Track,
    rx: Track,
    tx: Track,
}
// Interpolate the bearing, not the chord: the avatar stays on the guide
// even when a second roster update interrupts the first animation.
fn on_arc(from: (f32, f32), to: (f32, f32), t: f32, r: f32) -> (f32, f32) {
    if from == to || t >= 1. { return (to.0 * r, to.1 * r); }
    let cross = from.0 * to.1 - from.1 * to.0;
    let dot = from.0 * to.0 + from.1 * to.1;
    let (dy, dx) = (from.1.atan2(from.0) + cross.atan2(dot) * t).sin_cos();
    (r * dx, r * dy)
}

impl Peer {
    pub fn hover(&mut self, on: bool) {
        let now = Instant::now();
        let to = if on { 1. } else { 0. };
        if self.hover.to != to {
            self.hover = Track {
                velocity: 0.,
                since: now,
                from: self.hover_at(now),
                to,
            };
        }
    }
    fn hover_at(&self, now: Instant) -> f32 {
        let h = &self.hover;
        h.from + (h.to - h.from) * (now.duration_since(h.since).as_secs_f32() / 0.15).min(1.)
    }
    pub fn highlight(&self, still: bool) -> f32 {
        if still {
            self.hover.to
        } else {
            self.hover_at(Instant::now())
        }
    }
    pub fn grow(&self, still: bool) -> f32 {
        if still {
            1.
        } else {
            1. + 0.045 * self.highlight(false)
        }
    }
    pub fn moving(&self) -> bool {
        (self.from != self.to && self.position_start.elapsed().as_secs_f32() < 0.22)
            || self.born.elapsed().as_secs_f32() < 0.2
            || (!self.id.is_empty() && self.offer.elapsed().as_secs_f32() < 0.22)
            || self.rx.since.elapsed().as_secs_f32() < 0.25
            || self.tx.since.elapsed().as_secs_f32() < 0.25
            || self.hover.since.elapsed().as_secs_f32() < 0.15
            || (self.done && self.completed.elapsed().as_secs_f32() < 0.78)
    }

    pub fn position(&self, r: f32, still: bool) -> (f32, f32) {
        let p = if still {
            1.
        } else {
            ease(self.position_start.elapsed().as_secs_f32() / 0.22)
        };
        on_arc(self.from, self.to, p, r)
    }

    pub fn value(&self, rx: bool, still: bool) -> f32 {
        let track = if rx { &self.rx } else { &self.tx };
        if still {
            track.to
        } else {
            track.at(Instant::now())
        }
    }
}
pub type Tracks = HashMap<String, Peer>;
pub fn sync(tracks: &mut Tracks, devices: &[Value]) {
    let now = Instant::now();
    tracks.retain(|id, _| devices.iter().any(|v| v["id"] == id.as_str()));
    for (i, v) in devices.iter().enumerate() {
        let target = crate::radar::node(i, devices.len(), 1.);
        let new = || Track {
            velocity: 0.,
            since: now,
            from: 0.,
            to: 0.,
        };
        let p = tracks
            .entry(v["id"].as_str().unwrap_or("").into())
            .or_insert_with(|| Peer {
                born: now,
                completed: now,
                done: false,
                position_start: now,
                from: target,
                to: target,
                offer: now,
                id: String::new(),
                hover: new(),
                rx: new(),
                tx: new(),
            });
        if target != p.to {
            p.from = p.position(1., false);
            p.to = target;
            p.position_start = now
        }
        let done = v["state"] == "sent";
        if done && !p.done {
            p.completed = now
        }
        p.done = done;
        let req = v["ask"]["id"].as_str().unwrap_or("");
        if p.id != req {
            p.offer = now;
            p.id = req.into();
            p.rx = new()
        }
        let progress = |v: &Value| v.as_f64().unwrap_or(0.).clamp(0., 1.) as f32;
        p.rx.aim(progress(&v["ask"]["progress"]), now);
        p.tx.aim(progress(&v["progress"]), now);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uneven_progress_maintains_velocity_without_overshoot() {
        let start = Instant::now();
        let mut a = Track { from: 0., to: 0.04, velocity: 0., since: start };
        let mut previous = 0.;
        for ms in 1..=1000 {
            let at = start + std::time::Duration::from_millis(ms);
            let (value, velocity) = a.sample(at);
            if matches!(ms, 95 | 215 | 274 | 401 | 550 | 707) {
                a.aim(if ms == 707 { 1. } else { a.to + 0.16 }, at);
                assert_eq!(a.at(at), value);
                assert!((a.sample(at).1 - velocity).abs() < 1e-5);
            }
            assert!(value >= previous - 1e-6 && value <= a.to);
            previous = value;
        }
        assert_eq!(previous, 1.);
    }
    #[test]
    fn roster_changes_stay_on_the_outer_guide() {
        let mut from = crate::radar::node(0,1,1.);
        for n in 1..=8 {
            for i in 0..n {
                let to = crate::radar::node(i,n,1.);
                for step in 0..=60 {
                    let (x,y) = on_arc(from,to,step as f32/60.,128.);
                    assert!((x.hypot(y) - 128.).abs() < 0.001);
                }
                from = on_arc(from,to,0.43,1.);
            }
        }
    }
    #[test]
    fn monotone_retarget() {
        let t = Instant::now();
        let mut a = Track {
            velocity: 0.,
            since: t,
            from: 0.,
            to: 0.4,
        };
        let next = t + std::time::Duration::from_millis(80);
        let before = a.at(next);
        a.aim(0.9, next);
        assert_eq!(before, a.at(next));
        assert!(before > 0. && before < 0.4);
        for n in 1..500 {
            let v = a.at(next + std::time::Duration::from_millis(n));
            assert!(v >= before && v <= 0.9);
        }
        a.aim(0., next);
        assert_eq!(a.at(next), 0.);
    }
}

// A scene owns its clocks. Changes to a transfer must not restart the radar.
#[derive(Clone, Default)]
pub struct Scene {
    pub deadline: Option<Instant>,
    mode: Option<usize>,
    switched: Option<Instant>,
    last_frame: Option<Instant>,
    phase: f32,
}
impl Scene {
    pub fn sample(
        &mut self,
        now: Instant,
        mode: usize,
        ready: bool,
        still: bool,
    ) -> (f32, Option<f32>) {
        if self.mode.replace(mode).is_some_and(|m| m != mode) {
            self.switched = Some(now)
        }
        if still {
            self.switched = None;
        }
        let age = |t| now.duration_since(t).as_secs_f32();
        let fade = self.switched.map_or(1., |t| ease(age(t) / 0.22));
        if still || mode != 0 {
            self.last_frame = None;
            return (fade, None);
        }
        // Pause in place through file dialogs, focus loss and stalled frames.
        // A delayed redraw must never jump to a different part of the breath.
        let last = self.last_frame.take();
        if ready {
            if let Some(prev) = last {
                self.phase = (self.phase + age(prev).min(0.05)) % 3.6;
            }
            self.last_frame = Some(now);
        }
        (fade, Some(self.phase))
    }
}
pub fn breath(t: f32) -> f32 {
    let t = t * super::parts::motion_look().pulse;
    (1. - (std::f32::consts::TAU * t / 3.6).cos()) * 0.5
}
// RadarView.Breathe (3.2.0): one SineEase InOut clock, 1.8 s each way.
// Only the accent behind the 58 px hub scales, never the icon or its border.
pub struct HubBreath {
    pub radius: f32,
    pub alpha: f32,
}
pub fn hub_breath(t: f32, dark: bool) -> HubBreath {
    let phase = breath(t);
    let subtle = if dark { 0.16 } else { 0.11 };
    HubBreath {
        radius: (29. + 14.) * (0.86 + 0.28 * phase),
        alpha: subtle * (0.95 - 0.60 * phase),
    }
}
pub fn peer_pop(t: f32) -> f32 {
    1. + 0.1
        * if t < 0.14 {
            ease(t / 0.14)
        } else {
            1. - ease((t - 0.14) / 0.32)
        }
}
#[cfg(test)]
mod timing {
    use super::*;
    #[test]
    fn wpf_keyframes() {
        for (time, radius, opacity) in [
            (0., 36.98, 0.95),
            (0.9, 43., 0.65),
            (1.8, 49.02, 0.35),
            (2.7, 43., 0.65),
            (3.6, 36.98, 0.95),
        ] {
            for (dark, subtle) in [(false, 0.11), (true, 0.16)] {
                let frame = hub_breath(time, dark);
                assert!((frame.radius - radius).abs() < 0.001);
                assert!((frame.alpha - opacity * subtle).abs() < 0.0001);
            }
        }
        assert_eq!([breath(0.), breath(1.8), breath(3.6)], [0., 1., 0.]);
        assert_eq!(
            [peer_pop(0.), peer_pop(0.14), peer_pop(0.46)],
            [1., 1.1, 1.]
        );
    }
    #[test]
    fn pause_and_focus_changes_preserve_phase() {
        let mut scene = Scene::default();
        let t = Instant::now();
        let mut at = |ms, mode, on, still| {
            scene.sample(t + std::time::Duration::from_millis(ms), mode, on, still)
        };
        assert_eq!(at(0, 0, true, false), (1., Some(0.)));
        assert_eq!(at(32, 0, true, false).1, Some(0.032));
        assert_eq!(at(40, 0, false, false).1, Some(0.032));
        assert_eq!(at(5000, 0, true, false).1, Some(0.032));
        let held = at(9000, 0, true, false).1.unwrap();
        assert!((held - 0.082).abs() < 1e-5);
        assert_eq!(at(9010, 1, true, false), (0., None));
        assert_eq!(at(9040, 0, true, false), (0., Some(held)));
        assert_eq!(at(9260, 0, true, true), (1., None));
    }
}

// SmoothScroll.cs: target accumulates wheel notches, not intermediate frames.
use super::Ui;
use gpui::{Context, ScrollDelta, ScrollHandle, ScrollEvent, Window, point, px};
#[derive(Clone, Copy)]
pub(super) struct Pan {
    pub dy: f32,
    pub speed: f32,
    pub generation: u64,
}

#[derive(Clone, Copy)]
struct Finger {
    generation: u64,
    target: f32,
    velocity: f32,
}
impl Finger {
    fn frame(&mut self, from: f32, max: f32, dt: f32) -> (f32, bool) {
        // Integrate exponential deceleration and a short follow filter together.
        // Exact solution keeps fling distances equal on 60 and 120 Hz displays.
        const DECAY: f32 = 0.175;
        const FOLLOW: f32 = 0.023;
        let coast = (-dt / DECAY).exp();
        let follow = (-dt / FOLLOW).exp();
        let distance = self.velocity * DECAY;
        let next = self.target + (from - self.target) * follow
            + distance * (1. - follow - (coast - follow) * DECAY / (DECAY - FOLLOW));
        let target = self.target + distance * (1. - coast);
        self.target = target.clamp(0., max);
        self.velocity = if target != self.target { 0. } else { self.velocity * coast };
        let next = next.clamp(0., max);
        if self.velocity.abs() < 5. && (self.target - next).abs() < 0.2 {
            (self.target, true)
        } else {
            (next, false)
        }
    }
}

#[test]
fn finger_coasts_by_time_and_stops_at_edges() {
    let at = |hz: i32| {
        let mut f = Finger { generation: 1, target: 100., velocity: 850. };
        let mut y = 80.;
        for _ in 0..hz / 2 {
            let (next, _) = f.frame(y, 600., 1. / hz as f32);
            assert!(next >= y);
            y = next;
        }
        y
    };
    assert!((at(60) - at(120)).abs() < 0.02);
    assert!((220.0..249.).contains(&at(60)));
    let mut f = Finger { generation: 1, target: 100., velocity: 2000. };
    assert_eq!(f.frame(100., 100., 0.016), (100., true));
    f.velocity = -2000.;
    assert_eq!(f.frame(0., 0., 0.016), (0., true));
}

#[derive(Clone, Default)]
pub struct Glide {
    finger: Option<Finger>,
    target: Option<f32>,
    last: Option<Instant>,
}
fn travel(from: f32, to: f32, dt: f32) -> f32 {
    if (to - from).abs() < 0.5 {
        to
    } else {
        from + (to - from) * (1. - (-dt.clamp(0., 0.1) / 0.07).exp())
    }
}
fn lines() -> f32 {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn SystemParametersInfoW(action: u32, param: u32, out: *mut i32, flags: u32) -> i32;
        }
        let mut n = 3;
        unsafe {
            SystemParametersInfoW(0x0068, 0, &mut n, 0);
        }
        (n as u32).max(1) as f32
    }
    #[cfg(not(windows))]
    {
        3.
    }
}
impl Glide {
    fn steer(
        &mut self,
        h: &ScrollHandle,
        event: &ScrollEvent,
        still: bool,
        cx: &mut Context<Ui>,
    ) {
        let max = f32::from(h.max_offset().y).max(0.);
        #[cfg(windows)]
        let pan = super::touch::pan_delta();
        #[cfg(not(windows))]
        let pan: Option<Pan> = None;
        if let Some(pan) = pan {
            if max == 0. { return; }
            cx.stop_propagation();
            let from = -f32::from(h.offset().y);
            let prior = self.finger.filter(|f| f.generation == pan.generation);
            let target = (prior.map_or(from, |f| f.target) - pan.dy).clamp(0., max);
            if still {
                *self = Self::default();
                h.set_offset(point(px(0.), px(-target)));
            } else {
                if prior.is_none() { self.last = None; }
                self.target = None;
                self.finger = Some(Finger { generation: pan.generation, target, velocity: -pan.speed });
            }
            cx.notify();
            return;
        }
        let delta = match event.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y),
            ScrollDelta::Lines(p) => p.y / lines() * 40.,
        };
        if max == 0. || delta == 0. {
            return;
        }
        cx.stop_propagation();
        if self.finger.take().is_some() { self.last = None; }
        let from = self.target.unwrap_or_else(|| -f32::from(h.offset().y));
        let target = (from - delta).clamp(0., max);
        if still {
            *self = Self::default();
            h.set_offset(point(px(0.), px(-target)));
        } else {
            self.target = Some(target);
        }
        cx.notify();
    }
    pub fn tick(&mut self, h: &ScrollHandle, w: &Window) {
        if self.target.is_none() && self.finger.is_none() { return; }
        let now = Instant::now();
        let dt = self
            .last
            .replace(now)
            .map_or(1. / 60., |last| now.duration_since(last).as_secs_f32());
        let max = f32::from(h.max_offset().y).max(0.);
        if let Some(finger) = &mut self.finger {
            #[cfg(windows)]
            if finger.generation != super::touch::generation() {
                *self = Self::default();
                return;
            }
            let (next, done) = finger.frame(-f32::from(h.offset().y), max, dt.min(0.1));
            h.set_offset(point(px(0.), px(-next)));
            if done { *self = Self::default(); } else { w.request_animation_frame(); }
            return;
        }
        let Some(to) = self.target else { return };
        let to = to.min(max);
        let next = travel(-f32::from(h.offset().y), to, dt);
        h.set_offset(point(px(0.), px(-next)));
        if next == to {
            *self = Self::default()
        } else {
            self.target = Some(to);
            w.request_animation_frame();
        }
    }
}
impl Ui {
    pub fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.glide.steer(&self.scroll, e, self.still, cx);
    }
    pub fn wheel_peer(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.peer_glide.steer(&self.peers, e, self.still, cx);
    }
}
#[test]
fn glide_refresh_rate_and_reversal() {
    let at = |hz: i32| (0..hz / 10).fold(0., |x, _| travel(x, 120., 1. / hz as f32));
    assert!((at(60) - at(120)).abs() < 0.001);
    assert!((at(60) - travel(0., 120., 1.)).abs() < 0.001);
    let back = travel(at(60), 0., 1. / 60.);
    assert!(back > 0. && back < at(60));
    assert_eq!(travel(0.49, 0., 0.01), 0.);
}

/// Retarget the indicator from its current position on a second click.
/// Snapshots and reduced-motion windows need no frame callbacks.
#[derive(Clone, Copy)]
struct Slide {
    duration: f32,
    from: f32,
    to: f32,
    start: Instant,
}
impl Slide {
    fn at(self, now: Instant) -> f32 {
        let t = now.duration_since(self.start).as_secs_f32() / self.duration;
        if t >= 1. {
            self.to
        } else {
            self.from + (self.to - self.from) * super::placement::bezier(t, (0.16, 1., 0.3, 1.))
        }
    }
    fn sample(&mut self, now: Instant, to: f32, duration: f32, still: bool) -> f32 {
        if still {
            self.from = to;
            self.to = to;
            return to;
        }
        if self.to != to {
            self.from = self.at(now);
            self.to = to;
            self.duration = duration;
            self.start = now;
        }
        self.at(now)
    }
}
pub fn slide(
    w: &mut Window,
    cx: &mut gpui::App,
    key: impl Into<gpui::ElementId>,
    to: f32,
    still: bool,
) -> f32 {
    glide_to(w, cx, key, to, still, 0.18)
}
pub fn glide_to(
    w: &mut Window,
    cx: &mut gpui::App,
    key: impl Into<gpui::ElementId>,
    to: f32,
    still: bool,
    duration: f32,
) -> f32 {
    let now = Instant::now();
    let state = w.use_keyed_state(key, cx, |_, _| {
        std::cell::Cell::new(Slide {
            duration,
            from: to,
            to,
            start: now,
        })
    });
    let state = state.read(cx);
    let mut slide = state.get();
    let pos = slide.sample(now, to, duration, still);
    state.set(slide);
    if pos != to {
        w.request_animation_frame()
    }
    pos
}
/// Surface and content opacities for an expanding popup menu at normalized
/// progress `p` in `0..=1`. The surface reaches full opacity first so a
/// translucent panel never lets its drop shadow bleed through the interior.
pub fn popup_alphas(p: f32) -> (f32, f32) {
    let p = p.clamp(0., 1.);
    let s = (p / 0.55).min(1.);
    let surface = s * s * (3. - 2. * s);
    let c = ((p - 0.08) / 0.92).clamp(0., 1.);
    let content = c * c * (3. - 2. * c);
    (surface, content)
}
/// Elevation shadows synchronized with a popup's progress `p` in `0..=1`.
/// Stays completely invisible while the surface is still becoming opaque
/// (`p <= 0.18`), then blooms softly outward to avoid the 1-frame dark shadow
/// flash GPUI produces when `.shadow_lg()` is paired with `.opacity()`.
pub fn popup_shadow(p: f32) -> Vec<gpui::BoxShadow> {
    let t = ((p.clamp(0., 1.) - 0.18) / 0.82).clamp(0., 1.);
    if t <= 0.001 {
        return Vec::new();
    }
    if let Some(own) = super::parts::popup_shadow(t * t) {
        return own;
    }
    let k = t * t;
    let dark = super::skin::style().dark;
    let (key_a, amb_a) = if dark { (0.28, 0.14) } else { (0.11, 0.05) };
    vec![
        gpui::BoxShadow {
            inset: false,
            color: gpui::hsla(0., 0., 0., key_a * k),
            offset: gpui::point(gpui::px(0.), gpui::px(2. + 6. * k)),
            blur_radius: gpui::px(8. + 12. * k),
            spread_radius: gpui::px(0.),
        },
        gpui::BoxShadow {
            inset: false,
            color: gpui::hsla(0., 0., 0., amb_a * k),
            offset: gpui::point(gpui::px(0.), gpui::px(1. + k)),
            blur_radius: gpui::px(2. + 4. * k),
            spread_radius: gpui::px(0.),
        },
    ]
}
#[test]
fn indicator_retarget_and_reduced_motion() {
    let now = Instant::now();
    let ms = |n| now + std::time::Duration::from_millis(n);
    let mut s = Slide {
        duration: 0.18,
        from: 0.,
        to: 0.,
        start: now,
    };
    assert_eq!(s.sample(now, 112., 0.18, false), 0.);
    let mid = s.at(ms(65));
    assert!(mid > 0. && mid < 112.);
    assert_eq!(s.sample(ms(65), 56., 0.18, false), mid);
    assert_eq!(s.sample(ms(245), 56., 0.18, false), 56.);
    assert_eq!(s.sample(ms(250), 0., 0.18, true), 0.);
    assert_eq!(s.at(ms(260)), 0.);
}
#[test]
fn popup_shadow_waits_for_surface_before_blooming() {
    assert!(popup_shadow(0.0).is_empty());
    assert!(popup_shadow(0.18).is_empty());
    let mid = popup_shadow(0.6);
    let full = popup_shadow(1.0);
    assert_eq!(mid.len(), 2);
    assert_eq!(full.len(), 2);
    assert!(mid[0].color.a > 0. && mid[0].color.a < full[0].color.a);
    let (s_early, c_early) = popup_alphas(0.3);
    assert!(s_early > c_early && s_early > 0.5);
    assert_eq!(popup_alphas(1.0), (1., 1.));
}

/// This smoke test only renders the in-memory demo: no radio, files or shell
/// registration. Run separately, because GPUI owns the Windows message loop.
#[test]
#[ignore = "requires a Windows desktop"]
fn native_idle_and_feedback() {
    use std::time::Duration;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        PostMessageW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    };
    gpui_platform::application().run(|cx| {
        let mut ui = Ui::new(&["qa".into(), "--demo".into()]);
        ui.still = false;
        ui.open(crate::Main, cx);
        let handle = cx
            .windows()
            .into_iter()
            .find(|h| h.downcast::<Ui>().is_some())
            .unwrap();
        let window = handle.downcast::<Ui>().unwrap();
        cx.activate(true);
        cx.spawn(async move |cx| {
            let timer = cx.background_executor().clone();
            timer.timer(Duration::from_millis(5100)).await;
            let count = window.read_with(cx, |s, _| s.render_count).unwrap();
            timer.timer(Duration::from_millis(550)).await;
            let active = window.read_with(cx, |s, _| s.render_count).unwrap();
            println!("42% transfer renders: {} in 550ms", active - count);
            assert!(active - count >= 3);
            window.update(cx, |s, _, cx| {
                s.state.devices[1]["busy"] = false.into();
                s.offline = true; // neither listening nor transferring
                cx.notify();
            }).unwrap();
            timer.timer(Duration::from_millis(350)).await;
            let count = window.read_with(cx, |s, _| s.render_count).unwrap();
            timer.timer(Duration::from_millis(550)).await;
            let idle = window.read_with(cx, |s, _| s.render_count).unwrap();
            println!("idle renders: {} in 550ms", idle - count);
            assert!(idle - count <= 2);
            let (hwnd, dpi) = handle
                .update(cx, |_, w, _| {
                    (crate::placement::handle(w), w.scale_factor())
                })
                .unwrap();
            let send = |msg, button, x: f32, y: f32| {
                let pos = (x * dpi).round() as isize | (((y * dpi).round() as isize) << 16);
                assert_ne!(unsafe { PostMessageW(hwnd as _, msg, button, pos) }, 0);
            };
            send(WM_MOUSEMOVE, 0, 368., 351.);
            timer.timer(Duration::from_millis(350)).await;
            let hover = window
                .read_with(cx, |s, _| s.tracks["mac"].highlight(false))
                .unwrap();
            println!("hover: {hover}");
            assert_eq!(hover, 1.);
            // The demo test source supplies the same GPUI payload type as a
            // file drag, without sending any paths to another application.
            send(WM_MOUSEMOVE, 0, 78., 120.);
            send(WM_LBUTTONDOWN, 1, 78., 120.);
            timer.timer(Duration::from_millis(150)).await;
            send(WM_MOUSEMOVE, 1, 92., 126.);
            timer.timer(Duration::from_millis(150)).await;
            send(WM_MOUSEMOVE, 1, 176., 460.);
            timer.timer(Duration::from_millis(200)).await;
            assert!(handle.update(cx, |_, _, cx| cx.has_active_drag()).unwrap());
            println!("drag entered");
            timer.timer(Duration::from_millis(1800)).await;
            send(WM_LBUTTONUP, 0, 176., 460.);
            timer.timer(Duration::from_millis(200)).await;
            assert!(!handle.update(cx, |_, _, cx| cx.has_active_drag()).unwrap());
            println!("drag cleared");
            timer.timer(Duration::from_millis(400)).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
