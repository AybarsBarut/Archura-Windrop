// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_transfer::tuning;
use serde_json::Value;
use std::sync::OnceLock;
fn read(path: &std::path::Path, wifi: &Value) -> Option<Value> {
    use std::io::Read;
    let mut bytes = vec![];
    std::fs::File::open(path)
        .ok()?
        .take(8193)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 8192 {
        return None;
    }
    let v = serde_json::from_slice(&bytes).ok()?;
    tuning::validate(&v, wifi).then_some(v)
}
fn profile_dialog(s: &mut Ui, w: &mut Window, cx: &mut Context<Ui>, export: bool) {
    let mut dialog = rfd::AsyncFileDialog::new().add_filter("nekotune", &["nekotune"]);
    let mut buffers = s.state.mcp.buffers.clone();
    if s.demo {
        for p in tuning::PROTOCOLS {
            buffers[p] = tuning::resolved(p, &Value::Null)
        }
    }
    let file = tuning::export(buffers, &s.state.wifi);
    if export {
        dialog = dialog.set_file_name("windrop.nekotune")
    }
    cx.spawn_in(w, async move |weak, cx| {
        let Some(path) = (if export {
            dialog.save_file().await
        } else {
            dialog.pick_file().await
        }) else {
            return;
        };
        let _ = weak.update_in(cx, |s, w, cx| {
            let path = path.path();
            s.prefs.message = L::t("mcp.invalid");
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("nekotune"))
            {
                return;
            }
            if export {
                if tuning::validate(&file, &s.state.wifi)
                    && std::fs::write(path, serde_json::to_vec_pretty(&file).unwrap()).is_ok()
                {
                    s.prefs.message = L::t("mcp.done");
                }
            } else if let Some(next) = read(path, &s.state.wifi) {
                let profile = &next["profile"];
                let mut diff = Vec::new();
                for p in tuning::PROTOCOLS {
                    if file["profile"]["transfer"][p] != profile["transfer"][p] {
                        diff.push(p.to_string());
                    }
                }
                for (key, v) in profile["radio"].as_object().unwrap() {
                    if s.state.wifi[key] != *v {
                        diff.push(format!("{key}: {v}"))
                    }
                }
                s.prefs.message.clear();
                let ask = format!(
                    "{} · {}\n{}\n{}",
                    L::t("mcp.import"),
                    L::t("mcp.profiles"),
                    profile["card"].as_str().unwrap_or_default(),
                    diff.join(", ")
                );
                confirm::open(cx, w, ask, L::t("mcp.import"), move |s, _| {
                    if !s.demo {
                        s.dispatch(live::Action::McpImport(next))
                    }
                });
            }
            cx.notify();
        });
    })
    .detach();
}

pub fn installed() -> bool {
    static PRESENT: OnceLock<bool> = OnceLock::new();
    *PRESENT.get_or_init(|| windrop_mcp::plugin().is_ok_and(|p| p.is_file()))
}

