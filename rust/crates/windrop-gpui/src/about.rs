// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
//! Native About page. The update controls remain in the normal settings draft.
use super::*;
use std::sync::Arc;

#[allow(dead_code)]
mod feedback;
#[allow(dead_code)]
const SITE: &str = "https://github.com/AybarsBarut/Archura-Windrop";
pub(super) const REPO: &str = "https://github.com/AybarsBarut/Archura-Windrop";
const UPSTREAM_REPO: &str = "https://github.com/AybarsBarut/Archura-Windrop/blob/main/NOTICE.md";

fn url(path: &str) -> String {
    if path.starts_with("https://") {
        path.into()
    } else {
        format!("{REPO}{path}")
    }
}

fn tint(c: Rgba, base: u32, amount: f32) -> String {
    let c = c.blend(Rgba {
        a: amount,
        ..gpui::rgb(base)
    });
    // GPUI 0.2.2's SVG decoder uses the BGRA atlas (see skin::preview).
    let byte = |f: f32| (f * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.b), byte(c.g), byte(c.r))
}

fn landscape(accent: Rgba) -> String {
    include_str!("about/landscape.svg")
        .replace("var(--accent)", &tint(accent, 0, 0.))
        .replace("var(--gold)", &tint(accent, 0xffc487, 0.88))
        .replace("var(--pink)", &tint(accent, 0xf388bd, 0.82))
        .replace("var(--mid)", &tint(accent, 0x936bce, 0.48))
        .replace("var(--first)", &tint(accent, 0x9688eb, 0.24))
}

#[allow(dead_code)]
fn cat(accent: Rgba) -> String {
    include_str!("../../../../app/assets/cat-mark.svg")
        .replace(
            r#"viewBox="0 0 32 32" width="32" height="32""#,
            r#"viewBox="-6 -6 44 44" width="132" height="132""#,
        )
        .replace("#FFFFFF", &tint(accent, 0x121126, 0.72))
        .replace("#111111", "#ffffff")
}

struct Art {
    accent: Rgba,
    sunset: Arc<Image>,
    brand: Arc<Image>,
    github: Arc<Image>,
}
impl Art {
    fn current() -> Arc<Self> {
        thread_local! {static CACHE: std::cell::RefCell<Option<Arc<Art>>> = const {std::cell::RefCell::new(None)};}
        let accent = rgb(TEAL);
        CACHE.with_borrow_mut(|cache| {
            if cache.as_ref().is_none_or(|art| art.accent != accent) {
                let svg = |s: String| Arc::new(Image::from_bytes(ImageFormat::Svg, s.into_bytes()));
                let brand = Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    include_bytes!("../../../../app/assets/windrop.png").to_vec(),
                ));
                *cache = Some(Arc::new(Self {
                    accent,
                    sunset: svg(landscape(accent)),
                    brand,
                    github: svg(include_str!("about/github.svg").into()),
                }))
            }
            cache.as_ref().unwrap().clone()
        })
    }
    fn logo(&self, x: f32, y: f32, w: f32, github: bool) -> Div {
        let tile = at(x, y, w, w).rounded(px(w * 0.23)).overflow_hidden();
        if github {
            tile.bg(gpui::rgb(0x24272e))
                .child(img(self.github.clone()).size_full())
        } else {
            tile.bg(cat_tile(self.accent)).child(img(self.brand.clone()).size_full())
        }
    }
}

pub(super) fn cat_mark(x: f32, y: f32, w: f32) -> Div {
    Art::current().logo(x - w / 2., y - w / 2., w, false)
}

fn cat_tile(color: Rgba) -> Background {
    let mix = |base, a| color.blend(Rgba { a, ..gpui::rgb(base) });
    linear_gradient(
        135.,
        linear_color_stop(mix(0xffffff, 0.32), 0.),
        linear_color_stop(mix(0x001725, 0.21), 1.),
    )
}

// Normalized coordinates. Clip the liquid itself, not the mark: GPUI's
// rectangular overflow mask would otherwise leak outside the rounded tile.
fn water_span(x: f32, level: f32, phase: f32, still: bool) -> (f32, f32) {
    let r = 0.23;
    let d = (r - x.min(1. - x)).max(0.);
    let edge = r - (r * r - d * d).max(0.).sqrt();
    let ripple = if still { 0. } else {
        let amplitude = 0.022_f32.min(level.min(1. - level) * 0.45);
        amplitude * ((TAU * x - phase * 3.4).sin() + 0.26 * (2. * TAU * x + phase * 2.2).sin())
    };
    ((1. - level + ripple).clamp(edge, 1. - edge), 1. - edge)
}

