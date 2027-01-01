// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
use super::*;
use windrop_contracts::plugin_manifest::permissions;
use windrop_core::{l10n::L, modules::Modules};
use serde_json::{Value, json};

#[derive(Default, Clone)]
pub struct Shop {
    pub fields: module_fields::Fields,
    pub pending: Option<Vec<String>>,
    category: usize,
}
impl Shop {
    pub(super) fn select_protocol_category(&mut self) {
        self.category = CATS
            .iter()
            .position(|(cat, _)| *cat == "protocol")
            .unwrap_or(0);
    }
}
const CATS: [(&str, &str); 6] = [
    ("", "store.cat.all"),
    ("ui", "store.cat.ui"),
    ("protocol", "store.cat.protocol"),
    ("account", "store.cat.account"),
    ("integration", "store.cat.integration"),
    ("tool", "store.cat.tool"),
];
fn items(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn strings(v: &Value) -> Vec<String> {
    items(v)
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
// Unlike a one-line label, the body determines the card height. Measure
// with the same font, line height and available width as the rendered text.
fn card_text(cx: &App, y: f32, width: f32, value: String, size: f32) -> (Div, f32) {
    let value = thai::wrap(cx, value, width, size);
    let h = module_fields::wrapped_height(cx, &value, width, size);
    let body = at(31., y, width, h)
        .text_size(px(size * fonts::arabic_scale(&value)))
        .line_height(px(size + 5.))
        .text_color(rgb(SUB))
        .child(value);
    (body, h)
}
fn text_width(t: &str, size: f32) -> f32 {
    t.chars()
        .map(|c| if (c as u32) >= 0x2E80 { size } else { 0.55 * size })
        .sum()
}
fn button_w(t: &str) -> f32 {
    text_width(t, 12.) + 16.
}
/// Category chips, wrapping when a language needs the room. Returns where the list starts.
fn category_row(
    mut d: Div, mut y: f32, cx: &mut Context<Ui>, titles: &[&str], selected: usize, id: usize,
    pick: fn(&mut Shop, usize),
) -> (Div, f32) {
    let mut x = 16.;
    for (i, key) in titles.iter().enumerate() {
        let active = selected == i;
        let title = L::t(key);
        let width = forms::grid(pages::measure_text(cx, &title, 12., FontWeight::SEMIBOLD) + 24.).max(56.);
        if x + width > 536. {
            x = 16.;
            y += 36.;
        }
        let item = at(x, y, width, 28.).shape(Part::Chip, 6.)
            .when(active, |d| strong(d.bg(rgb(TINT))))
            .when(!active, |d| d.hover(|s| s.bg(rgb(PANEL))))
            .child(center(width / 2., 14., width, title, 12., if active { TEAL } else { SUB }));
        d = d.child(press(item, id + i, cx, move |s, _, _| pick(&mut s.prefs.shop, i)));
        x += width + 4.;
    }
    (d, y + 40.)
}
fn grants(v: &Value) -> String {
    strings(&v["permissions"]).join(&L::t("store.listSep"))
}
fn install_button(cx: &App, x: f32, y: f32, width: f32, height: f32) -> Div {
    let title = L::t("store.add");
    // Keep the full verb in locales where the download glyph would crowd it.
    if pages::measure_text(cx, &title, 12., FontWeight::SEMIBOLD) + 30. > width {
        return button(x, y, width, height, title, true);
    }
    panel(x, y, width, height, skin::button_radius().min(height / 2.), TEAL)
        .border_color(rgb(TEAL))
        .flex().items_center().justify_center().gap(px(5.))
        .child(label("\u{e896}", 12., ON_ACCENT).font_family(icon_face()))
        .child(strong(label(title, 12., ON_ACCENT)))
}

/// Settings page that holds a built-in module's options, if it has any.
fn settings_tab(module: &str) -> Option<usize> {
    match module {
        "themes" | "dragfloat" | "finder" => Some(0),
        "appleidplus" => Some(2),
        "quickshare" | "huaweishare" | "xiaomi" | "localsend" | "mta" | "mtav1" | "relay" => Some(3),
        _ => None,
    }
}

fn official() -> &'static [Value] {
    static M: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    macro_rules! load {($($m:literal),*)=>{vec![$(serde_json::from_str(include_str!(concat!("../../../../app/modules/",$m,"/plugin.json"))).expect($m)),*]}}
    M.get_or_init(|| {
        load!(
            "themes",
            "dragfloat",
            "finder",
            "radar",
            "list",
            "grid",
            "quickshare",
            "huaweishare",
            "xiaomi",
            "localsend",
            "mta",
            "mtav1",
            "relay",
            "clash",
            "appleidplus"
        )
    })
}
impl Ui {
    fn package_file(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.prefs.busy {
            return;
        }
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter(L::t("store.fileFilter"), &["zip", "windropplugin", "nekoexp"]);
        pick_path(w, cx, dialog, false, |s, path, cx| {
            s.perform(if path.extension().is_some_and(|s|s.eq_ignore_ascii_case("nekoexp")){"experiment_file"}else{"install_plugin_file"}, json!({"path":path}), cx)
        });
    }
    pub fn pending_modules(&self) -> Option<&Vec<String>> {
        let want = self.prefs.shop.pending.as_ref()?;
        let orig = strings(&self.prefs.installed["modules"]);
        (want.len() != orig.len() || !orig.iter().all(|k| want.contains(k))).then_some(want)
    }

    pub fn apply_modules(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.prefs.busy {
            return;
        }
        let Some(modules) = self.pending_modules().cloned() else {
            return;
        };
        if !Modules::VIEWS
            .iter()
            .any(|v| modules.iter().any(|x| x == v))
        {
            self.prefs.message = L::t("store.needView");
            return;
        }
        let old = strings(&self.prefs.installed["modules"]);
        let mut changes = official()
            .iter()
            .filter_map(|item| {
                let id = text(item, "module").to_owned();
                let on = modules.contains(&id);
                (on != old.contains(&id)).then(|| {
                    format!(
                        "{}  {}",
                        if on {
                            L::t("store.add")
                        } else {
                            L::t("store.remove")
                        },
                        L::t(text(item, "name").trim_start_matches('@'))
                    )
                })
            })
            .collect::<Vec<_>>()
            .join("\n");
        if modules.iter().any(|id| id == Modules::APPLE_ID_PLUS)
            && !old.iter().any(|id| id == Modules::APPLE_ID_PLUS)
        {
            changes.push_str("\n\n");
            changes.push_str(&L::t("aid.plusTrustAsk"));
        }
        confirm::open(cx, w, changes, L::t("store.apply"), move |u, cx| {
            if u.pending_modules() == Some(&modules) && !u.prefs.busy {
                u.perform("set_builtin_modules", json!({"modules": modules}), cx)
            }
        });
    }

    pub fn modules(&self, cx: &mut Context<Self>) -> Div {
        let installed = &self.prefs.installed;
        let plugins = items(&installed["plugins"]);
        let orig = strings(&installed["modules"]);
        let want = self.prefs.shop.pending.as_ref().unwrap_or(&orig);
        let hint = thai::wrap(cx, L::t("store.hint"), 488., 12.);
        let hint_h=forms::height(cx,&hint,488.);
        let header_h=52.+hint_h;
        let mut d=div().relative().w_full()
            .child(forms::surface(16.,header_h))
            .child(strong(txt(32.,40.,310.,L::t("store.installedTitle"),13.,INK)))
            .child(forms::note(32.,52.,488.,hint_h,hint));
        let mut y=16.+header_h+forms::GAP;
        (d,y)=category_row(d,y,cx,&CATS.map(|(_,key)|key),self.prefs.shop.category,2000,|shop,i|shop.category=i);
        let cat = CATS[self.prefs.shop.category].0;
        if installed.is_null(){
            return d.child(txt(32.,y+24.,488.,L::t("prefs.working"),12.,SUB)).h(px(y+64.));
        }
        // One grouped surface; rows are separated by hairlines only.
        let first = y;
        let mut rows = div();
        for (i, v) in official().iter().enumerate() {
            if !cat.is_empty() && text(v, "category") != cat {
                continue;
            }
            let id = text(v, "module").to_string();
            let title = L::t(text(v, "name").trim_start_matches('@'));
            let desc = L::t(text(v, "description").trim_start_matches('@'));
            let on = want.contains(&id);
            let changed = orig.contains(&id) != on;
            let page = settings_tab(&id).filter(|_| on && !changed);
            let settings = L::t("set.heading");
            let settings_w = (pages::measure_text(cx, &settings, 12., FontWeight::NORMAL) + 20.).max(56.);
            let room = if page.is_some() { 388. - settings_w - 8. } else { 388. };
            let heading=strong(txt(32.,y+22.,room,title.clone(),13.,if changed {TEAL} else {INK}));
            let action_name = L::t(if changed { "store.discard" } else if on { "store.remove" } else { "store.add" });
            let (body, lines) = card_text(cx, y + 36., room, desc, 12.);
            let h = forms::grid(48. + lines.max(17.));
            rows = rows
                .when(y > first, |d| d.child(forms::rule(32., y)))
                .child(heading)
                .child(body)
                .when_some(page, |d, tab| d.child(click(
                    button(432. - settings_w, y + h/2. - 16., settings_w, 32., settings, false),
                    2150 + i,
                    cx,
                    move |s, w, cx| match s.nav.parent.clone() {
                        Some(parent) => w.defer(cx, move |w, cx| {
                            let _ = parent.update(cx, |ui, cx| ui.navigate(Some(tab), w, cx));
                        }),
                        None => s.select_tab(tab, cx),
                    },
                ).aria_label(format!("{} · {}", L::t("set.heading"), title))))
                .child(click(
                    if !changed && !on {
                        install_button(cx, 440., y + h/2. - 16., 80., 32.)
                    } else {
                        let key = if changed { "store.discard" } else { "store.remove" };
                        button(440., y + h/2. - 16., 80., 32., L::t(key), false)
                    },
                    2100 + i,
                    cx,
                    move |s, _, _| {
                        if s.prefs.busy || s.prefs.installed.is_null() {
                            return;
                        }
                        let v = s
                            .prefs
                            .shop
                            .pending
                            .get_or_insert_with(|| strings(&s.prefs.installed["modules"]));
                        s.prefs.message.clear();
                        if v.contains(&id) {
                            v.retain(|x| x != &id)
                        } else {
                            v.push(id.clone())
                        }
                    },
                ).aria_label(format!("{} · {}", action_name, title)));
            y += h;
        }
        if y > first {
            d = d.child(forms::surface(first, y - first)).child(rows);
            y += forms::GAP;
        }
        for (i, v) in plugins.iter().enumerate() {
            if !cat.is_empty() && text(v, "category") != cat {
                continue;
            }
            let id = text(v, "id").to_owned();
            let enabled = v["enabled"] == true;
            let perms = strings(&v["permissions"])
                .into_iter()
                .filter(|p| permissions::OPTIONAL.contains(&p.as_str()))
                .collect::<Vec<_>>();
            let desc = if v["error"].is_string() { text(v, "error") } else { text(v, "description") };
            let (body, lines) = card_text(cx, y + 42., 490., desc.to_owned(), 12.);
            let (granted, details) = card_text(cx, y + 48. + lines, 490.,
                L::f("store.detail.permissions", &[&grants(v)]), 11.);
            let controls = 61. + lines + details;
            let h = controls + perms.len() as f32 * 34.;
            let base = 3000 + i * 128;
            let name = text(v, "name").to_owned();
            d = d
                .child(panel(16., y, 520., h, 8., CARD))
                .child(strong(txt(
                    31.,
                    y + 21.,
                    310.,
                    format!("{}  {}", name, text(v, "version")),
                    13.,
                    INK,
                )))
                .child(body)
                .child(granted);
            if !v["error"].is_string() {
                let key = id.clone();
                d = d.child(click(
                    button(
                        400.,
                        y + 9.,
                        56.,
                        28.,
                        if enabled {
                            L::t("store.disable")
                        } else {
                            L::t("store.enable")
                        },
                        false,
                    ),
                    base,
                    cx,
                    move |s, _, cx| {
                        s.perform("plugin_enabled", json!({"id":key,"enabled":!enabled}), cx)
                    },
                ).aria_label(format!("{} · {}", L::t(if enabled { "store.disable" } else { "store.enable" }), name)));
            }
            let remove = id.clone();
            d = d.child(click(
                button(458., y + 9., 64., 28., L::t("store.uninstall"), false),
                base + 1,
                cx,
                move |_s, w, cx| {
                    let payload = json!({"id": remove});
                    confirm::open(
                        cx,
                        w,
                        L::f("store.uninstallAsk", &[&name]),
                        L::t("store.uninstall"),
                        move |s, cx| s.perform("remove_plugin", payload, cx),
                    );
                },
            ).aria_label(format!("{} · {}", L::t("store.uninstall"), text(v, "name"))));
            for (j, perm) in perms.into_iter().enumerate() {
                let allow = strings(&v["grantedPermissions"]).contains(&perm);
                let key = id.clone();
                let top = y + controls + j as f32 * 34.;
                let ancs = perm == permissions::ANCS;
                let version = text(v, "version").to_owned();
                let label = if ancs { L::t("perm.ancs") } else { perm.clone() };
                d = d
                    .child(txt(31., top + 10., 440., label.clone(), 12., INK))
                    .child(accessibility::toggle(click(
                        pages::toggle(483., top, allow,self.still),
                        base + 2 + j,
                        cx,
                        move |s, w, cx| {
                            let payload = json!({"id":key,"perm":perm,"allowed":!allow,"version":version});
                            if ancs && !allow {
                                confirm::open(cx, w, L::f("store.ancsAsk", &[&key, &version]),
                                    L::t("store.ancsAllow"), move |s, cx| {
                                        s.perform("set_plugin_permission", payload, cx);
                                    });
                            } else {
                                s.perform("set_plugin_permission", payload, cx);
                            }
                        },
                    ), format!("{} · {}", text(v,"name"), label), allow));
            }
            y += h + 10.;
            if text(v, "category") != "protocol" && !items(&v["settings"]).is_empty() {
                let (card, height) = self.option_card(i, v, y, false, cx);
                d = d.child(card);
                y += height + 10.;
            }
        }
        let packs = items(&installed["experiments"]);
        if !packs.is_empty() {
            d = d.child(strong(txt(31., y + 16., 480., L::t("exp.title"), 13., INK)));
            y += 36.;
        }
        for (i, p) in packs.iter().enumerate() {
            let name = format!("{}  {}", text(p, "name"), text(p, "version"));
            let hardware = strings(&p["hardware"]).join(&L::t("store.listSep"));
            let (body, lines) = card_text(cx, y + 36., 388.,
                format!("{} · {}", L::t("set.card"), hardware), 12.);
            let h = forms::grid(48. + lines.max(17.));
            let label = L::t("store.uninstall");
            let w = button_w(&label).max(84.);
            let entry = p.clone();
            let spoken = format!("{} · {}", label, text(p, "name"));
            d = d
                .child(panel(16., y, 520., h, 8., CARD))
                .child(strong(txt(32., y + 22., 388., name.clone(), 13., INK)))
                .child(body)
                .child(click(button(520. - w, y + h / 2. - 16., w, 32., label.clone(), false),
                    123000 + i, cx, move |s, w, cx| {
                        if s.prefs.busy { return; }
                        let payload = entry.clone();
                        confirm::open(cx, w, L::f("store.uninstallAsk", &[&name]), label.clone(),
                            move |s, cx| s.perform("experiment_remove", payload, cx));
                    }).aria_label(spoken));
            y += h + 10.;
        }
        d.child(click(
            button(16., y, 154., 33., L::t("store.fromFile"), false),
            2200,
            cx,
            |s, w, cx| s.package_file(w, cx),
        ))
        .h(px(y + 55.))
    }
}

#[cfg(test)]
mod tests {
    use super::{Ui, json};
    #[test]
    #[ignore = "requires a Windows desktop text system"]
    fn shop_cards_measure_full_descriptions() {
        gpui_platform::application().run(|cx| {
            for w in [388.,431.,490.] {
                for text in ["Taildrop".into(), "line one\nline two\nline three".into(),
                    "通过内嵌 Tailscale Taildrop 在设备间收发文件。".repeat(7),
                    "This plugin shares files with your other devices. ".repeat(8)] {
                    let (_, height) = super::card_text(cx, 0., w, text.clone(), 12.);
                    println!("width={w} chars={} height={height}", text.chars().count());
                    if text == "Taildrop" { assert_eq!(height, 17.); }
                    else { assert!(height >= 51.); }
                }
            }
            cx.quit();
        });
    }

    #[test]
    fn apply_footer_tracks_removal_and_undo() {
        let mut ui = Ui::new(&["qa".into()]);
        ui.prefs.installed = json!({"modules":["radar","list","grid"]});
        assert!(ui.pending_modules().is_none());
        ui.prefs.shop.pending = Some(vec!["radar".into(), "grid".into()]);
        assert!(ui.pending_modules().is_some());
        ui.prefs.shop.pending.as_mut().unwrap().push("list".into());
        assert!(ui.pending_modules().is_none());
    }
}