impl Ui {
    pub(super) fn mcp_page(&self, cx: &mut Context<Self>) -> Div {
        let status = &self.state.mcp;
        let mut top = 16.;
        let mut root = div().relative().w_full();
        let mut access = forms::Group::new();
        for (i, key, on) in [
            (0, "mcp.enable", status.enabled),
            (1, "mcp.write", status.write),
        ] {
            let y = access.row(cx, L::t(key), L::t(&format!("{key}.hint")), 38., false);
            let toggle = pages::toggle(482., y - 10., on, self.still);
            if i == 1 && !status.enabled {
                access.child(toggle.opacity(0.4));
            } else {
                access.child(accessibility::toggle(click(toggle, 91200 + i, cx, move |s, _, cx| {
                    let a = &mut s.state.mcp;
                    let (enabled, write) = if i == 0 {
                        (!a.enabled, false)
                    } else {
                        (a.enabled, !a.write)
                    };
                    if s.demo {
                        a.enabled = enabled;
                        a.write = write;
                        if !write {
                            a.tune = false;
                            a.duration = 0;
                        }
                    } else {
                        s.dispatch(live::Action::Mcp(enabled, write));
                    }
                    cx.notify();
                }), L::t(key), on));
            }
        }
        if status.write {
            let y = access.row(cx, L::t("mcp.grant"), String::new(), 338., false);
            let mut bar = panel(182., y - 15., 338., 30., 8., skin::DIALOG);
            for (i, title) in L::t("mcp.duration").split('|').enumerate() {
                let chosen = i == status.duration;
                let item = at(2. + 83. * i as f32, 2., 83., 24.)
                    .shape(Part::Chip, 6.)
                    .when(chosen, |v| {
                        v.bg(rgb(TINT)).font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(center(
                        41.5,
                        12.,
                        83.,
                        title.to_owned(),
                        12.,
                        if chosen { TEAL } else { SUB },
                    ));
                bar = bar.child(click(item, 91212 + i, cx, move |s, _, cx| {
                    if s.demo {
                        s.state.mcp.duration = i
                    } else {
                        s.dispatch(live::Action::McpDuration(i))
                    }
                    cx.notify();
                }));
            }
            access.child(bar);
            let mid = access.row(cx, L::t("mcp.trial"), L::t("mcp.trial.hint"), 38., false);
            access.child(accessibility::toggle(click(
                pages::toggle(482., mid - 10., status.tune, self.still),
                91204,
                cx,
                |s, _, cx| {
                    let on = !s.state.mcp.tune;
                    if s.demo {
                        s.state.mcp.tune = on
                    } else {
                        s.dispatch(live::Action::McpTune(on))
                    }
                    cx.notify();
                },
            ), L::t("mcp.trial"), status.tune));
        }
        root = access.place(root, &mut top);
        let mut setup = forms::Group::new().title(L::t("mcp.setup"));
        for (i, key) in ["mcp.prompt", "mcp.config"].into_iter().enumerate() {
            let y = setup.row(cx, L::t(key), L::t(&format!("{key}.hint")), 84., false);
            setup.child(click(button(436.,y-15.,84.,30.,L::t("mcp.copy"),false),91202+i,cx,move|s,_,cx|{
                if let Ok(path)=windrop_mcp::plugin(){
                    let text = if i == 0 {
                        L::f("mcp.setupPrompt", &[&path.display()])
                    } else {
                        let config = serde_json::json!({"mcpServers":{"windrop":{"command":path,"args":["--stdio"]}}});
                        serde_json::to_string_pretty(&config).unwrap_or_default()
                    };
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    s.prefs.message=L::t("plugin.copied");
                }
            }).aria_label(format!("{} · {}", L::t("mcp.copy"), L::t(key))));
        }
        root = setup.place(root, &mut top);
        let mut activity = forms::Group::new();
        let text = L::t(if status.failed {
            "mcp.failed"
        } else if !status.enabled {
            "mcp.off"
        } else if status.write {
            "mcp.writable"
        } else {
            "mcp.read"
        });
        let y = activity.row(cx, L::t("mcp.status"), String::new(), 220., false);
        activity.child(
            at(280., y - 14., 240., 28.)
                .flex()
                .items_center()
                .justify_end()
                .child(label(text, 13., if status.enabled { TEAL } else { SUB })),
        );
        if status.enabled {
            let y = activity.row(cx, L::t("mcp.activity"), String::new(), 128., false);
            activity.child(
                at(384., y - 14., 136., 28.)
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(label(
                        format!("{} / {}", status.calls, status.changes),
                        13.,
                        SUB,
                    )),
            );
        }
        root = activity.place(root, &mut top);
        let mut profiles = forms::Group::new().title(L::t("mcp.profiles"));
        let active = status.trial || !self.state.wifi["radioTrial"].is_null();
        for (i, (name, action)) in [
            ("current", "export"),
            ("file", "import"),
            ("baseline", "reset"),
            ("active", "save"),
        ]
        .into_iter()
        .enumerate()
        {
            if i == 3 && !active {
                continue;
            }
            let mid = profiles.row(cx, L::t(&format!("mcp.{name}")), String::new(), 108., false);
            let b = button(
                412.,
                mid - 15.,
                108.,
                30.,
                L::t(&format!("mcp.{action}")),
                i == 3,
            );
            if i == 2 && !active && !status.saved && self.state.wifi["radioSaved"] != true
                || i == 1 && active
            {
                profiles.child(b.opacity(0.45));
            } else {
                profiles.child(click(b, 91208 + i, cx, move |s, w, cx| {
                    s.prefs.message.clear();
                    if i < 2 {
                        profile_dialog(s, w, cx, i == 0)
                    } else if !s.demo {
                        s.dispatch(live::Action::McpSave(i == 2))
                    }
                    cx.notify();
                }));
            }
        }
        root = profiles.place(root, &mut top);
        root.h(px(top + 4.))
    }
}