pub(super) fn download_logo(
    x: f32, y: f32, w: f32, download: &motion::Download, still: bool, win: &Window,
) -> Div {
    let art = Art::current();
    let (fade, level, phase) = download.frame(Instant::now(), still);
    if !still && (fade < 1. || download.filling(level)) {
        win.request_animation_frame();
    }
    let accent = art.accent;
    let gray = accent.blend(Rgba { a: fade, ..gpui::rgb(0x82868c) });
    let mut tile = at(x, y, w, w).rounded(px(w * 0.23)).overflow_hidden()
        .bg(cat_tile(if level >= 1. { accent } else { gray }));
    if level > 0. && level < 1. {
        tile = tile.child(canvas(|_, _, _| (), move |bounds, _, win, _| {
            let mut path = PathBuilder::fill();
            const STEPS: usize = 80;
            let mut floor = [0.; STEPS + 1];
            for (i, bottom) in floor.iter_mut().enumerate() {
                let u = i as f32 / STEPS as f32;
                let (top, base) = water_span(u, level, phase, still);
                *bottom = base;
                let p = bounds.origin + point(px(w * u), px(w * top));
                if i == 0 { path.move_to(p); } else { path.line_to(p); }
            }
            for (i, base) in floor.iter().enumerate().rev() {
                path.line_to(bounds.origin + point(px(w * i as f32 / STEPS as f32), px(w * base)));
            }
            path.close();
            if let Ok(shape) = path.build() {
                win.paint_path(shape, cat_tile(accent));
            }
        }).absolute().size_full());
    }
    tile.child(img(art.brand.clone()).size_full())
}

#[::core::prelude::v1::test]
fn water_stays_in_tile_and_obeys_reduced_motion() {
    for i in 0..=100 {
        let x = i as f32 / 100.;
        let (top, bottom) = water_span(x, 0., 1., false);
        assert_eq!(top, bottom);
        assert_eq!(water_span(x, 0.5, 1., true).0, 0.5);
        let (top, bottom) = water_span(x, 1., 1., false);
        assert!((top + bottom - 1.).abs() < 0.0001);
    }
    assert_ne!(water_span(0., 0.5, 1., false), water_span(0., 0.5, 0., false));
}

fn link(d: Div, id: usize, path: &'static str, cx: &mut Context<Ui>) -> Stateful<Div> {
    click(d, id, cx, move |_, _, cx| cx.open_url(&url(path)))
}

fn project(art: &Art, github: bool, cx: &mut Context<Ui>) -> Div {
    let (id, title, domain, path, items) = if github {
        (
            926_010,
            "about.repo",
            "AybarsBarut/Archura-Windrop",
            "",
            [
                ("about.issues", "/issues"),
                ("about.talk", "/discussions"),
                ("about.release", "/releases"),
            ],
        )
    } else {
        (
            926_020,
            "GPL-2.0 License & Credits",
            "NOTICE.md",
            UPSTREAM_REPO,
            [
                ("LICENSE", "/blob/main/LICENSE"),
                ("CREDITS", "/blob/main/docs/CREDITS.md"),
                ("GPUI", "/blob/main/docs/GPUI.md"),
            ],
        )
    };
    let header = at(0., 0., 254., 58.)
        .child(art.logo(11., 12., 34., github))
        .child(strong(txt(54., 20., 166., L::t(title), 13., INK)))
        .child(txt(
            54.,
            38.,
            188.,
            domain,
            11.,
            if github { SUB } else { TEAL },
        ))
        .child(icon(234., 21., "\u{e8a7}", 11., SUB));
    let mut card = panel(if github { 282. } else { 16. }, 0., 254., 96., 8., CARD)
        .when(!github, |d| {
            d.child(
                at(0., 0., 252., 94.)
                    .rounded(px(skin::card_radius(8.)))
                    .bg(rgb(TINT))
                    .opacity(0.45),
            )
        })
        .child(link(header, id, path, cx))
        .child(at(12., 58., 228., 1.).bg(rgb(EDGE)));
    for (i, (key, path)) in items.into_iter().enumerate() {
        let name = if key.is_empty() {
            "GitHub Wiki".into()
        } else {
            L::t(key)
        };
        let action = center(42. + i as f32 * 84., 76., 84., name, 12., INK);
        card = card.child(link(action, id + i + 1, path, cx));
    }
    card
}

