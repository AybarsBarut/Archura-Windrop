// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_core::l10n::L;
use windrop_core::relay::{Relay, RelayEnd, RelayRule};
use windrop_core::settings::Settings;
use serde_json::json;
pub(super) const FLOAT_OPTION: usize = 13;
pub(super) const PLUS_OPTION: usize = 14;
pub(super) const MTA_V1_OPTION: usize = 15;
pub(super) const PLUS_NO_FALLBACK_OPTION: usize = 16;
pub(super) const PLUS_APP_PASSWORD_OPTION: usize = 17;
const KEYS: [&str; PLUS_APP_PASSWORD_OPTION + 1] = [
    "Discoverable",
    "LocalSendOn",
    "QuickShareOn",
    "HuaweiShareOn",
    "XiaomiShareOn",
    "MtaOn",
    "ShowTransferSpeed",
    "CheckUpdates",
    "PreviewUpdates",
    "DeleteInstallerAfterInstall",
    "AppleIdOn",
    "PreserveTimestamps",
    "AutoCopyReceivedText",
    "DragFloatWindow",
    "AppleIdPlusOn",
    "MtaV1On",
    "AppleIdPlusNoHeaderFallback",
    "AppleIdPlusAppPasswordContacts",
];
const SHARING_MODULES: [&str; 7] = [
    "mta",
    "mtav1",
    "localsend",
    "quickshare",
    "huaweishare",
    "xiaomi",
    "relay",
];

fn has_sharing_content(available: &[&str], installed: &serde_json::Value) -> bool {
    SHARING_MODULES.iter().any(|m| available.contains(m))
        || installed["plugins"]
            .as_array()
            .is_some_and(|plugins| plugins.iter().any(|p| p["category"] == "protocol"))
}

fn show_sharing_empty_state(
    demo: bool,
    available: &[&str],
    installed: &serde_json::Value,
) -> bool {
    !demo && !installed.is_null() && !has_sharing_content(available, installed)
}

fn option_required_module(index: usize) -> Option<&'static str> {
    match index {
        1 => Some("localsend"),
        2 => Some("quickshare"),
        3 => Some("huaweishare"),
        4 => Some("xiaomi"),
        5 => Some("mta"),
        MTA_V1_OPTION => Some(windrop_core::modules::Modules::MTA_V1),
        FLOAT_OPTION => Some("dragfloat"),
        PLUS_OPTION | PLUS_NO_FALLBACK_OPTION | PLUS_APP_PASSWORD_OPTION => {
            Some(windrop_core::modules::Modules::APPLE_ID_PLUS)
        }
        _ => None,
    }
}

/// Wrapped-text height estimate for the GPUI `Div` rows: CJK glyphs are about
/// one em wide, Latin about 0.55 em. Used to grow fixed description boxes when
/// another locale's text needs more lines than the Chinese original.
pub(super) fn text_height(t: &str, w: f32, size: f32, line: f32) -> f32 {
    let mut lines = 1u32;
    let mut x = 0.0f32;
    for ch in t.chars() {
        if ch == '\n' {
            lines += 1;
            x = 0.;
            continue;
        }
        let cw = if ch.is_ascii() { size * 0.55 } else { size };
        if x + cw > w && x > 0. {
            lines += 1;
            x = cw;
        } else {
            x += cw;
        }
    }
    lines as f32 * line
}

