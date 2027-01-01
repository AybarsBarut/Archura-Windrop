// SPDX-License-Identifier: GPL-2.0-only
//! Native, install-gated surface for the Race store integration.
use super::*;
use serde_json::{Value, json};
fn get<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn send(s: &Ui, v: Value) {
    s.dispatch(live::Action::Race(v))
}
fn picker(poster: Option<String>, w: &mut Window, cx: &mut Context<Ui>) {
    cx.spawn_in(w, async move |weak, cx| {
        let dialog = rfd::AsyncFileDialog::new();
        let picked = if poster.is_some() {
            dialog
                .add_filter("PNG", &["png"])
                .set_file_name("windrop-race.png")
                .save_file()
                .await
        } else {
            dialog.pick_folder().await
        };
        if let Some(file) = picked {
            let _ = weak.update_in(cx, |s, _, _| {
                if let Some(run) = poster {
                    send(s, json!({"op":"poster","path":file.path(),"run":run}))
                } else {
                    send(s, json!({"op":"folder","folder":file.path()}))
                }
            });
        }
    })
    .detach();
}
pub(super) fn protocol_name(id: &str) -> &str {
    match id {
        "airdrop" => "AirDrop",
        "localsend" => "LocalSend",
        "quickshare" => "Quick Share",
        "mta" => "OPPO 互传",
        "xiaomi" => "小米扫码",
        "xiaomi-lyra" => "小米 Lyra",
        "huaweishare" => "华为分享",
        _ => "未启用",
    }
}

// Privileged host bindings for the signed transfer workflow. The application
// defines the screen, labels, actions, order and protocols in its own package.
pub(super) fn message(r: &Value) -> &str {
    if r["busy"].is_string() {
        get(r, "busy")
    } else {
        get(r, "notice")
    }
}
pub(super) fn activate(s: &mut Ui, w: &mut Window, cx: &mut Context<Ui>, b: &Value) {
    let r = &s.state.race;
    let run = get(&r["view"]["record"]["proof"], "run");
    let op = get(b, "native");
    match op {
        "board" => cx.open_url("https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md"),
        "store" => {
            if let Some(parent) = s.nav.parent.clone() {
                w.defer(cx, move |w, cx| {
                    let _ = parent.update(cx, |ui, cx| ui.navigate(Some(4), w, cx));
                });
            }
        }
        "device" => {
            let code = get(&r["view"], "code");
            if !code.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(code.to_owned()));
                cx.open_url("https://github.com/login/device")
            }
        }
        "folder" => picker(None, w, cx),
        "poster" => picker(Some(run.to_owned()), w, cx),
        "profile" => send(
            s,
            json!({"op":"preview","run":run,"share":!r["preview"].is_object()}),
        ),
        "protocol" => send(s, json!({"op":"protocol","protocol":b["id"]})),
        "arm" => send(s, json!({"op":"arm","dir":b["dir"]})),
        "submit" | "share" | "withdraw" | "remove" => send(
            s,
            json!({"op":op,"run":run,"share":r["preview"].is_object()}),
        ),
        "cancel" | "generate" | "login" | "logout" => send(s, json!({"op":op})),
        _ => {}
    }
}
pub(super) fn bind(state: &live::Snapshot, groups: &mut Vec<Value>) {
    let r = &state.race;
    let file = &r["file"];
    let busy = r["busy"].is_string();
    let ready = file["path"].is_string();
    let preview = &r["preview"]["profile"];
    let enabled = |id: &Value| r["protocols"].as_array().is_some_and(|p| p.contains(id));
    for g in groups.iter_mut() {
        let Some(rows) = g["rows"].as_array_mut() else {
            continue;
        };
        for row in rows {
            match get(row, "bind") {
                "card" => {
                    if state.wifi["card"].is_string() {
                        let mode = match get(&state.wifi, "effectiveMode") {
                            "concurrent" => "同时模式",
                            "dedicated" => "仅 AirDrop 模式",
                            "ondemand" => "按需模式",
                            _ => "仅参与综合排名",
                        };
                        row["hint"] = json!(format!("{} · {mode}", get(&state.wifi, "card")))
                    }
                }
                "file" => {
                    if ready {
                        row["hint"] = file["path"].clone()
                    }
                }
                "folder" => row["hint"] = file["folder"].clone(),
                "profile" => {
                    row["checked"] = json!(preview.is_object());
                    row["disabled"] = json!(busy);
                    if preview.is_object() {
                        let id = get(&r["view"]["record"]["proof"], "protocol");
                        let params = preview["transfer"][id]
                            .as_object()
                            .map(|fields| {
                                fields
                                    .iter()
                                    .map(|(k, v)| format!("{k} {v}"))
                                    .collect::<Vec<_>>()
                                    .join(" · ")
                            })
                            .unwrap_or_default();
                        row["hint"] = json!(format!(
                            "公开本轮网卡型号、各协议参数与无线选项。{id}：{params}"
                        ));
                    }
                }
                _ => {}
            }
            if r["protocol"] == "xiaomi" {
                if let Some(b) = row["buttons"].as_array().and_then(|a| a.first()) {
                    if b["native"] == "arm" {
                        row["hint"] = if b["dir"] == 0 {
                            json!("扫码仅支持接收，发送请选小米 Lyra。")
                        } else {
                            json!("将样本放到手机上，回到主页点「显示二维码」，扫码发回原文件。")
                        };
                    }
                }
            }
            if let Some(items) = row["buttons"].as_array_mut() {
                for b in items {
                    let op = get(b, "native");
                    let disabled = match op {
                        "arm" => {
                            !ready
                                || !enabled(&r["protocol"])
                                || !live::race::can_arm(get(r, "protocol"), &b["dir"])
                        }
                        "protocol" => !enabled(&b["id"]) || r["dir"].is_number(),
                        "share" => !preview.is_object(),
                        "folder" | "generate" => r["dir"].is_number(),
                        _ => false,
                    };
                    if op == "protocol" {
                        if b["id"] == "xiaomi" && b["label"] == "小米互传" {
                            b["label"] = json!("小米扫码");
                        }
                        b["primary"] = json!(r["protocol"] == b["id"] && enabled(&b["id"]));
                        if !enabled(&b["id"]) {
                            b["label"] = json!(format!("{} · 未开启", get(b, "label")))
                        }
                    } else if op == "submit" && preview.is_object() && b["withProfile"].is_string()
                    {
                        b["label"] = b["withProfile"].clone();
                    }
                    if disabled || busy {
                        b["disabled"] = json!(true)
                    }
                }
            }
        }
    }
    if !message(r).is_empty() {
        groups.insert(0, json!({"rows":[{"title":message(r)}]}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn qr_does_not_disable_lyra_send() {
        let mut s = live::Snapshot::default();
        s.race = json!({"file":{"path":"sample"},"protocols":["xiaomi","xiaomi-lyra"]});
        for protocol in ["xiaomi", "xiaomi-lyra"] {
            s.race["protocol"] = json!(protocol);
            let mut groups = vec![json!({"rows":[
                {"buttons":[{"native":"arm","dir":0}]},
                {"buttons":[{"native":"arm","dir":1}]}
            ]})];
            bind(&s, &mut groups);
            let rows = &groups[0]["rows"];
            assert_eq!(
                rows[0]["buttons"][0]["disabled"] == true,
                protocol == "xiaomi"
            );
            assert_ne!(rows[1]["buttons"][0]["disabled"], true);
        }
    }
}