fn button_width(cx: &App, label: &str) -> f32 {
    forms::grid(pages::measure_text(cx, label, 12., FontWeight::SEMIBOLD) + 17.).clamp(64., 192.)
}

impl Ui {
    pub(super) fn about_header(&self, root: Div, top: &mut f32, win: &Window, cx: &mut Context<Self>) -> Div {
        let art = Art::current();
        let release = self.state.update_tag.clone();
        let status = if self.state.update_status.is_empty() {
            "Windows 10 / 11  ·  x64".into()
        } else {
            self.state.update_status.clone()
        };
        let status = thai::wrap(cx, status, 280., 12.);
        let detail = forms::height(cx, &status, 280.);
        let h = 112. + detail;
        let title = L::t(if release.is_some() || self.state.download.is_some() {
            "update.now"
        } else {
            "store.checkUpdates"
        });
        let w = button_width(cx, &title).max(92.);
        let notes = L::t("about.notes");
        let b = button_width(cx, &notes);
        let mut head = forms::surface(*top, h).overflow_hidden().child(
            at(280., h - 118., 240., 117.)
                .child(img(art.sunset.clone()).size_full())
                .opacity(0.65),
        );
        // One soft highlight on entry, no continuous rendering while idle.
        if !self.still && self.state.download.is_none() {
            head = head.child(
                at(10., 13., 62., 62.)
                    .rounded(px(16.))
                    .bg(rgb(TEAL))
                    .with_animation(
                        "about-highlight",
                        Animation::new(std::time::Duration::from_millis(1850)),
                        |d, t| d.opacity(0.16 * (0.5 - 0.5 * (t * TAU).cos())),
                    ),
            );
        }
        let (logo, action) = if let Some(d) = &self.state.download {
            (download_logo(16., 19., 50., d, self.still, win),
             button(80., h - 49., w, 32., L::t("update.now"), true).opacity(0.5).into_any_element())
        } else {
            (art.logo(16., 19., 50., false),
             click(button(80., h - 49., w, 32., title, true), 930, cx,
                move |s, _, _| s.dispatch(live::Action::Update(release.clone()))).into_any_element())
        };
        head = head
            .child(logo)
            .child(strong(txt(80., 29., 172., "Archura Windrop", 19., INK)))
            .child(txt(256., 31., 140., windrop_core::APP_VERSION, 12., SUB))
            .child(forms::note(80., 47., 280., detail, status))
            .child(action)
            .child(link(
                button(88. + w, h - 49., b, 32., notes, false),
                926_001,
                "/blob/main/CHANGELOG.md",
                cx,
            ));
        *top += h + forms::GAP;
        let cards = at(0., *top, forms::WIDTH, 96.)
            .child(project(&art, false, cx))
            .child(project(&art, true, cx));
        *top += 96. + forms::GAP;
        root.child(head).child(cards)
    }

    pub(super) fn update_heading(&self, cx: &mut Context<Self>) -> forms::Group {
        let mut checks = forms::Group::new();
        let arrow = if self.prefs.updates_expanded {
            "\u{e70e}"
        } else {
            "\u{e70d}"
        };
        let mut row = at(16., 0., 520., 48.)
            .child(icon(24., 24., "\u{e713}", 15., SUB))
            .child(strong(txt(42., 24., 164., L::t("about.updates"), 13., INK)))
            .child(icon(496., 24., arrow, 11., SUB));
        if !self.prefs.updates_expanded {
            let mut end = 474.;
            for (i, key) in [(8, "set.previewUpdates"), (7, "set.checkUpdates")] {
                if self.options.get(i) == Some(&true) {
                    let t = L::t(key);
                    let w = pages::measure_text(cx, &t, 11., FontWeight::NORMAL).ceil() + 3.;
                    if end - w >= 200. {
                        row = row.child(txt(end - w, 24., w, t, 11., SUB));
                        end -= w + 12.;
                    }
                }
            }
        }
        checks.append(
            48.,
            click(row, 926_040, cx, |s, _, _| s.prefs.updates_expanded ^= true),
        );
        checks
    }