impl Ui {
    pub fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // Saving commits the recorded draft, so leave the recorder idle even
        // when the save request fails and the settings window stays open.
        self.prefs.general.recording = false;
        let mut patch = json!({});
        self.prefs.general.patch(&self.state,&mut patch);
        if let Some(radius)=self.prefs.general.radius {
            if radius!=self.state.card_radius{patch["CardRadius"]=json!(radius)}
        }
        let name = self.edit.text.trim();
        if !name.is_empty() && name != self.name && name.chars().count() <= 64 {
            patch["DeviceName"] = json!(name);
            patch["DeviceNameFromPc"] = json!(null)
        }
        if self.accent != self.state.accent
            && self.state.themes.iter().any(|t| skin::id(t) == self.accent)
        {
            patch["Accent"] = json!(self.accent);
        }
        if self.hub != self.state.hub {
            patch["HubIcon"] = json!(["auto", "desktop", "laptop"][self.hub]);
        }
        if let Some(edge) = self.float_choice {
            patch["DragFloatDock"] = json!(edge);
            for k in ["DragFloatAnchor", "DragFloatX", "DragFloatY"] {
                patch[k] = json!(-1.0);
            }
        }
        if self.tray != self.state.tray {
            patch["TrayIcon"] = json!(["colour", "mono"][self.tray]);
        }
        if self.contacts != self.state.contacts {
            patch["Receive"] = json!(if self.contacts {
                "contacts"
            } else {
                "everyone"
            });
        }
        if self.sort != self.state.sort {
            patch["SortReceivedFiles"] = json!(self.sort)
        }
        if self.state.finder_installed && self.finder_look != self.state.finder_look {
            patch["FinderLook"] = json!(self.finder_look);
        }
        if self.language != self.state.language {
            patch["Language"] = json!(self.language);
        }
        if self.sort_language != self.state.sort_language {
            patch["SortFolderLanguage"] = json!(self.sort_language);
        }
        if self.folder != self.state.folder && !self.folder.is_empty() {
            patch["SaveFolder"] = json!(self.folder)
        }
        {
            let (source, base) = with_update_source(self, |d| (d.source.clone(), d.base.clone()));
            if source != base {
                patch["UpdateSource"] = json!(source);
            }
        }
        for (i, (old, new)) in self.state.options.iter().zip(&self.options).enumerate() {
            let required = option_required_module(i);
            if old != new && required.is_none_or(|m| self.state.available.contains(&m)) {
                patch[KEYS[i]] = json!(new)
            }
        }
        if self.prefs.busy {
            return;
        }
        let current_xiaomi_mode = if self.state.xiaomi_mode == "everyone" {
            "everyone"
        } else {
            "account"
        };
        let xiaomi_mode = self.prefs.xiaomi_mode.unwrap_or(current_xiaomi_mode);
        if xiaomi_mode != current_xiaomi_mode {
            patch["XiaomiMode"] = json!(xiaomi_mode);
        }
        if let Some([info, agent]) = &self.prefs.headers {
            let info = info.read(cx).text.trim();
            let agent = agent.read(cx).text.trim();
            if info.chars().count() > 256 || agent.chars().count() > 256 {
                self.prefs.message = L::t("aid.headerTooLong");
                return;
            }
            if info != self.state.client_info {
                patch["AppleIdClientInfo"] = json!(info)
            }
            if agent != self.state.user_agent {
                patch["AppleIdUserAgent"] = json!(agent)
            }
        }
        if !self.options.get(10).copied().unwrap_or(false) && self.state.contacts {
            patch["Receive"] = json!("everyone");
        }
        let mut commands=match self.prefs.hardware.commands(&self.state.wifi){
            Ok(v)=>v,
            Err(e)=>{self.prefs.message=e;return}
        };
        self.prefs.network.collect(&self.state,&mut patch,&mut commands);
        {
            let relay = with_relay(self, |d| d.clone());
            if relay.rules != relay.base {
                patch["RelayRules"] = json!(Relay::save(&relay.rules));
            }
            if relay.keep != relay.keep_base {
                patch["MtaRelayKeepLocal"] = json!(relay.keep);
            }
            if let Some(on) = relay.on {
                if on != self.state.relay_on && self.state.available.contains(&"relay") {
                    patch["RelayOn"] = json!(on);
                }
            }
        }
        if (patch == json!({}) && commands.is_empty()) || self.demo {
            if self.demo{self.preview_saved_geometry(cx)}
            self.finish_editor(w,cx);
            return;
        }
        let Some(l) = self.live.clone() else { return };
        let language = (self.language != self.state.language).then(|| self.language.clone());
        self.prefs.busy = true;
        cx.spawn_in(w, async move |weak, cx| {
            let result = async{
                if !commands.is_empty(){l.request("hardware_options",json!(commands)).await?;}
                if patch!=json!({}){l.request("save", patch).await?;}
                Ok::<_,String>(())
            }.await;
            let _ = weak.update_in(cx, |ui, w, cx| {
                ui.prefs.busy = false;
                match result {
                    Ok(_) => {
                        if let Some(code) = language.as_deref() {
                            L::use_lang(code);
                            cx.refresh_windows();
                        }
                        with_update_source(ui, |d| {
                            d.base = d.source.clone();
                            d.open = false;
                        });
                        ui.finish_editor(w,cx)
                    }
                    Err(e) => {
                        ui.prefs.message = e;
                        cx.notify()
                    }
                }
            });
        })
        .detach();
    }
    pub(super) fn switch(&self, index: usize, y: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.options.get(index).copied().unwrap_or(false);
        accessibility::toggle(click(
            pages::toggle(482., y, on, self.still),
            800 + index,
            cx,
            move |s, w, cx| {
                if matches!(
                    index,
                    PLUS_OPTION | PLUS_NO_FALLBACK_OPTION | PLUS_APP_PASSWORD_OPTION
                ) {
                    s.apply_immediate_option(index, w, cx);
                } else if let Some(v) = s.options.get_mut(index) {
                    *v = !*v
                }
            },
        ), L::t(["set.discoverable","ls.on","qs.on","hw.on","mx.on","mta.on",
            "set.showSpeed","set.checkUpdates","set.previewUpdates","set.deleteInstaller",
            "aid.on","set.preserveTimestamps","set.autoCopyText","set.dragFloat",
            "store.item.appleidplus","mtav1.on","aid.plusNoFallback","aid.plusContactAuth"][index]), on)
    }

    // Plus selects the helper and its options for the next sign-in or refresh.
    // Apply them immediately so the account dialog cannot use a stale draft.
    fn apply_immediate_option(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.prefs.busy {
            return;
        }
        let Some(old) = self.options.get(index).copied() else {
            return;
        };
        if self.demo {
            self.options[index] = !old;
            cx.notify();
            return;
        }
        let Some(live) = self.live.clone() else {
            return;
        };
        let key = KEYS[index];
        self.options[index] = !old;
        self.prefs.busy = true;
        cx.notify();
        cx.spawn_in(w, async move |weak, cx| {
            let result = live.request("save", json!({key: !old})).await;
            let _ = weak.update_in(cx, |ui, _, cx| {
                ui.prefs.busy = false;
                match result {
                    Ok(_) => {
                        if let Some(v) = ui.state.options.get_mut(index) {
                            *v = !old;
                        }
                        ui.read_existing(cx);
                    }
                    Err(error) => {
                        ui.options[index] = old;
                        ui.prefs.message = error;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub fn section(&self, win: &Window, cx: &mut Context<Self>) -> Div {
        let mut list = div().relative().w_full().h(px(584.));
        match self.tab {
            1 => return self.network_page(cx),
            2 => return self.apple_section(cx),
            3 => {
                let has=|id:&str|self.demo || self.state.available.contains(&id);
                let xiaomi_everyone = self.prefs.xiaomi_mode.unwrap_or(
                    if self.state.xiaomi_mode == "everyone" { "everyone" } else { "account" },
                ) == "everyone";
                let mut top=16.;
                for (key,module,title_key,desc_key) in [
                    (5,"mta","mta.on","mta.onHint"),
                    (MTA_V1_OPTION,"mtav1","mtav1.on","mtav1.onHint"),
                    (1,"localsend","ls.on","ls.onHint"),
                    (2,"quickshare","qs.on","qs.hint"),
                    (3,"huaweishare","hw.on","hw.hint"),
                    (4,"xiaomi","mx.on","mx.onHint"),
                ]{
                    if !has(module){continue}
                    let title=L::t(title_key);
                    let desc=L::t(if module=="xiaomi" && xiaomi_everyone { "mx.mode.everyoneHint" } else { desc_key });
                    let badge=L::t("aid.experimental");
                    if module=="xiaomi" {
                        let (next,height)=self.xiaomi_card(list,top,format!("{title}  ·  {badge}"),desc,cx);
                        list=next; top+=height+forms::GAP;
                        continue
                    }
                    let mut protocol=forms::Group::new();
                    let desc=thai::wrap(cx,desc,432.,12.);
                    let detail=forms::height(cx,&desc,432.);
                    protocol.append(48.+detail,div()
                        .child(at(32.,12.,432.,20.).flex().items_center().gap(px(8.))
                            .child(strong(label(title,13.,INK)).min_w_0().truncate())
                            .child(label(badge,11.,SUB).flex_none().px(px(6.)).shape(Part::Chip, 4.).bg(rgb(BG))))
                        .child(forms::note(32.,36.,432.,detail,desc))
                        .child(self.switch(key,12.,cx)));
                    if module=="mta" {
                        if let Ok(pc) = std::env::var("COMPUTERNAME") {
                            let pc = pc.trim();
                            if !pc.is_empty() && pc.chars().count() < 8 {
                                let warn = thai::wrap(cx, L::f("mta.shortName", &[&pc]), 464., 12.);
                                let wh = forms::height(cx, &warn, 464.);
                                protocol.append(
                                    22. + wh,
                                    div()
                                        .child(forms::rule(56., 0.))
                                        .child(forms::note(56., 10., 464., wh, warn).text_color(rgb(0xc87a19))),
                                );
                            }
                        }
                    }
                    if module == "mtav1"
                        && matches!(
                            self.state.wifi["mode"].as_str(),
                            Some("concurrent" | "dedicated")
                        )
                    {
                        let warn = thai::wrap(cx, L::t("mtav1.concurrentHint"), 464., 12.);
                        let wh = forms::height(cx, &warn, 464.);
                        protocol.append(
                            22. + wh,
                            div()
                                .child(forms::rule(56., 0.))
                                .child(forms::note(56., 10., 464., wh, warn).text_color(rgb(0xc87a19))),
                        );
                    }
                    list=protocol.place(list,&mut top);
                }
                if has("relay"){
                    let (next,height)=self.relay_card(list,top,cx);
                    list=next;
                    top+=height+10.;
                }
                if let Some(plugins) = self.prefs.installed["plugins"].as_array() {
                    for (i, p) in plugins
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| p["category"] == "protocol")
                    {
                        let (card, height) = self.option_card(i, p, top, true, cx);
                        list = list.child(card);
                        top += height + 10.;
                    }
                }
                if show_sharing_empty_state(
                    self.demo,
                    &self.state.available,
                    &self.prefs.installed,
                ) {
                    let mut empty = forms::Group::new();
                    let title = L::t("mta.emptyTitle");
                    let hint = thai::wrap(cx, L::t("mta.emptyHint"), 488., 12.);
                    let btn_label = L::t("mta.openPlugins");
                    let detail = forms::height(cx, &hint, 488.);
                    let btn_w = forms::grid(
                        pages::measure_text(cx, &btn_label, 12., FontWeight::SEMIBOLD) + 28.,
                    )
                    .clamp(120., 260.);
                    empty.append(
                        92. + detail,
                        div()
                            .child(strong(txt(32., 22., 488., title, 13., INK)))
                            .child(forms::note(32., 36., 488., detail, hint))
                            .child(click(
                                button(32., 48. + detail, btn_w, 32., btn_label, true),
                                80601,
                                cx,
                                |s, w, cx| {
                                    s.prefs.shop.select_protocol_category();
                                    if let Some(parent) = s.nav.parent.clone() {
                                        w.defer(cx, move |w, cx| {
                                            let _ = parent.update(cx, |ui, cx| ui.navigate(Some(4), w, cx));
                                        });
                                    } else {
                                        s.select_tab(4, cx);
                                    }
                                },
                            )),
                    );
                    list = empty.place(list, &mut top);
                }
                list = list.h(px(top + 10.));
            }
            4 => return self.modules(cx),
            5 => return self.store(cx),
            6 => return self.hardware_page(cx),
            8 => return self.mcp_page(cx),
            i if i >= apps::FIRST => return self.app_page(cx),
            7 => {
                let mut top = 16.;
                list = self.about_header(list, &mut top, win, cx);
                let mut checks = self.update_heading(cx);
                if !self.prefs.updates_expanded {
                    list = checks.place(list, &mut top);
                    return self.about_support(list, &mut top, cx);
                }
                for (i,key,hint) in [(7,"set.checkUpdates",L::t("set.updates.hint")),(8,"set.previewUpdates",String::new())]{
                    let cy=checks.row(cx,L::t(key),hint,40.,false);
                    checks.child(self.switch(i,cy-10.,cx));
                }
                let source_y = top + checks.row(cx, L::t("set.updateSource"), L::t("set.updateSourceHint"), 160., false) - 16.;
                let cy = checks.row(cx, L::t("set.deleteInstaller"), L::t("set.deleteInstallerHint"), 40., false);
                checks.child(self.switch(9, cy - 10., cx));
                list = checks.place(list, &mut top);
                list = self.about_support(list, &mut top, cx);
                // 更新下载源（同 WPF UpdateSourceBox）：auto / github / mirrors。
                // Snapshot has no update_source field, so the draft reads the
                // saved value from settings.json (same as RelayDraft::load).
                let draft = with_update_source(self, |d| d.clone());
                let choices = update_source_choices();
                let selected = choices
                    .iter()
                    .position(|(v, _)| *v == draft.source)
                    .unwrap_or(0);
                let open = draft.open;
                list = list
                    .child(click(
                        panel(
                            360.,source_y,160.,32.,6.,if open{TINT}else{skin::DIALOG},
                        )
                        .child(txt(12.,16.,120.,choices[selected].1.clone(),12.,INK))
                        .child(icon(144.,16.,"\u{e70d}",9.,SUB)),
                        931_000,
                        cx,
                        move |s, _, _| {
                            with_update_source(s, |d| d.open = !d.open);
                        },
                    ));
                if open {
                    let n = choices.len();
                    let mh = 8. + n as f32 * 28.;
                    let mut menu = panel(360.,source_y-4.-mh,160.,mh,6.,CARD)
                        .restyle(Part::Popup).shadow(motion::popup_shadow(1.))
                        .occlude()
                        .id(("update-source-picker", 0usize));
                    for (i, (value, name)) in choices.into_iter().enumerate() {
                        let sel = i == selected;
                        let mut row = at(4., 4. + i as f32 * 28., 152., 28.).shape(Part::Chip, 5.);
                        if sel {
                            row = row.bg(rgb(TINT));
                        } else {
                            row = row.hover(|s| s.bg(rgb(TINT)));
                        }
                        let entry = press(row, 931_100 + i, cx, move |s, _, _| {
                            let value = value.clone();
                            with_update_source(s, |d| {
                                d.source = value;
                                d.open = false;
                            });
                        });
                        let text = txt(8., 14., 136., name, 12., if sel { TEAL } else { INK });
                        let text = if sel { strong(text) } else { text };
                        menu = menu.child(entry.child(text));
                    }
                    list = list
                        .child(at(0.,0.,forms::WIDTH,top+12.).occlude().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|s, _, _, cx| {
                                with_update_source(s, |d| d.open = false);
                                cx.notify()
                            }),
                        ))
                        .child(menu);
                }
            }
            _ => {}
        }
        list
    }

    /// 设置 › 互传与中继 › 中继：按规则转发。
    ///
    /// 卡片自己维护草稿状态（规则表、来源/去向选择、扫描、保留本地），
    /// 保存时由 `save()` 写回 `RelayRules` / `MtaRelayKeepLocal` / `RelayOn`。
    pub(super) fn relay_card(
        &self,
        mut list: Div,
        y: f32,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        const X: f32 = 31.;
        const W: f32 = 490.;
        const ID: usize = 920_000;
        const WARN: u32 = 0xbf6a02;
        const PALETTE: [u32; 4] = [TEAL, 0x2e9e5b, 0xd08010, 0x8e5bd6];
        let draft = with_relay(self, |d| d.clone());
        let ends = self.relay_ends(&draft.rules);
        let settings = self.relay_settings();
        let blockers = draft
            .rules
            .iter()
            .map(|r| Relay::blocker(r, &settings))
            .collect::<Vec<_>>();

        // 流程图：左列来源、中间本机、右列去向；来源/去向不截断（同 WPF RelayFlow）。
        let mut srcs: Vec<RelayEnd> = Vec::new();
        let mut tgts: Vec<RelayEnd> = Vec::new();
        for r in &draft.rules {
            if !srcs.iter().any(|e| e.same(&r.from)) {
                srcs.push(r.from.clone());
            }
            if !tgts.iter().any(|e| e.same(&r.to)) {
                tgts.push(r.to.clone());
            }
        }
        let rows = srcs.len().max(tgts.len()).max(1);
        let lane = 46.;
        let rows_h = lane * rows as f32 - 10.;
        let no_rules = draft.rules.is_empty();
        // 没有规则时只画两行文字（同 WPF 的 48 高空画布）。
        let flow_h = if no_rules { 48. } else { 22. + rows_h + 28. };

        let mut rules_h = 0.;
        for why in &blockers {
            rules_h += if why.is_empty() { 34. } else { 52. } + 6.;
        }
        if draft.rules.is_empty() {
            rules_h = 26.;
        }

        let hint = forms::wrap_hint(cx, L::t("relay.hint"), 432.);
        let detail=forms::height(cx,&hint,432.);
        let fy = y + 52.+detail;
        let rules_y = fy + flow_h + 10.;
        let py = rules_y + rules_h + 10.;
        let by = py + 38.;
        let sy = by + 36.;
        let sep = sy + 38.;
        let ky = sep + 12.;
        let on = draft.on.unwrap_or(self.state.relay_on);
        let keep_hint=thai::wrap(cx,L::t("mta.keepLocalHint"),408.,12.);
        let keep_h=forms::height(cx,&keep_hint,408.);
        let h = if on {ky+40.+keep_h-y}else{48.+detail};

        list = list.child(panel(16., y, 520., h, 8., CARD));
        list = list.child(strong(txt(X, y + 22., 340., L::t("relay.title"), 13., INK)));
        list = list.child(accessibility::toggle(click(
            pages::toggle(482., y + 12., on,self.still),
            ID + 5,
            cx,
            move |s, _, _| {
                with_relay(s, |d| {
                    d.on = Some(!on);
                    d.status.clear();
                })
            },
        ), L::t("relay.title"), on));
        list=list.child(forms::note(32.,y+36.,432.,detail,hint));
        if !on {return (list,h)}

        // 列标题与流程图
        if no_rules {
            list = list.child(center(276., fy + 16., 470., L::t("relay.noRulesFlow"), 12.5, SUB));
            list = list.child(txt(X, fy + 38., 470., L::t("relay.others"), 10.5, SUB));
        } else {
            list = list.child(center(112.5, fy + 10., 130., L::t("relay.colFrom"), 10.5, SUB));
            list = list.child(center(276., fy + 10., 92., L::t("relay.colPc"), 10.5, SUB));
            list = list.child(center(439.5, fy + 10., 130., L::t("relay.colTo"), 10.5, SUB));
            let t0 = fy + 22.;
            let mid = t0 + rows_h / 2.;
            let lane_y = |i: usize| t0 + i as f32 * lane + 18.;
            // 每条规则一根曲线：来源框右缘 → 本机左缘，本机右缘 → 去向框左缘。
            // 可用画目标色 2px 实线，被挡住的画灰色 1.5px 虚线（同 WPF Arrow）。
            let arrows = draft
                .rules
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let si = srcs.iter().position(|e| e.same(&r.from)).unwrap_or(0);
                    let ti = tgts.iter().position(|e| e.same(&r.to)).unwrap_or(0);
                    (
                        lane_y(si) - fy,
                        lane_y(ti) - fy,
                        blockers[i].is_empty(),
                        PALETTE[ti % PALETTE.len()],
                    )
                })
                .collect::<Vec<_>>();
            let mid_local = mid - fy;
            list = list.child(
                at(0., fy, 520., flow_h).child(
                    canvas(
                        |_, _, _| (),
                        move |b, _, w, _| {
                            let pt = |x: f32, y: f32| b.origin + point(px(logical_x(x, 520.)), px(y));
                            let arrow = |a: Point<Pixels>,
                                         end: Point<Pixels>,
                                         work: bool,
                                         c: u32,
                                         w: &mut Window| {
                                let color = if work { rgb(c) } else { rgb(SUB) };
                                let dx = (end.x - a.x) * 0.5;
                                let direction = if end.x < a.x { -1. } else { 1. };
                                let mut path =
                                    PathBuilder::stroke(px(if work { 2. } else { 1.5 }));
                                if !work {
                                    path = path.dash_array(&[px(3.), px(3.)]);
                                }
                                path.move_to(a);
                                path.cubic_bezier_to(
                                    point(end.x - px(6. * direction), end.y),
                                    point(a.x + dx, a.y),
                                    point(end.x - dx, end.y),
                                );
                                if let Ok(shape) = path.build() {
                                    w.paint_path(shape, color);
                                }
                                let mut head = PathBuilder::fill();
                                head.move_to(end);
                                head.line_to(point(end.x - px(7. * direction), end.y - px(4.)));
                                head.line_to(point(end.x - px(7. * direction), end.y + px(4.)));
                                head.close();
                                if let Ok(shape) = head.build() {
                                    w.paint_path(shape, color);
                                }
                            };
                            for (sy, ty, work, c) in arrows {
                                arrow(
                                    pt(X + 163., sy),
                                    pt(230., mid_local + (sy - mid_local) * 0.25),
                                    work,
                                    c,
                                    w,
                                );
                                arrow(
                                    pt(322., mid_local + (ty - mid_local) * 0.25),
                                    pt(358., ty),
                                    work,
                                    c,
                                    w,
                                );
                            }
                        },
                    )
                    .size_full(),
                ),
            );
            list = list.child(panel(230., mid - 21., 92., 42., 8., CARD));
            list = list.child(center(276., mid, 88., "windrop", 11.5, INK));
            for (i, e) in srcs.iter().enumerate() {
                let by = lane_y(i) - 18.;
                list = list
                    .child(panel(X, by, 163., 36., 6., PANEL))
                    .child(txt(X + 9., by + 13., 145., e.name.clone(), 12., INK))
                    .child(txt(
                        X + 9.,
                        by + 26.,
                        145.,
                        RelayEnd::protocol_label(&e.protocol),
                        10.,
                        SUB,
                    ));
            }
            for (i, e) in tgts.iter().enumerate() {
                let by = lane_y(i) - 18.;
                list = list
                    .child(
                        panel(358., by, 163., 36., 6., PANEL)
                            .border_color(rgb(PALETTE[i % PALETTE.len()])),
                    )
                    .child(txt(367., by + 13., 145., e.name.clone(), 12., INK))
                    .child(txt(
                        367.,
                        by + 26.,
                        145.,
                        RelayEnd::protocol_label(&e.protocol),
                        10.,
                        SUB,
                    ));
            }
            list = list.child(txt(
                X,
                t0 + rows_h + 16.,
                470.,
                L::t("relay.others"),
                10.5,
                SUB,
            ));
        }

        // 规则表
        let mut ry = rules_y;
        if draft.rules.is_empty() {
            list = list.child(txt(X, ry + 13., W, L::t("relay.noRules"), 11.5, SUB));
            ry += 26.;
        }
        for (i, r) in draft.rules.iter().enumerate() {
            let why = &blockers[i];
            let rh = if why.is_empty() { 34. } else { 52. };
            let line = if why.is_empty() { 17. } else { 15. };
            list = list.child(panel(X, ry, W, rh, 6., PANEL));
            list = list.child(txt(
                X + 13.,
                ry + line,
                306.,
                format!("{} → {}", r.from.name, r.to.name),
                12.5,
                INK,
            ));
            list = list.child(
                at(360., ry + line - 9., 118., 18.)
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(label(
                        format!(
                            "{} · {}",
                            RelayEnd::protocol_label(&r.from.protocol),
                            RelayEnd::protocol_label(&r.to.protocol)
                        ),
                        9.5,
                        SUB,
                    )),
            );
            if !why.is_empty() {
                list = list.child(txt(
                    X + 13.,
                    ry + 34.,
                    430.,
                    format!("⚠ {why}"),
                    10.5,
                    WARN,
                ));
            }
            list = list.child(click(
                center(X + W - 16., ry + rh / 2., 22., "✕", 12., SUB),
                ID + 400 + i,
                cx,
                move |s, _, _| {
                    with_relay(s, |d| {
                        if i < d.rules.len() {
                            d.rules.remove(i);
                        }
                        d.status.clear();
                    })
                },
            ).aria_label(format!("{} · {} → {}", L::t("set.remove"), r.from.name, r.to.name)));
            ry += rh + 6.;
        }

        // 来源 / 去向
        let (ft, fc) = match &draft.from {
            Some(e) => (e.label(), INK),
            None => (L::t("relay.from"), SUB),
        };
        let (tt, tc) = match &draft.to {
            Some(e) => (e.label(), INK),
            None => (L::t("relay.to"), SUB),
        };
        let open_from = draft.open == Some(0);
        let open_to = draft.open == Some(1);
        list = list.child(panel(X, py, 205., 30., 6., if open_from { TINT } else { PANEL }));
        list = list.child(txt(X + 10., py + 15., 168., ft.clone(), 12., fc));
        list = list.child(icon(X + 188., py + 15., "\u{e70d}", 9., SUB));
        list = list.child(click(at(X, py, 205., 30.), ID + 100, cx, move |s, _, _| {
            with_relay(s, |d| d.open = if d.open == Some(0) { None } else { Some(0) });
        }).aria_label(if draft.from.is_some() {
            format!("{} · {}", L::t("relay.from"), ft)
        } else { ft }).aria_expanded(open_from));
        list = list.child(center(251., py + 15., 24., if rtl() { "←" } else { "→" }, 12., SUB));
        list = list.child(panel(266., py, 205., 30., 6., if open_to { TINT } else { PANEL }));
        list = list.child(txt(276., py + 15., 168., tt.clone(), 12., tc));
        list = list.child(icon(455., py + 15., "\u{e70d}", 9., SUB));
        list = list.child(click(at(266., py, 205., 30.), ID + 101, cx, move |s, _, _| {
            with_relay(s, |d| d.open = if d.open == Some(1) { None } else { Some(1) });
        }).aria_label(if draft.to.is_some() {
            format!("{} · {}", L::t("relay.to"), tt)
        } else { tt }).aria_expanded(open_to));

        // 添加 / 双向 / 扫描
        list = list.child(click(
            chip(X, by, 96., 30., L::t("relay.add"), true),
            ID + 102,
            cx,
            move |s, _, _| relay_push(s, false),
        ));
        list = list.child(click(
            chip(135., by, 112., 30., L::t("relay.addBoth"), false),
            ID + 103,
            cx,
            move |s, _, _| relay_push(s, true),
        ));
        let scanning = draft.scanning;
        let mut scan = chip(255., by, 118., 30., L::t("relay.scan"), false);
        if scanning {
            scan = scan.opacity(0.45);
        }
        list = list.child(click(scan, ID + 104, cx, move |s, _, cx| {
            if with_relay(s, |d| d.scanning) {
                return;
            }
            with_relay(s, |d| {
                d.scanning = true;
                d.status.clear();
            });
            // 扫描只开 8 秒发现。没有主窗口时不要把侧面板拉出来，结束后把发现关回去；
            // 有主窗口时 shell 用 `visible || looking` 管着 Look，这里不动它。
            let visible = main_panels_open(cx);
            if let Some(l) = s.live.clone() {
                l.send(live::Action::Look(true, visible));
            }
            cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(8))
                    .await;
                let _ = weak.update(cx, |ui, cx| {
                    with_relay(ui, |d| d.scanning = false);
                    if !visible && !main_panels_open(cx) {
                        if let Some(l) = ui.live.clone() {
                            l.send(live::Action::Look(false, false));
                        }
                    }
                    cx.notify()
                });
            })
            .detach();
        }));

        if !draft.rules.is_empty() {
            let working = blockers.iter().filter(|b| b.is_empty()).count();
            let note = if working == draft.rules.len() {
                L::f("relay.rulesCount", &[&draft.rules.len()])
            } else {
                L::f("relay.rulesSome", &[&working, &draft.rules.len()])
            };
            list = list.child(
                at(373., by + 12., 148., 18.)
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(label(note, 10.5, SUB)),
            );
        }
        let (st, sc) = if scanning {
            (L::t("relay.scanning"), TEAL)
        } else {
            (draft.status.clone(), SUB)
        };
        list = list.child(para(X, sy, W, 34., st, 11., sc));

        // 保留本地
        list = list.child(at(X, sep, W, 1.).bg(rgb(EDGE)));
        let keep = draft.keep;
        list = list.child(accessibility::toggle(click(
            pages::toggle(482., ky, keep,self.still),
            ID + 6,
            cx,
            move |s, _, _| {
                with_relay(s, |d| d.keep = !d.keep);
            },
        ), L::t("mta.keepLocal"), keep));
        list=list.child(txt(56.,ky+10.,408.,L::t("mta.keepLocal"),13.,INK))
            .child(forms::note(56.,ky+24.,408.,keep_h,keep_hint));
        // 设备下拉：列出全部端点，放不下时限制在卡片内滚动（同 WPF ComboBox）。
        if let Some(which) = draft.open {
            let pick_x = if which == 0 { X } else { 266. };
            let n = ends.len();
            let full = if n == 0 { 34. } else { 8. + n as f32 * 30. };
            let below = (y + h - 6. - (py + 34.)).max(34.);
            let above = (py - 6. - (y + 4.)).max(34.);
            let down = full <= below || below >= above;
            let mh = full.min(if down { below } else { above });
            let pm = if down { py + 34. } else { py - mh - 4. };
            list = list.child(
                at(16., y, 520., h).occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, _| {
                        with_relay(s, |d| d.open = None);
                    }),
                ),
            );
            let mut menu = panel(pick_x, pm, 205., mh, 6., CARD)
                .restyle(Part::Popup).shadow(motion::popup_shadow(1.))
                .occlude()
                .id(("relay-picker", which as usize))
                .overflow_y_scroll()
                .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()));
            let mut body = div()
                .relative()
                .w_full()
                .h(px(if n == 0 { 34. } else { 8. + n as f32 * 30. }))
                .flex_shrink_0();
            if ends.is_empty() {
                body = body.child(txt(10., 17., 185., L::t("def.noNearby"), 11.5, SUB));
            }
            for (i, e) in ends.iter().enumerate() {
                let opt = e.clone();
                let sel = if which == 0 {
                    draft.from.as_ref().is_some_and(|v| v.same(&opt))
                } else {
                    draft.to.as_ref().is_some_and(|v| v.same(&opt))
                };
                let mut row = at(4., 4. + i as f32 * 30., 197., 30.);
                if sel {
                    row = row.bg(rgb(TINT)).shape(Part::Chip, 5.);
                }
                let id = ID + if which == 0 { 200 + i } else { 300 + i };
                let entry = click(row, id, cx, move |s, _, _| {
                    let opt = opt.clone();
                    with_relay(s, |d| {
                        if which == 0 {
                            d.from = Some(opt);
                        } else {
                            d.to = Some(opt);
                        }
                        d.open = None;
                        d.status.clear();
                    })
                });
                body = body.child(entry.child(txt(10., 15., 179., e.label(), 12., INK)));
            }
            menu = menu.child(body);
            list = list.child(menu);
        }
        (list, h)
    }

    /// 中继可选的设备端点：已有规则里的端点 + 当前发现的设备。
    fn relay_ends(&self, rules: &[RelayRule]) -> Vec<RelayEnd> {
        let mut out: Vec<RelayEnd> = Vec::new();
        let mut push = |e: RelayEnd| {
            if !out.iter().any(|v| v.same(&e)) {
                out.push(e);
            }
        };
        for r in rules {
            push(r.from.clone());
            push(r.to.clone());
        }
        for d in &self.state.raw_peers {
            let Some(obj) = d.as_object() else { continue };
            let flag = |k: &str| obj.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
            if flag("forAsk") || flag("stale") {
                continue;
            }
            let Some(id) = obj.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or(id);
            let protocol = match obj.get("protocol").and_then(|v| v.as_str()) {
                None | Some("") => RelayEnd::AIRDROP,
                Some(RelayEnd::XIAOMI_LYRA) => RelayEnd::XIAOMI,
                Some(v) => v,
            };
            if !RelayEnd::supports(protocol) {
                continue;
            }
            let key = if protocol == RelayEnd::LOCAL_SEND { id } else { name };
            push(RelayEnd::new(protocol, key, name));
        }
        out
    }

    /// 用界面上尚未保存的开关值拼一份设置，供 `Relay::blocker` 判断规则可用性。
    fn relay_settings(&self) -> Settings {
        let o = |i: usize| self.options.get(i).copied().unwrap_or(false);
        Settings {
            discoverable: o(0),
            local_send_on: o(1),
            quick_share_on: o(2),
            huawei_share_on: o(3),
            xiaomi_share_on: o(4),
            mta_on: o(5),
            ..Settings::default()
        }
    }
}

