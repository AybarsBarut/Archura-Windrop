// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
use super::*;
use windrop_contracts::plugin_manifest::permissions;
use windrop_core::{l10n::L, modules::Modules, store::StoreCatalog};
use serde_json::{Value, json};

#[derive(Default, Clone)]
pub struct Shop {
    pub fields: module_fields::Fields,
    pub pending: Option<Vec<String>>,
    pub catalog: Value,
    pub source: Option<Entity<input::Edit>>,
    category: usize,
    aisle: usize,
    fetched: Option<Instant>,
}
impl Shop {
    /// The store list changes while windrop keeps running, so an old one is
    /// read again. Five minutes is how long GitHub's cache may serve it anyway.
    pub(super) fn stale(&self) -> bool {
        self.catalog.is_null()
            || self.catalog["errors"].as_object().is_some_and(|e| !e.is_empty())
            || self.fetched.is_none_or(|at| at.elapsed() >= CATALOG_AGE)
    }
    pub(super) fn receive(&mut self, catalog: Value) {
        self.catalog = keep_offline(&self.catalog, catalog);
        self.fetched = Some(Instant::now());
    }
    pub(super) fn select_aisle(&mut self, id: &str) {
        self.aisle = AISLES.iter().position(|(aisle, _)| *aisle == id).unwrap_or(0);
    }
    pub(super) fn same_aisle(&mut self, other: &Shop) {
        self.aisle = other.aisle;
    }
    pub(super) fn select_protocol_category(&mut self) {
        self.category = CATS
            .iter()
            .position(|(cat, _)| *cat == "protocol")
            .unwrap_or(0);
    }
}
const CATALOG_AGE: std::time::Duration = std::time::Duration::from_secs(300);
const THEMES: &str = "theme";
const EXPERIMENTS: &str = "experiment";
/// The store's own categories: the module ones, then what only the store has.
static AISLES: [(&str, &str); 8] = [
    CATS[0], CATS[1], CATS[2], CATS[3], CATS[4], CATS[5],
    (THEMES, "store.cat.theme"),
    (EXPERIMENTS, "exp.title"),
];
/// When the store cannot be reached, keep what was listed and add the reason.
fn keep_offline(old: &Value, new: Value) -> Value {
    let empty = ["plugins", "themes", "experiments"].iter().all(|k| items(&new[*k]).is_empty());
    let failed = new["errors"].as_object().is_some_and(|e| !e.is_empty());
    if !(empty && failed) || old.is_null() {
        return new;
    }
    let mut kept = old.clone();
    kept["errors"] = new["errors"].clone();
    kept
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
fn catalog_source(v: &Value, reviewed: bool) -> String {
    format!(
        "{} · {} · {}",
        text(v, "author"),
        text(v, "source"),
        L::t(if reviewed { "store.reviewed" } else { "store.notReviewed" })
    )
}

fn catalog_card(
    d: Div, cx: &App, y: f32, v: &Value, description: String, source: String,
) -> (Div, f32) {
    let (body, lines) = card_text(cx, y + 43., 490., description, 12.);
    let (metadata, details) = card_text(cx, y + 49. + lines, 490., source, 11.);
    let h = 62. + lines + details;
    let title = format!("{}  {}", text(v, "name"), text(v, "version"));
    let d = d.child(panel(16., y, 520., h, 8., CARD))
        .child(strong(txt(31., y + 22., 360., title, 13., INK)))
        .child(body)
        .child(metadata);
    (d, h)
}

fn catalog_install(cx: &App, y: f32) -> Div {
    install_button(cx, 454., y + 10., 66., 28.)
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
fn describe(v: &Value) -> String {
    let source = if v["reviewed"] == true {
        format!("{} · {}", text(v, "source"), L::t("store.reviewed"))
    } else {
        L::f("store.fromSource", &[&text(v, "source")])
    };
    format!(
        "{} {} · {}\n{}\n{}\n{}",
        text(v, "name"),
        L::f("store.detail.version", &[&text(v, "version")]),
        L::f("store.detail.publisher", &[&text(v, "author")]),
        text(v, "description"),
        L::f("store.detail.permissions", &[&grants(v)]),
        source,
    )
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
    pub fn fetch(&mut self, cx: &mut Context<Self>) {
        if self.prefs.installed.is_null() {
            return;
        }
        self.perform(
            "fetch_store_catalog",
            json!({"sources":self.prefs.installed["sources"]}),
            cx,
        )
    }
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
        if !plugins.is_empty() {
            let updates = items(&self.prefs.shop.catalog["plugins"])
                .iter()
                .filter(|v| v["update"] == true)
                .cloned()
                .collect::<Vec<_>>();
            let check_label = L::t("store.checkUpdates");
            let check_w = button_w(&check_label);
            d = d.child(click(
                button(16., y, check_w, 29., check_label, false),
                2350,
                cx,
                |s, _, cx| s.fetch(cx),
            ));
            if !updates.is_empty() {
                let update_label = L::f("store.updateAll", &[&updates.len()]);
                let update_w = button_w(&update_label);
                d = d.child(click(
                    button(16. + check_w + 6., y, update_w, 29., update_label, true),
                    2351,
                    cx,
                    move |_s, w, cx| {
                        let ask = format!(
                            "{}\n\n{}",
                            L::f("store.updateAsk", &[&updates.len()]),
                            updates
                                .iter()
                                .map(describe)
                                .collect::<Vec<_>>()
                                .join("\n\n")
                        );
                        let entries = json!({"entries":updates});
                        confirm::open(cx, w, ask, L::t("store.updateNow"), move |s, cx| {
                            s.perform("update_all_plugins", entries, cx)
                        });
                    },
                ));
            }
            y += 39.;
        }
        (d,y)=category_row(d,y,cx,&CATS.map(|(_,key)|key),self.prefs.shop.category,2000,|shop,i|shop.category=i);
        let cat = CATS[self.prefs.shop.category].0;
        if installed.is_null(){
            return d.child(txt(32.,y+24.,488.,L::t("store.online.loading"),12.,SUB)).h(px(y+64.));
        }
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
            let heading=strong(txt(32.,y+22.,room,title.clone(),13.,INK));
            let action_name = L::t(if changed { "store.discard" } else if on { "store.remove" } else { "store.add" });
            let (body, lines) = card_text(cx, y + 36., room, desc, 12.);
            let h = forms::grid(48. + lines.max(17.));
            d = d
                .child(panel(16., y, 520., h, 8., CARD).when(changed,|d|d.border_color(rgb(TEAL))))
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
            y += h + 10.;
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
        d.child(click(
            button(16., y, 154., 33., L::t("store.fromFile"), false),
            2200,
            cx,
            |s, w, cx| s.package_file(w, cx),
        ))
        .h(px(y + 55.))
    }
    // 商店状态行：来源错误、目录里共几个模块和主题、操作是否还在跑。对齐 SettingsWindow 的 OnlineStatus。
    fn store_status(&self) -> String {
        let catalog = &self.prefs.shop.catalog;
        if self.prefs.installed.is_null() {
            return String::new();
        }
        if self.prefs.busy {
            return if catalog.is_null() {
                String::new()
            } else {
                L::t("prefs.working")
            };
        }
        if catalog.is_null() {
            return self.prefs.message.clone();
        }
        if let Some(error) = catalog["errors"]
            .as_object()
            .and_then(|m| m.values().next())
            .and_then(Value::as_str)
        {
            let more = catalog["errors"]
                .as_object()
                .map_or(0, |m| m.len().saturating_sub(1));
            return if more > 0 {
                L::f("store.source.moreErrors", &[&error, &more])
            } else {
                error.to_owned()
            };
        }
        let plugins = items(&catalog["plugins"]).len();
        let themes = items(&catalog["themes"]).len();
        if themes > 0 {
            L::f("store.online.countThemes", &[&plugins, &themes])
        } else {
            L::f("store.online.count", &[&plugins])
        }
    }
    pub fn store(&self, cx: &mut Context<Self>) -> Div {
        let hint = thai::wrap(cx, L::t("store.online.hint"), 474., 12.);
        let hint_h = forms::height(cx,&hint,474.);
        let header_h = 74. + hint_h;
        let refresh = L::t("store.refresh");
        let refresh_w = button_w(&refresh);
        let refresh_x = 520. - refresh_w;
        let from_file = L::t("store.fromFile");
        let from_file_w = button_w(&from_file);
        let from_file_x = refresh_x - 8. - from_file_w;
        let mut d = div()
            .relative()
            .w_full()
            .child(panel(16., 16., 520., header_h, 8., CARD))
            .child(strong(txt(
                31.,
                39.,
                from_file_x - 6. - 31.,
                L::t("store.title"),
                13.,
                INK,
            )))
            .child(click(
                button(from_file_x, 24., from_file_w, 32., from_file, false),
                2250,
                cx,
                |s, w, cx| s.package_file(w, cx),
            ))
            .child(click(
                button(refresh_x, 24., refresh_w, 32., refresh, false),
                2251,
                cx,
                |s, _, cx| s.fetch(cx),
            ))
            .child(
                at(32., 60., 474., hint_h)
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(rgb(SUB))
                    .child(hint),
            )
            .child(txt(
                31.,
                58. + hint_h + 14.,
                362.,
                self.store_status(),
                11.,
                SUB,
            ))
            .child(click(button(414.,60.+hint_h,106.,28.,match L::code() {"tr"=>"Geliştirici belgeleri","zh"=>"开发文档","zh-Hant"=>"開發文件","ja"=>"開発ガイド","ko"=>"개발 문서","es"=>"Guía de API","fr"=>"Guide API","ru"=>"API плагинов","uk"=>"API плагінів","th"=>"เอกสารนักพัฒนา","ar"=>"دليل المطور",_=>"Developer docs"},false),
               128810,cx,|_,_,cx|cx.open_url("https://github.com/AybarsBarut/Archura-Windrop/blob/main/DEVELOPERS.md")));
        let mut y = 16. + header_h + 10.;
        let sources = strings(&self.prefs.installed["sources"]);
        d = d
            .child(panel(
                16.,
                y,
                520.,
                106. + sources.len() as f32 * 35.,
                8.,
                CARD,
            ))
            .child(strong(txt(
                31.,
                y + 22.,
                400.,
                format!("{} · AybarsBarut/Archura-Windrop", L::t("store.source.title")),
                13.,
                INK,
            )));
        y += 44.;
        for (i, repo) in sources.iter().enumerate() {
            let mut next = sources.clone();
            next.remove(i);
            d = d
                .child(txt(31., y + 14., 380., repo.clone(), 12., INK))
                .child(click(
                    button(460., y, 60., 27., L::t("store.source.remove"), false),
                    60000 + i,
                    cx,
                    move |s, _, cx| s.perform("save", json!({"StoreSources":next}), cx),
                ));
            y += 35.;
        }
        if let Some(field) = &self.prefs.shop.source {
            d = d
                .child(at(31., y, 391., 35.).child(field.clone()))
                .child(click(
                    button(430., y, 91., 35., L::t("store.source.add"), false),
                    2252,
                    cx,
                    |s, _, cx| {
                        let Some(field) = &s.prefs.shop.source else {
                            return;
                        };
                        let Some(repo) = StoreCatalog::normalize_repo(&field.read(cx).text) else {
                            s.prefs.message = L::t("store.source.bad");
                            return;
                        };
                        let mut next = strings(&s.prefs.installed["sources"]);
                        if repo.eq_ignore_ascii_case(StoreCatalog::OFFICIAL_REPO)
                            || next.iter().any(|v| v.eq_ignore_ascii_case(&repo))
                        {
                            s.prefs.message = L::t("store.source.exists");
                            return;
                        }
                        next.push(repo);
                        s.perform("save", json!({"StoreSources":next}), cx)
                    },
                ));
        }
        y += 73.;
        let packs = items(&self.prefs.installed["experiments"]);
        let online = items(&self.prefs.shop.catalog["experiments"]);
        let has_packs = !packs.is_empty() || !online.is_empty();
        let aisles = if has_packs { &AISLES[..] } else { &AISLES[..AISLES.len() - 1] };
        let aisle = self.prefs.shop.aisle.min(aisles.len() - 1);
        let titles = aisles.iter().map(|(_, key)| *key).collect::<Vec<_>>();
        (d, y) = category_row(d, y, cx, &titles, aisle, 2020, |shop, i| shop.aisle = i);
        let aisle = aisles[aisle].0;
        let shows = |id: &str| aisle.is_empty() || aisle == id;
        let first = y;
        let list = items(&self.prefs.shop.catalog["plugins"]);
        for (i, v) in list.iter().enumerate() {
            if !shows(text(v, "category")) {
                continue;
            }
            let entry = v.clone();
            let has = items(&self.prefs.installed["plugins"])
                .iter()
                .any(|p| p["id"] == v["id"]);
            let update = v["update"] == true;
            let h;
            (d, h) = catalog_card(
                d, cx, y, v, text(v, "description").to_owned(),
                catalog_source(v, v["reviewed"] == true),
            );
            if has && !update {
                d = d.child(icon(487.,y+23.,"\u{e73e}",14.,TEAL))
            } else {
                let label = if update {
                    L::f("store.update", &[&text(v, "version")])
                } else {
                    L::t("store.add")
                };
                let spoken = format!("{} · {}", label, text(v, "name"));
                d = d.child(click(
                    if update {
                        button(400., y + 10., 120., 28., label.clone(), true)
                    } else {
                        catalog_install(cx, y)
                    },
                    100000 + i,
                    cx,
                    move |s, w, cx| {
                        if s.prefs.busy {
                            return;
                        }
                        let ask = format!(
                            "{}\n\n{}",
                            L::f("store.installAsk", &[&text(&entry, "name")]),
                            describe(&entry)
                        );
                        let payload = json!({"entry": entry});
                        confirm::open(cx, w, ask, label.clone(), move |s, cx| {
                            s.perform("install_store_plugin", payload, cx)
                        });
                    },
                ).aria_label(spoken))
            }
            y += h + 10.;
        }
        let themes = items(&self.prefs.shop.catalog["themes"]);
        if !themes.is_empty() && shows(THEMES) {
            if aisle.is_empty() {
                d = d.child(strong(txt(31., y + 16., 480., L::t("store.cat.theme"), 13., INK)));
                y += 36.;
            }
            // Without the theme manager they are listed, with how to get it.
            let manager = !self.state.themes.is_empty();
            if !manager {
                let (note, h) = card_text(cx, y, 490., L::t("store.theme.needManager"), 12.);
                d = d.child(note);
                y += h + 12.;
            }
            for (i, t) in themes.iter().enumerate() {
                let entry = t.clone();
                let local = self
                    .state
                    .themes
                    .iter()
                    .find(|v| skin::id(v).eq_ignore_ascii_case(text(t, "id")));
                d = d
                    .child(panel(16., y, 520., 68., 8., CARD))
                    .child(strong(txt(
                        31.,
                        y + 20.,
                        390.,
                        format!("{}  {}", text(t, "name"), text(t, "version")),
                        13.,
                        INK,
                    )))
                    .child(txt(
                        31.,
                        y + 46.,
                        390.,
                        format!("{} · {}", text(t, "author"), text(t, "source")),
                        11.,
                        SUB,
                    ));
                if local.is_some_and(|v| v["version"] == t["version"]) {
                    d = d.child(icon(487.,y+33.,"\u{e73e}",14.,TEAL));
                } else if manager {
                    let (label, x, w) = if local.is_some() {
                        (L::f("store.update", &[&text(t, "version")]), 400., 120.)
                    } else {
                        (L::t("store.add"), 454., 66.)
                    };
                    let spoken = format!("{} · {}", label, text(t, "name"));
                    d = d.child(click(
                        if local.is_some() {
                            button(x, y + 19., w, 28., label.clone(), true)
                        } else {
                            install_button(cx, x, y + 19., w, 28.)
                        },
                        200000 + i,
                        cx,
                        move |s, w, cx| {
                            if s.prefs.busy {
                                return;
                            }
                            let ask = L::f(
                                "store.theme.installAsk",
                                &[&text(&entry, "name"), &text(&entry, "source")],
                            );
                            let payload = json!({"entry": entry});
                            confirm::open(cx, w, ask, label.clone(), move |s, cx| {
                                s.perform("install_store_theme", payload, cx)
                            });
                        },
                    ).aria_label(spoken));
                }
                y += 78.;
            }
        }
        if has_packs && shows(EXPERIMENTS) {
            d = d.child(strong(txt(31., y + 16., 480., L::t("exp.title"), 13., INK)));
            y += 36.;
            let available = online.iter().filter(|p| !packs.iter().any(|x| x["id"] == p["id"]));
            for (i, (p, installed)) in packs.iter().map(|p| (p, true))
                .chain(available.map(|p| (p, false))).enumerate()
            {
                let source = if installed {
                    format!("{} · {}", text(p, "author"), L::t("store.installed"))
                } else {
                    catalog_source(p, text(p, "source") == StoreCatalog::OFFICIAL)
                };
                let hardware = strings(&p["hardware"]).join(&L::t("store.listSep"));
                let detail = format!("{} · {}", L::t("set.card"), hardware);
                let h;
                (d, h) = catalog_card(d, cx, y, p, detail, source);
                let label = L::t(if installed { "store.uninstall" } else { "store.add" });
                let action = if installed {
                    let w = button_w(&label).max(84.);
                    button(520. - w, y + 10., w, 28., label.clone(), false)
                } else {
                    catalog_install(cx, y)
                };
                let entry = p.clone();
                let spoken = format!("{} · {}", label, text(p, "name"));
                d = d.child(click(action, 123000 + i, cx, move |s, w, cx| {
                    if s.prefs.busy {
                        return;
                    }
                    let payload = entry.clone();
                    let name = format!("{}  {}", text(&entry, "name"), text(&entry, "version"));
                    let (prompt, command) = if installed {
                        ("store.uninstallAsk", "experiment_remove")
                    } else {
                        ("store.installAsk", "experiment_install")
                    };
                    confirm::open(cx, w, L::f(prompt, &[&name]), label.clone(), move |s, cx| {
                        s.perform(command, payload, cx)
                    });
                }).aria_label(spoken));
                y += h + 10.;
            }
        }
        if y == first {
            let key = if self.prefs.busy {
                "store.online.loading"
            } else if self.prefs.shop.catalog.is_null() {
                "store.online.empty"
            } else {
                "store.empty"
            };
            d = d.child(txt(31., y + 14., 475., L::t(key), 13., SUB));
            y += 42.;
        }
        d.h(px(y + 15.))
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
    fn the_store_list_is_read_again_and_survives_going_offline() {
        let mut shop = super::Shop::default();
        assert!(shop.stale());
        let listed = json!({"plugins":[{"id":"a"}],"themes":[{"id":"pixel-pop"}],"errors":{}});
        shop.receive(listed.clone());
        assert!(!shop.stale());
        shop.fetched = std::time::Instant::now().checked_sub(super::CATALOG_AGE);
        assert!(shop.stale());

        shop.receive(json!({"plugins":[],"themes":[],"experiments":[],"errors":{"0":"offline"}}));
        assert_eq!(shop.catalog["themes"], listed["themes"]);
        assert_eq!(shop.catalog["errors"]["0"], "offline");
        assert!(shop.stale());
        shop.receive(json!({"plugins":[],"themes":[],"errors":{}}));
        assert!(super::items(&shop.catalog["themes"]).is_empty());
    }

    #[test]
    fn the_store_has_every_module_category_and_themes() {
        assert_eq!(super::AISLES[..super::CATS.len()], super::CATS);
        let mut shop = super::Shop::default();
        shop.select_aisle("theme");
        assert_eq!(super::AISLES[shop.aisle].1, "store.cat.theme");
        shop.select_aisle("nonsense");
        assert_eq!(shop.aisle, 0);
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