    pub(super) fn about_support(
        &self,
        mut root: Div,
        top: &mut f32,
        cx: &mut Context<Self>,
    ) -> Div {
        use self::Action::*;
        let support = [
            (
                "\u{e7ba}",
                "about.bug",
                "about.bugHint",
                "about.bugSend",
                Feedback,
            ),
            (
                "\u{e9d9}",
                "about.report",
                "about.reportHint",
                "tray.report",
                Report,
            ),
            (
                "\u{e8f1}",
                "about.logs",
                "about.logsHint",
                "about.capture",
                Logs,
            ),
        ];
        let credits = [
            (
                "\u{e8a5}",
                "about.license",
                "about.licenseHint",
                "about.see",
                Open("/blob/main/LICENSE"),
            ),
            (
                "\u{e81e}",
                "about.third",
                "about.thirdHint",
                "about.notices",
                Open("/blob/main/docs/CREDITS.md"),
            ),
        ];
        let mut id = 926_050;
        for (heading, rows) in [
            ("about.support", support.as_slice()),
            ("about.open", credits.as_slice()),
        ] {
            root = root.child(strong(txt(18., *top + 17., 480., L::t(heading), 14., INK)));
            *top += 38.;
            let mut group = forms::Group::new();
            for &(glyph, title, hint, key, action) in rows {
                let desc = L::t(hint);
                let label = L::t(key);
                let w = button_width(cx, &label);
                let x = forms::END - w;
                let width = x - 74.;
                let desc = thai::wrap(cx, desc, width, 12.);
                let detail = forms::height(cx, &desc, width);
                let h = 44. + detail;
                let y = h / 2. - 16.;
                let row = div()
                    .when(group.height > 0., |d| d.child(forms::rule(32., 0.)))
                    .child(icon(40., h / 2., glyph, 16., SUB))
                    .child(strong(txt(60., 21., width, L::t(title), 13., INK)))
                    .child(forms::note(60., 33., width, detail, desc))
                    .child(click(
                        button(x, y, w, 32., label, false),
                        id + 1,
                        cx,
                        move |s, w, cx| action.run(s, w, cx),
                    ));
                group.append(h, row);
                id += 2;
            }
            root = group.place(root, top);
        }
        root = root.child(Art::current().logo(18., *top + 3., 20., false));
        let mut left = 48.;
        for (key, path) in [
            ("about.privacy", "/blob/main/docs/PRIVACY.md"),
            ("about.cards", "/blob/main/docs/COMPATIBILITY.md"),
        ] {
            let name = L::t(key);
            let w = button_width(cx, &name);
            root = root.child(link(txt(left, *top + 13., w, name, 12., SUB), id, path, cx));
            left += w;
            id += 1;
        }
        *top += 38.;
        root.h(px(*top + 12.)).flex_shrink_0()
    }
}

#[derive(Clone, Copy)]
enum Action {
    Feedback,
    Report,
    Logs,
    Open(&'static str),
}
impl Action {
    fn run(self, s: &mut Ui, _w: &mut Window, cx: &mut Context<Ui>) {
        match self {
            Self::Open(path) => cx.open_url(&url(path)),
            _ if s.demo || s.live.is_none() => s.prefs.message = L::t("about.demo"),
            Self::Feedback => cx.open_url(&url("/issues/new")),
            Self::Report => s.dispatch(live::Action::Report),
            Self::Logs => s.prefs.message = L::t(launch_logs()),
        }
    }
}

// Use the same installed collector as the Start menu; never resolve scripts
// relative to a dragged file or the process working directory.
fn launch_logs() -> &'static str {
    let Ok(exe) = std::env::current_exe() else {
        return "report.missing";
    };
    let script = exe.with_file_name("report.cmd");
    if !script.is_file() || !exe.with_file_name("report.ps1").is_file() {
        return "report.missing";
    }
    let mut cmd = std::process::Command::new(&script);
    if let Some(dir) = script.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    if cmd.spawn().is_ok() {
        "about.started"
    } else {
        "about.failed"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn theme_assets_have_resolved_colors_and_archura_mark() {
        let teal = gpui::rgb(TEAL);
        let rose = gpui::rgb(0xfb7185);
        assert_ne!(landscape(teal), landscape(rose));
        assert!(!landscape(teal).contains("var("));
        let svg = cat(teal);
        assert!(svg.contains("viewBox=\"-6 -6 44 44\""));
        assert!(svg.contains("#ffffff"));
        assert_ne!(svg, cat(rose));
    }

    #[::core::prelude::v1::test]
    fn repo_and_upstream_links_are_not_rewritten() {
        for target in [SITE, UPSTREAM_REPO] {
            assert_eq!(url(target), target);
        }
        assert_eq!(url("/wiki"), format!("{REPO}/wiki"));
        assert_eq!(url(""), REPO);
    }
}