/// 中继编辑器草稿。`Ui` 不能加字段，状态就跟着这里走；
/// 每个设置窗口一个 `owner`，换窗口时从磁盘重新读。
#[derive(Clone, Default)]
struct RelayDraft {
    owner: u64,
    rules: Vec<RelayRule>,
    base: Vec<RelayRule>,
    keep: bool,
    keep_base: bool,
    on: Option<bool>,
    from: Option<RelayEnd>,
    to: Option<RelayEnd>,
    open: Option<u8>,
    status: String,
    scanning: bool,
}

impl RelayDraft {
    fn load(ui: &Ui, owner: u64) -> Self {
        let mut d = Self {
            owner,
            ..Self::default()
        };
        if ui.demo {
            let air = |n: &str| RelayEnd::new(RelayEnd::AIRDROP, n, n);
            d.rules = vec![
                RelayRule {
                    from: air("iPhone"),
                    to: air("MacBook Air"),
                },
                RelayRule {
                    from: air("iPhone 15 Pro Max"),
                    to: air("iPad Pro"),
                },
            ];
            d.on = Some(true);
            d.keep = true;
            d.from = Some(air("iPhone"));
            d.to = Some(air("MacBook Air"));
        } else if let Ok(paths) = AppPaths::discover() {
            if let Ok(s) = SettingsRepository(paths.settings).load() {
                d.rules = Relay::load(&s.relay_rules);
                d.keep = s.mta_relay_keep_local;
                d.on = Some(s.relay_on);
            }
        }
        d.base = d.rules.clone();
        d.keep_base = d.keep;
        d
    }
}

