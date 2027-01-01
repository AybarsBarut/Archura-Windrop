// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use input::Edit;
use windrop_core::l10n::L;
use windrop_win_shell::chrome;
use serde_json::{Value, json};
#[derive(Clone, Default)]
pub struct Profile {
    pub updates_expanded: bool,
    pub general: general::General,
    pub advanced_headers: bool,
    pub network: network::Preferences,
    pub hardware: hardware::Options,
    pub headers: Option<[Entity<Edit>; 2]>,
    pub initial_headers: Option<[String; 2]>,
    pub app_password: Option<Entity<Edit>>,
    pub identity: Value,
    pub xiaomi: Value,
    pub xiaomi_mode: Option<&'static str>,
    pub installed: Value,
    pub shop: shop::Shop,
    pub art_open: bool,
    pub busy: bool,
    pub message: String,
}
fn plus_installed(modules: &Value) -> bool {
    modules.as_array().is_some_and(|ids| {
        ids.iter()
            .any(|id| id == windrop_core::modules::Modules::APPLE_ID_PLUS)
    })
}

impl Ui {
    pub fn profile_init(&mut self, cx: &mut Context<Self>) {
        if self.demo {
            self.prefs.installed = json!({"modules":["themes","dragfloat","finder","radar","list","grid","quickshare","huaweishare","xiaomi","localsend","mta","mtav1","relay"],"plugins":[],"sources":[]});
            // What the store page shows in demos and screenshots.
            self.prefs.shop.receive(json!({"errors":{},"plugins":[
                {"id":"demo.taildrop","name":"Taildrop","version":"1.2.0","author":"windrop","source":"official","reviewed":true,"category":"integration","description":"Tailscale Taildrop","permissions":[]},
                {"id":"demo.race","name":"Race","version":"1.0.1","author":"windrop","source":"official","reviewed":true,"category":"tool","description":L::t("set.tab.race"),"permissions":[]}],
                "themes":[{"id":"pixel-pop","name":"Pixel Pop","version":"3.0.0","author":"zheznanohana","source":"official"}]}));
        }
        self.prefs.general.focus = Some(cx.focus_handle().tab_stop(true));
        if self.tab == 6 {
            self.fetch_cards()
        }
        self.prefs.shop.source = Some(Edit::named(cx, String::new(), false, L::t("store.source.title")));
        self.prefs.headers = Some([
            Edit::named(cx, self.state.client_info.clone(), false, "Client Info (X-MMe-Client-Info)".into()),
            Edit::named(cx, self.state.user_agent.clone(), false, "User Agent".into()),
        ]);
        self.prefs.app_password = Some(Edit::named(cx, String::new(), true, L::t("aid.plusContactKey")));
        self.read_existing(cx);
    }
    pub fn read_existing(&self, cx: &mut Context<Self>) {
        let Some(l) = self.live.clone() else { return };
        cx.spawn(async move |weak, cx| {
            for name in ["appleid_status", "xiaomi_lyra_status", "installed"] {
                let result = l.request(name, Value::Null).await;
                if weak
                    .update(cx, |ui, cx| {
                        match result {
                            Ok(value) => match name {
                                "appleid_status" => ui.prefs.identity = value,
                                "xiaomi_lyra_status" => ui.prefs.xiaomi = value,
                                _ => {
                                    ui.install_fields(value, cx);
                                    if ui.tab == 5 && ui.prefs.shop.catalog.is_null() {
                                        ui.fetch(cx)
                                    }
                                }
                            },
                            Err(e) => ui.prefs.message = e,
                        }
                        cx.notify()
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach()
    }
    pub fn perform(&mut self, name: &'static str, args: Value, cx: &mut Context<Self>) {
        let Some(l) = self.live.clone() else { return };
        if self.prefs.busy {
            return;
        }
        self.prefs.busy = true;
        self.prefs.message = L::t("prefs.working");
        let reset_plus = name == "set_builtin_modules"
            && plus_installed(&args["modules"]) != plus_installed(&self.prefs.installed["modules"]);
        cx.spawn(async move |weak, cx| {
            let result = l.request(name, args).await;
            let _ = weak.update(cx, |ui, cx| {
                ui.prefs.busy = false;
                match result {
                    Ok(v) => {
                        ui.prefs.message = match name {
                            "fetch_store_catalog" => {
                                let error = v["errors"]
                                    .as_object()
                                    .and_then(|m| m.values().next())
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                ui.prefs.shop.receive(v);
                                error
                            }
                            "open_themes" | "theme_export" => String::new(),
                            "theme_asset" => {
                                if let Some(id) = v["accent"].as_str() {
                                    ui.accent = id.to_string();
                                }
                                String::new()
                            }
                            "theme_file"
                            | "import_theme_dialog"
                            | "install_store_theme"
                            | "remove_custom_theme" => {
                                if let Some(id) = v["accent"].as_str() {
                                    ui.accent = id.to_string();
                                    ui.prefs.shop.catalog = Value::Null;
                                    if name == "remove_custom_theme" {
                                        L::f("set.themeRemoved", &[&id])
                                    } else {
                                        L::f("set.themeInstalled", &[&id])
                                    }
                                } else {
                                    String::new()
                                }
                            }
                            "set_builtin_modules" => {
                                // The settings draft stays open across module changes.
                                // Do not carry a previous Plus choice into a reinstall.
                                if reset_plus {
                                    for index in [
                                        preferences::PLUS_OPTION,
                                        preferences::PLUS_NO_FALLBACK_OPTION,
                                        preferences::PLUS_APP_PASSWORD_OPTION,
                                    ] {
                                        if let Some(on) = ui.options.get_mut(index) {
                                            *on = false;
                                        }
                                    }
                                }
                                ui.prefs.shop.pending = None;
                                L::t("store.modulesApplied")
                            }
                            "appleid_sign_out" => {
                                if let Some(on) = ui.options.get_mut(10) {
                                    *on = false;
                                }
                                ui.contacts = false;
                                L::t("aid.removedLocal")
                            }
                            "appleid_enable_tpm" => v["warning"].as_str().map(str::to_owned).unwrap_or_else(|| L::t("prefs.done")),
                            "appleid_refresh" if v["contactsError"].is_string() => {
                                v["contactsError"].as_str().unwrap_or_default().to_owned()
                            }
                            "appleid_save_app_password" | "appleid_clear_app_password" => {
                                if let Some(field) = ui.prefs.app_password.as_ref() {
                                    field.update(cx, |edit, _| edit.reset(String::new()));
                                }
                                if name == "appleid_save_app_password" {
                                    L::t("prefs.done")
                                } else {
                                    String::new()
                                }
                            }
                            "appleid_import_contacts_vcf" => {
                                let count = v.as_u64().unwrap_or_default();
                                L::f("aid.contactsImported", &[&count])
                            }
                            "appleid_export_log" if v.is_null() => String::new(),
                            "appleid_export_log" => {
                                let path = v.as_str().unwrap_or_default();
                                L::f("aid.logExported", &[&path])
                            }
                            _ => v
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| L::t("prefs.done")),
                        };
                        if name != "fetch_store_catalog" {
                            if matches!(
                                name,
                                "save"
                                    | "install_store_plugin"
                                    | "remove_plugin"
                                    | "install_plugin_file"
                                    | "update_all_plugins"
                            ) {
                                ui.prefs.shop.catalog = Value::Null;
                            }
                            ui.read_existing(cx)
                        }
                    }
                    Err(e) => ui.prefs.message = e,
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub fn apple_section(&self, cx: &mut Context<Self>) -> Div {
        let p = &self.prefs.identity;
        let signed = p["signedIn"] == true;
        let protected = p["tpmEnabled"] == true;
        let enabled = self.options.get(10).copied().unwrap_or(false);
        let mut top = 16.;
        let mut d = div().relative().w_full();
        let mut account = forms::Group::new();
        let y = account.row(
            cx,
            format!("{}  ·  {}", L::t("aid.on"), L::t("aid.experimental")),
            L::t(self.state.airdrop_issue.filter(|_| enabled).unwrap_or("aid.onHint")),
            40.,
            false,
        );
        account.child(self.switch(10, y - 10., cx));
        if enabled && plus_installed(&self.prefs.installed["modules"]) {
            let y = account.row(
                cx,
                L::t("store.item.appleidplus"),
                L::t(if protected { "aid.tpmPlusLocked" } else { "store.item.appleidplus.hint" }),
                40.,
                true,
            );
            if protected {
                account.child(pages::toggle(482., y - 10., true, self.still).opacity(0.55));
            } else {
                account.child(self.switch(preferences::PLUS_OPTION, y - 10., cx));
            }
            if p["plusEnabled"] == true {
                for (index, title, hint) in [
                    (
                        preferences::PLUS_NO_FALLBACK_OPTION,
                        "aid.plusNoFallback",
                        "aid.plusNoFallbackHint",
                    ),
                    (
                        preferences::PLUS_APP_PASSWORD_OPTION,
                        "aid.plusContactAuth",
                        "aid.plusContactAuthHint",
                    ),
                ] {
                    let y = account.row(cx, L::t(title), L::t(hint), 40., true);
                    account.child(self.switch(index, y - 10., cx));
                }
            }
        }
        d = account.place(d, &mut top);
        if !enabled {
            return d.h(px(top));
        }
        if p["plusEnabled"] == true || protected {
            let hint = forms::wrap_hint(cx, L::t("aid.tpmHint"), 488.);
            let lines = forms::height(cx, &hint, 488.);
            d = d.child(forms::surface(top, lines + 88.))
                .child(strong(txt(32., top + 18., 480., L::t(if protected { "aid.tpmOn" } else { "aid.tpmTitle" }), 13., INK)))
                .child(forms::note(32., top + 30., 488., lines + 2., hint));
            if !protected {
                let b = button(32., top + 40. + lines, 180., 30., L::t("aid.tpmEnable"), true);
                d = d.child(if self.prefs.busy { b.opacity(0.45).into_any_element() } else {
                    click(b, 1848, cx, |_, w, cx| confirm::open(
                        cx, w, L::t("aid.tpmConfirm"), L::t("aid.tpmEnable"),
                        |ui, cx| ui.perform("appleid_enable_tpm", Value::Null, cx),
                    )).into_any_element()
                });
            }
            top += lines + 88. + forms::GAP;
        }
        if plus_installed(&self.prefs.installed["modules"])
            && p["plusEnabled"] == true
            && p["plusAppPasswordContacts"] == true
        {
            let saved = p["plusHasAppPassword"] == true;
            let hint = forms::wrap_hint(
                cx,
                L::t(if saved {
                    "aid.plusContactKeySaved"
                } else {
                    "aid.plusContactKeyHint"
                }),
                488.,
            );
            let lines = forms::height(cx, &hint, 488.);
            let row_y = top + 30. + lines + 8.;
            let panel_h = 30. + lines + 8. + 32. + 14.;
            d = d
                .child(forms::surface(top, panel_h))
                .child(strong(txt(
                    32.,
                    top + 16.,
                    488.,
                    L::t("aid.plusContactKey"),
                    13.,
                    INK,
                )))
                .child(forms::note(32., top + 30., 488., lines + 2., hint));
            if let Some(field) = self.prefs.app_password.as_ref() {
                d = d.child(at(32., row_y, 310., 32.).child(field.clone()));
            }
            let save = button(350., row_y, 76., 32., L::t("aid.plusContactKeySave"), true);
            d = d.child(click(save, 1845, cx, move |ui, _, cx| {
                let password = ui
                    .prefs
                    .app_password
                    .as_ref()
                    .map(|field| field.read(cx).text.trim().to_owned())
                    .unwrap_or_default();
                ui.perform(
                    "appleid_save_app_password",
                    json!({"password": password}),
                    cx,
                );
            }));
            if saved {
                let clear = button(434., row_y, 76., 32., L::t("aid.plusContactKeyClear"), false);
                d = d.child(click(clear, 1846, cx, move |ui, _, cx| {
                    ui.perform("appleid_clear_app_password", Value::Null, cx);
                }));
            }
            top += panel_h + forms::GAP;
        }
        let mut who = forms::Group::new().title(L::t("aid.who"));
        for (i, key) in ["aid.everyone", "aid.contacts"].into_iter().enumerate() {
            who.choice(
                L::t(key),
                L::t(&format!("{key}Hint")),
                (i == 1) == self.contacts,
                i == 1 && !signed,
                1800 + i,
                cx,
                move |s, _, _| s.contacts = i == 1,
            );
        }
        who.height += 4.;
        d = who.place(d, &mut top);
        let summary = if signed {
            let mut summary = if let Some(who) = p["email"].as_str().filter(|s| !s.is_empty()) {
                L::f("aid.signedIn", &[&who])
            } else {
                L::t("aid.fromMac")
            };
            if let Some(v) = p["expires"].as_i64() {
                summary.push_str(" · ");
                summary.push_str(&L::f("aid.until", &[&date(v)]));
            }
            summary.push_str(" · ");
            let count = p["contactsCount"].as_u64().unwrap_or_default();
            summary.push_str(&L::f("aid.contactCount", &[&count]));
            summary
        } else if p["name"] == "appleid" {
            L::t("aid.pending")
        } else {
            L::t("aid.none")
        };
        let summary = thai::wrap(cx, summary, 488., 12.);
        let lines = forms::height(cx, &summary, 488.);
        d = d
            .child(forms::surface(top, 136. + lines))
            .child(strong(txt(
                32.,
                top + 24.,
                460.,
                L::t("aid.identity"),
                13.,
                INK,
            )))
            .child(forms::note(32., top + 36., 488., lines, summary));
        let buttons = top + 48. + lines;
        top += 136. + lines + forms::GAP;
        for (i, (x, y, width, t)) in [
            (31., buttons, 155., L::t("aid.signInButton")),
            (194., buttons, 155., L::t("aid.importMac")),
            (357., buttons, 164., L::t("aid.importContacts")),
            (31., buttons + 40., 134., L::t("aid.exportLog")),
            (175., buttons + 40., 118., L::t("aid.signOut")),
            (303., buttons + 40., 110., L::t("aid.refresh")),
            (423., buttons + 40., 98., L::t("aid.resetAdi")),
        ]
        .into_iter()
        .enumerate()
        {
            let b = if i < 3 {
                button(x, y, width, 30., t, i == 0)
            } else {
                center(x + width / 2., y + 16., width, t, 12., SUB)
            };
            if self.prefs.busy
                || (i == 1 && protected)
                || (i == 2 && !signed)
                || (i == 4 && !signed && p["hasLocalState"] != true)
                || (i == 5 && p["name"] != "appleid")
                || (i == 0 && signed)
            {
                d = d.child(b.opacity(0.45));
                continue;
            }
            d = d.child(click(b, 1820 + i, cx, move |ui, w, cx| match i {
                0 | 1 => ui.open_login(i == 1, false, w, cx),
                2 => ui.perform("appleid_import_contacts_vcf", Value::Null, cx),
                3 => ui.perform("appleid_export_log", Value::Null, cx),
                4 => confirm::open(
                    cx,
                    w,
                    L::t("aid.signOutAsk"),
                    L::t("aid.signOut"),
                    |ui, cx| ui.perform("appleid_sign_out", Value::Null, cx),
                ),
                5 if ui.prefs.identity["plusEnabled"] == true
                    && ui.prefs.identity["plusAppPasswordContacts"] == true =>
                {
                    if ui.prefs.identity["plusHasAppPassword"] == true {
                        ui.perform("appleid_refresh", Value::Null, cx)
                    } else {
                        ui.open_login(false, true, w, cx)
                    }
                }
                5 => ui.perform("appleid_refresh", Value::Null, cx),
                6 => confirm::open(
                    cx,
                    w,
                    L::t("aid.resetAdiAsk"),
                    L::t("dialog.confirm"),
                    |ui, cx| ui.perform("appleid_reset_adi", Value::Null, cx),
                ),
                _ => {}
            }));
        }
        let expanded = self.prefs.advanced_headers;
        let hint = thai::wrap(cx, L::t("aid.headersHint"), 488., 12.);
        let detail = forms::height(cx, &hint, 488.);
        let h = if expanded { 204. + detail } else { 52. };
        d = d.child(forms::surface(top, h)).child(click(
            at(16., top, 520., 52.)
                .shape(Part::Chip, 8.)
                .child(txt(16., 26., 456., L::t("aid.headers"), 13., INK))
                .child(icon(
                    488.,
                    26.,
                    if expanded { "\u{e70e}" } else { "\u{e70d}" },
                    10.,
                    SUB,
                )),
            1840,
            cx,
            move |s, _, _| s.prefs.advanced_headers = !expanded,
        ));
        if expanded {
            d = d.child(forms::note(32., top + 48., 488., detail, hint));
            if let Some(fields) = &self.prefs.headers {
                for (i, t) in ["Client Info (X-MMe-Client-Info)", "User Agent"]
                    .into_iter()
                    .enumerate()
                {
                    let y = top + detail + 68. + i as f32 * 64.;
                    d = d
                        .child(txt(32., y, 470., t, 12., SUB))
                        .child(at(32., y + 12., 488., 32.).child(fields[i].clone()));
                }
            }
        }
        top += h + forms::GAP;
        for key in ["aid.howAppleId", "aid.howMac"] {
            let text = thai::wrap(cx, L::t(key), 488., 12.);
            let h = forms::height(cx, &text, 488.);
            d = d.child(forms::note(32., top + 8., 488., h, text));
            top += h + 12.;
        }
        d.h(px(top + 12.))
    }
    pub(super) fn open_login(
        &self,
        mac: bool,
        app_password: bool,
        owner: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.live.clone() else {
            return;
        };
        let parent = cx.weak_entity();
        let handle = placement::handle(owner);
        let bounds = owner.bounds();
        let sz = size(px(420.), px(if mac { 410. } else { 336. }));
        let pos = Bounds::new(bounds.center() - point(sz.width / 2., sz.height / 2.), sz);
        chrome::set_owner_enabled(handle, false);
        let result = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(pos)),
                titlebar: None,
                is_resizable: false,
                is_minimizable: false,
                kind: WindowKind::PopUp,
                ..Default::default()
            },
            move |win, cx| {
                if let Some(rect) =
                    chrome::owned_dialog_rect(handle, 420, if mac { 410 } else { 336 })
                {
                    placement::place(win, rect);
                }
                placement::install_caption(win, false, false);
                let title = if app_password {
                    L::t("aid.plusContactAuth")
                } else if mac {
                    L::t("aid.macTitle")
                } else {
                    L::t("aid.signInTitle")
                };
                win.set_window_title(&title);
                cx.new(|cx| {
                    let labels = login_labels(mac);
                    let fields: [_; 3] = std::array::from_fn(|i| {
                        Edit::named(cx, String::new(), i == 1, labels[i].clone())
                    });
                    fields[usize::from(app_password)]
                        .read(cx)
                        .focus
                        .as_ref()
                        .unwrap()
                        .clone().focus(win,cx);
                    cx.on_release(move |s: &mut Login, cx| {
                        s.task.take();
                        chrome::set_owner_enabled(handle, true);
                        if !mac && !app_password {
                            let l = s.live.clone();
                            cx.spawn(async move |_| {
                                let _ = l.request("appleid_cancel", Value::Null).await;
                            })
                            .detach();
                        }
                    })
                    .detach();
                    let mut login = Login {
                        parent,
                        live,
                        fields,
                        mac,
                        app_password,
                        code: false,
                        status: String::new(),
                        error: false,
                        task: None,
                    };
                    if mac {
                        login.start("mac_import_scan", Value::Null, win, cx)
                    }
                    login
                })
            },
        );
        cx.spawn(async move |_, _| {
            if result.await.is_err() { chrome::set_owner_enabled(handle, true); }
        }).detach();
    }
}
fn date(epoch: i64) -> String {
    let z = epoch.div_euclid(86400) + 719468;
    let era = z.div_euclid(146097);
    let d = z - era * 146097;
    let y = (d - d / 1460 + d / 36524 - d / 146096) / 365;
    let n = d - (365 * y + y / 4 - y / 100);
    let m = (5 * n + 2) / 153;
    let day = n - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = y + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}
struct Login {
    parent: WeakEntity<Ui>,
    live: live::Live,
    fields: [Entity<Edit>; 3],
    mac: bool,
    app_password: bool,
    code: bool,
    status: String,
    error: bool,
    task: Option<Task<()>>,
}
impl Login {
    fn start(&mut self, name: &'static str, args: Value, w: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        self.error = false;
        self.status = match name {
            "mac_import_scan" => L::t("aid.macScanning"),
            "mac_import_apply" => L::t("aid.importing"),
            "appleid_export_log" => L::t("aid.exporting"),
            _ => L::t("aid.working"),
        };
        let live = self.live.clone();
        self.task = Some(cx.spawn_in(w, async move |weak, cx| {
            let result = live.request(name, args).await;
            let _ = weak.update_in(cx, |s, w, cx| {
                s.task = None;
                match result {
                    Err(e) => {
                        s.status = e;
                        s.error = true;
                        if name == "appleid_sign_in" {
                            s.code = false;
                        }
                    }
                    Ok(v) if name == "mac_import_scan" => {
                        if let Some(path) = v[0]["path"].as_str() {
                            s.fields[0].update(cx, |a, _| a.reset(path.into()));
                        }
                        s.status = String::new()
                    }
                    Ok(v) if name == "appleid_export_log" => {
                        s.status = v.as_str().unwrap_or_default().to_owned()
                    }
                    Ok(v) if s.app_password && v["contactsError"].is_string() => {
                        s.status = v["contactsError"].as_str().unwrap_or_default().to_owned();
                        s.error = true;
                        let _ = s.parent.update(cx, |ui, cx| ui.read_existing(cx));
                    }
                    Ok(v) if v["phase"] == "needs_2fa" => {
                        s.code = true;
                        s.status.clear();
                        s.fields[2].read(cx).focus.as_ref().unwrap().clone().focus(w,cx)
                    }
                    Ok(v) => {
                        let _ = s.parent.update(cx, |ui, cx| {
                            if let Some(on) = ui.options.get_mut(10) {
                                *on = true
                            }
                            ui.prefs.message = if v["phase"] == "signing_in" {
                                L::t("aid.pending")
                            } else {
                                String::new()
                            };
                            if name != "fetch_store_catalog" {
                                if matches!(
                                    name,
                                    "save"
                                        | "install_store_plugin"
                                        | "remove_plugin"
                                        | "install_plugin_file"
                                        | "update_all_plugins"
                                ) {
                                    ui.prefs.shop.catalog = Value::Null;
                                }
                                ui.read_existing(cx)
                            };
                            cx.notify();
                        });
                        w.remove_window()
                    }
                }
                cx.notify()
            });
        }));
        cx.notify();
    }
    fn submit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let email = self.fields[0].read(cx).text.trim().to_owned();
        let code = self.fields[2].read(cx).text.trim().to_owned();
        let (name, args) = if self.code {
            if code.len() != 6 || !code.bytes().all(|v| v.is_ascii_digit()) {
                self.status = L::t("aid.codeShort");
                self.error = true;
                cx.notify();
                return;
            }
            ("appleid_submit_2fa", json!({"code":code}))
        } else {
            let secret = self.fields[1].read(cx).text.clone();
            if self.app_password {
                if secret.trim().is_empty() {
                    self.status = L::t("aid.plusContactAuth");
                    self.error = true;
                    cx.notify();
                    return;
                }
                ("appleid_refresh", json!({"password":secret.trim()}))
            } else if self.mac {
                if email.is_empty() {
                    self.status = L::t("aid.pickMac");
                    self.error = true;
                    cx.notify();
                    return;
                }
                (
                    "mac_import_apply",
                    json!({"path":email,"passphrase":secret,"contacts":code}),
                )
            } else {
                if email.is_empty() || secret.is_empty() {
                    self.status = L::t("aid.fill");
                    self.error = true;
                    cx.notify();
                    return;
                }
                ("appleid_sign_in", json!({"email":email,"password":secret}))
            }
        };
        self.fields[1].update(cx, |e, _| e.reset(String::new()));
        if self.code {
            self.fields[2].update(cx, |e, _| e.reset(String::new()));
        }
        self.start(name, args, w, cx)
    }
}
fn login_labels(mac: bool) -> [String; 3] {
        if mac {
            [
                L::t("aid.macFolder"),
                L::t("aid.passphrase"),
                L::t("aid.macContacts"),
            ]
        } else {
            [L::t("aid.email"), L::t("aid.password"), L::t("aid.code")]
        }
}

impl Render for Login {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::LABEL_INDEX.with(|n| n.set(0));
        let end = if self.mac { 354. } else { 280. };
        let title = if self.app_password {
            L::t("aid.plusContactAuth")
        } else if self.mac {
            L::t("aid.macTitle")
        } else {
            L::t("aid.signInTitle")
        };
        let hint = if self.app_password {
            L::t("aid.plusContactAuthHint")
        } else if self.mac {
            L::t("aid.macSelectHint")
        } else {
            L::t("aid.signInHint")
        };
        // The app-password form has only one field, so its longer hint can
        // use the extra space without moving the status area or footer.
        let hint_h = if self.app_password {
            forms::height(cx, &hint, 384.).clamp(48., 104.)
        } else {
            48.
        };
        let mut d = div()
            .size_full()
            .bg(material::dialog_background(w, cx))
            .font_family(ui_face())
            .relative()
            .child(at(0., 0., 378., 39.).window_control_area(WindowControlArea::Drag))
            .child(icon(22., 20., "\u{e77b}", 13., INK))
            .child(strong(txt(38., 20., 337., title.clone(), 13., INK)))
            .child(at(0., 39., 420., 1.).bg(rgb(EDGE)))
            .child(press(
                caption_close(at(380., 0., 40., 39.), 18., 20., 10.),
                1,
                cx,
                |_, w, _| w.remove_window(),
            ).aria_label(L::t("send.close")))
            .child(
                at(18., 56., 384., hint_h)
                    .id("login-hint")
                    .overflow_y_scroll()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(rgb(SUB))
                    .child(hint),
            );
        if self.code {
            d = d.child(
                at(18., 118., 384., 34.)
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(rgb(SUB))
                    .child(L::t("aid.codeHint")),
            );
        }
        let labels = login_labels(self.mac);
        for i in 0..3 {
            if (self.app_password && i != 1) || (!self.mac && ((i == 2) != self.code)) {
                continue;
            }
            let y = if self.app_password {
                56. + hint_h + 12.
            } else if self.code {
                152.
            } else {
                116. + i as f32 * 68.
            };
            let browse = self.mac && i != 1;
            d = d
                .child(strong(txt(18., y, 375., labels[i].clone(), 13., INK)))
                .child(
                    at(18., y + 12., if browse { 303. } else { 384. }, 36.)
                        .child(self.fields[i].clone()),
                );
            if browse {
                d = d.child(click(
                    button(329., y + 12., 73., 36., L::t("aid.browse"), false),
                    20 + i,
                    cx,
                    move |_, w, cx| {
                        let dialog = rfd::AsyncFileDialog::new();
                        let dialog = if i == 0 {
                            dialog
                        } else {
                            dialog.add_filter("vCard", &["vcf"])
                        };
                        pick_path(w, cx, dialog, i == 0, move |s, path, cx| {
                            if let Some(field) = s.fields.get(i) {
                                field.update(cx, |e, _| {
                                    e.reset(path.to_string_lossy().into_owned())
                                });
                            }
                        });
                    },
                ));
            }
        }
        let busy = self.task.is_some();
        let cancel = L::t("set.cancel");
        let primary = if self.app_password {
            L::t("aid.refresh")
        } else if self.mac {
            L::t("aid.import")
        } else if self.code {
            L::t("aid.verify")
        } else {
            L::t("aid.signIn")
        };
        let cancel_w = (pages::measure_text(cx, &cancel, 12., FontWeight::NORMAL) + 18.)
            .ceil().clamp(58., 96.);
        // Leave room for the export link on the sign-in and verification screens.
        let actions_left = if self.mac || self.app_password { 16. } else { 182. };
        let primary_w = (pages::measure_text(cx, &primary, 12., FontWeight::SEMIBOLD) + 18.)
            .ceil().clamp(56., 404. - actions_left - cancel_w - 8.);
        let primary_x = 404. - primary_w;
        let cancel_x = primary_x - 8. - cancel_w;
        if busy {
            d = d
                .child(at(18., end - 56., 384., 4.).bg(rgb(EDGE)))
                .child(at(18., end - 56., 128., 4.).bg(rgb(TEAL)));
        }
        d = d
            .child(
                at(18., end - 40., 384., 38.)
                    .text_size(px(12.))
                    .line_height(px(14.))
                    .id("status")
                    .overflow_y_scroll()
                    .text_color(rgb(if self.error && !busy { RED } else { SUB }))
                    .child(self.status.clone()),
            )
            .child(
                at(0., end, 420., 56.)
                    .bg(rgb(CARD))
                    .border_t_1()
                    .border_color(rgb(EDGE)),
            )
            .child(click(
                button(cancel_x, end + 11., cancel_w, 34., cancel, false),
                2,
                cx,
                |_, w, _| w.remove_window(),
            ).aria_label(L::t("send.close")))
            .child(click(
                button(primary_x, end + 11., primary_w, 34., primary, true)
                    .when(busy, |s| s.opacity(0.5)),
                3,
                cx,
                |s, w, cx| s.submit(w, cx),
            ));
        if !self.mac && !self.app_password && !busy {
            d = d.child(click(
                txt(26., end + 28., cancel_x - 26. - 8., L::t("aid.exportLog"), 12., SUB),
                4,
                cx,
                |s, w, cx| s.start("appleid_export_log", Value::Null, w, cx),
            ))
        }
        let _ = w;
        d.id("login").role(Role::Dialog).aria_label(title)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                match e.keystroke.key.as_str() {
                    "enter" if s.fields.iter().any(|f|f.read(cx).focus.as_ref().is_some_and(|h|h.is_focused(w))) => s.submit(w, cx),
                    "escape" => w.remove_window(),
                    "tab" if e.keystroke.modifiers.shift => w.focus_prev(cx),
                    "tab" => w.focus_next(cx),
                    _ => return,
                }
                cx.stop_propagation()
            }))
    }
}