/// 更新下载源草稿（同 `RelayDraft`，按设置窗口 owner 存，避免改动 main.rs 的 `Ui`）。
#[derive(Clone, Default)]
pub(super) struct UpdateSourceDraft {
    pub(super) owner: u64,
    pub(super) source: String,
    pub(super) base: String,
    pub(super) open: bool,
}

static UPDATE_SOURCE: std::sync::Mutex<Option<UpdateSourceDraft>> = std::sync::Mutex::new(None);

/// 与 WPF `UpdateSourceBox` / `Updater.Mirrors` 相同的有限选项集合：
/// `auto`、`github`，再加上每个镜像源 URL。
fn update_source_choices() -> Vec<(String, String)> {
    let mut out = vec![
        ("auto".to_string(), L::t("set.updateSource.auto")),
        ("github".to_string(), L::t("set.updateSource.github")),
    ];
    for (i, mirror) in windrop_core::updater::MIRRORS.iter().enumerate() {
        let n = i + 1;
        out.push(((*mirror).to_string(), L::f("set.updateSource.mirror", &[&n])));
    }
    out
}

/// 读取当前设置窗口的草稿；新窗口首次访问时从 settings.json 取 `update_source`。
pub(super) fn with_update_source<T>(ui: &Ui, f: impl FnOnce(&mut UpdateSourceDraft) -> T) -> T {
    let mark = relay_mark(ui);
    let mut slot = UPDATE_SOURCE.lock().unwrap_or_else(|e| e.into_inner());
    let stale = match slot.as_ref() {
        Some(d) => mark != 0 && d.owner != mark,
        None => true,
    };
    if stale {
        let mut source = "auto".to_string();
        if !ui.demo {
            if let Ok(paths) = AppPaths::discover() {
                if let Ok(s) = SettingsRepository(paths.settings).load() {
                    source = s.update_source;
                }
            }
        }
        *slot = Some(UpdateSourceDraft {
            owner: mark,
            base: source.clone(),
            source,
            open: false,
        });
    }
    f(slot.get_or_insert_with(UpdateSourceDraft::default))
}

static RELAY: std::sync::Mutex<Option<RelayDraft>> = std::sync::Mutex::new(None);

/// Drop per-window drafts (relay rules, update source) when a fresh settings
/// window is created, so cancelled edits do not leak into the next session.
pub(super) fn reset_drafts() {
    *UPDATE_SOURCE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *RELAY.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn relay_mark(ui: &Ui) -> u64 {
    ui.prefs
        .headers
        .as_ref()
        .map_or(0, |h| h[0].entity_id().as_u64())
}

fn with_relay<T>(ui: &Ui, f: impl FnOnce(&mut RelayDraft) -> T) -> T {
    let mark = relay_mark(ui);
    let mut slot = RELAY.lock().unwrap_or_else(|e| e.into_inner());
    let stale = match slot.as_ref() {
        Some(d) => mark != 0 && d.owner != mark,
        None => true,
    };
    if stale {
        *slot = Some(RelayDraft::load(ui, mark));
    }
    let draft = slot.get_or_insert_with(RelayDraft::default);
    f(draft)
}

/// 添加规则（`both` 时同时加一条反向规则），结果写进状态行。
fn relay_push(ui: &mut Ui, both: bool) {
    with_relay(ui, |d| {
        let (Some(from), Some(to)) = (d.from.clone(), d.to.clone()) else {
            d.status = L::t("relay.pickBoth");
            return;
        };
        if from.same(&to) {
            d.status = L::t("relay.samePair");
            return;
        }
        let first = Relay::add(
            &mut d.rules,
            RelayRule {
                from: from.clone(),
                to: to.clone(),
            },
        );
        match first {
            None => {
                d.status = L::t("relay.samePair");
                return;
            }
            Some(true) if !both => {
                d.status = L::f("relay.replaced", &[&from.name, &to.name])
            }
            _ => d.status.clear(),
        }
        if both {
            let back = Relay::add(
                &mut d.rules,
                RelayRule {
                    from: to.clone(),
                    to: from.clone(),
                },
            );
            if first == Some(true) || back == Some(true) {
                // 与 WPF 一致：双向都加后只要有一条顶掉了旧规则，就提示旧来源改走新设备。
                d.status = L::f("relay.replacedSome", &[&from.name, &to.name]);
            }
        }
    });
}

/// 当前有没有主面板 / 发送窗口（shell 的 `visible`）。
fn main_panels_open(cx: &gpui::App) -> bool {
    cx.windows()
        .iter()
        .filter_map(|h| h.downcast::<Ui>())
        .any(|h| h.read(cx).is_ok_and(|u| matches!(u.page, Page::Main | Page::Send)))
}

fn para(x: f32, y: f32, w: f32, h: f32, t: String, size: f32, c: u32) -> Div {
    at(x, y, w, h)
        .text_size(px(size * fonts::arabic_scale(&t)))
        .line_height(px(size + 4.))
        .text_color(rgb(c))
        .child(t)
}

fn chip(x: f32, y: f32, w: f32, h: f32, t: String, primary: bool) -> Div {
    panel(x, y, w, h, 6., if primary { TEAL } else { skin::DIALOG })
        .border_color(rgb(if primary { TEAL } else { 0xd6d6d6 }))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .px(px(4.))
        .child(label(t, 12., if primary { ON_ACCENT } else { INK }).min_w_0().truncate())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn sharing_content_requires_protocol_or_relay_module_or_plugin() {
        assert!(!has_sharing_content(&["radar"], &json!({})));
        assert!(!has_sharing_content(
            &["radar"],
            &json!({"plugins": [{"id": "x", "category": "tool"}]}),
        ));
        assert!(has_sharing_content(&["radar", "mtav1"], &json!({})));
        assert!(has_sharing_content(&["radar", "relay"], &json!({})));
        assert!(has_sharing_content(
            &["radar"],
            &json!({"plugins": [{"id": "x", "category": "protocol"}]}),
        ));
    }

    #[::core::prelude::v1::test]
    fn empty_state_waits_for_installed_plugins_to_load() {
        assert!(!show_sharing_empty_state(
            false,
            &["radar"],
            &serde_json::Value::Null,
        ));
        assert!(show_sharing_empty_state(
            false,
            &["radar"],
            &json!({"plugins": []}),
        ));
        assert!(!show_sharing_empty_state(
            true,
            &["radar"],
            &json!({"plugins": []}),
        ));
        assert!(!show_sharing_empty_state(
            false,
            &["radar"],
            &json!({"plugins": [{"id": "x", "category": "protocol"}]}),
        ));
    }

    #[::core::prelude::v1::test]
    fn option_save_gate_covers_mtav1() {
        assert_eq!(option_required_module(5), Some("mta"));
        assert_eq!(option_required_module(MTA_V1_OPTION), Some("mtav1"));
    }
}
