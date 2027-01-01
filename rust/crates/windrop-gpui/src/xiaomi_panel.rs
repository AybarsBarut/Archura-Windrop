// SPDX-License-Identifier: GPL-2.0-only
//! 小米互传账号卡片：Lyra 扫码登录。
//!
//! 迁移自 app/client/XiaomiShareWindow.xaml + XiaomiLyraLoginWindow.xaml 和
//! ui/src/views/DialogsView.ts 的 buildXiaomiLogin：开始扫码 → 显示二维码 →
//! 每秒轮询 → 已登录展示账号 → 退出登录。
use super::*;
use base64::Engine as _;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;

/// 开始 / 取消 / 退出登录都会 +1，正在跑的轮询循环发现代号变了就自行退出。
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// 后端 `xiaomi()` 的字段顺序（accounts.rs:53）。
fn blank() -> Value {
    json!({"phase":"idle","signedIn":false,"qrDataUrl":null,"userId":"","nickname":"","error":""})
}

/// 后端已经把二维码画成 PNG（`qrDataUrl`，accounts.rs:305），这里只负责解码。
/// windrop-gpui 没有 qrcode 依赖（它在 windrop-media 里），所以不重排模块矩阵。
fn image(url: &str) -> Option<Arc<Image>> {
    let data = url.strip_prefix("data:image/png;base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
}

impl Ui {
    /// 小米互传卡片（含扫码登录）。`y` 是卡片顶边，返回列表与卡片高度。
    pub(super) fn xiaomi_card(
        &self,
        mut list: Div,
        y: f32,
        title: String,
        desc: String,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        let p = self.prefs.xiaomi.clone();
        let phase = p["phase"].as_str().unwrap_or("idle");
        let signed = p["signedIn"] == true || phase == "signed_in";
        let waiting = matches!(phase, "waiting_scan" | "scanned");
        let error = p["error"].as_str().unwrap_or("");
        let code = p["qrDataUrl"].as_str().and_then(image);
        let (state, colour) = if signed {
            let uid = p["userId"].as_str().unwrap_or("");
            (
                if uid.is_empty() {
                    L::t("acct.xiaomiIn")
                } else {
                    format!("{} {uid}", L::t("acct.xiaomi"))
                },
                GREEN,
            )
        } else if !error.is_empty() {
            (error.to_owned(), RED)
        } else if waiting {
            (L::t("mx.account.waiting"), TEAL)
        } else if self.live.is_none() {
            (L::t("mx.account.demo"), SUB)
        } else {
            (L::t("acct.xiaomiOut"), SUB)
        };
        // Long translations (e.g. English/French mx.onHint) need more lines
        // than the Chinese original; grow the card and shift what follows.
        let desc = thai::wrap(cx, desc, 432., 12.);
        let desc_h = forms::height(cx,&desc,432.);
        let shift = desc_h - 68. + 40.;
        let h = (if code.is_some() { 446. } else { 188. }) + shift;
        let mode = self.prefs.xiaomi_mode.unwrap_or(
            if self.state.xiaomi_mode == "everyone" { "everyone" } else { "account" },
        );
        list = list
            .child(panel(16., y, 520., h, 8., CARD))
            .child(strong(txt(32., y + 22., 432., title, 13., INK)))
            .child(self.switch(4, y + 13., cx))
            .child(
                at(31., y + 36., 432., desc_h)
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(rgb(SUB))
                    .child(desc),
            )
            .child(click(
                button(31., y + 44. + desc_h, 130., 28., L::t("mx.mode.account"), mode == "account"),
                8710,
                cx,
                |ui, _, cx| {
                    ui.prefs.xiaomi_mode = Some("account");
                    cx.notify();
                },
            ))
            .child(click(
                button(169., y + 44. + desc_h, 150., 28., L::t("mx.mode.everyone"), mode == "everyone"),
                8711,
                cx,
                |ui, _, cx| {
                    ui.prefs.xiaomi_mode = Some("everyone");
                    cx.notify();
                },
            ))
            .child(at(31., y + 108. + shift, 490., 1.).bg(rgb(EDGE)))
            .child(
                at(31., y + 114. + shift, 490., 26.)
                    .text_size(px(12.))
                    .line_height(px(13.))
                    .text_color(rgb(colour))
                    .child(state),
            );
        let (label, primary) = if signed {
            (L::t("mx.account.signOut"), false)
        } else if waiting {
            (L::t("mx.account.cancelScan"), false)
        } else {
            (L::t("mx.account.scanSignIn"), true)
        };
        let now = p.clone();
        list = list
            .child(click(
                button(31., y + 148. + shift, 110., 30., label, primary),
                8700,
                cx,
                move |ui, w, cx| {
                    let phase = now["phase"].as_str().unwrap_or("idle");
                    if now["signedIn"] == true || phase == "signed_in" {
                        confirm::open(
                            cx,
                            w,
                            L::t("mx.account.signOutAsk"),
                            L::t("mx.account.signOut"),
                            |ui, cx| ui.xiaomi_sign_out(cx),
                        );
                    } else if matches!(phase, "waiting_scan" | "scanned") {
                        ui.xiaomi_cancel()
                    } else {
                        ui.xiaomi_begin(cx)
                    }
                },
            ))
            .child(click(
                button(151., y + 148. + shift, 100., 30., L::t("mx.account.refresh"), false),
                8701,
                cx,
                |ui, _, cx| ui.xiaomi_status(cx),
            ))
            .child(click(
                button(261., y + 148. + shift, 130., 30., L::t("mx.showQr"), false),
                8702,
                cx,
                |ui, _, cx| crate::xiaomi_share::open(ui, cx),
            ));
        if let Some(src) = code {
            list = list
                .child(at(31., y + 186. + shift, 240., 240.).child(img(src).size_full()))
                .child(
                    at(289., y + 186. + shift, 214., 120.)
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(rgb(SUB))
                        .child(L::t("mx.pairLead")),
                );
        }
        (list, h)
    }
    /// 把一次后端回复并进 `prefs.xiaomi`；返回合并后的 phase（空串表示本循环已被取代）。
    fn xiaomi_apply(&mut self, reply: Result<Value, String>, keep: Option<String>) -> String {
        let mut v = match reply {
            Ok(v) => v,
            Err(e) => {
                let mut v = self.prefs.xiaomi.clone();
                if v.is_null() {
                    v = blank()
                }
                v["phase"] = json!("error");
                v["qrDataUrl"] = Value::Null;
                v["error"] = json!(e);
                self.prefs.xiaomi = v;
                return "error".to_owned();
            }
        };
        if v.is_null() {
            v = blank()
        }
        if v["phase"].as_str().is_none() {
            v["phase"] = json!("error")
        }
        if v["error"].as_str().is_none() {
            v["error"] = json!("")
        }
        if v["signedIn"] == true || v["phase"] == "signed_in" {
            v["signedIn"] = json!(true);
            v["qrDataUrl"] = Value::Null;
            // 后端 poll 成功时会 account_patch XiaomiShareOn=true（accounts.rs:318），
            // 本地开关跟着同步，state 也改，免得保存时把它又写回去。
            if let Some(on) = self.options.get_mut(4) {
                *on = true
            }
            if let Some(on) = self.state.options.get_mut(4) {
                *on = true
            }
        } else if !v["qrDataUrl"].is_string() {
            // 轮询途中后端只回 phase + qrDataUrl:null，沿用上一张码；
            // 已经不在扫码流程里就把旧码丢掉。
            let scanning = matches!(v["phase"].as_str().unwrap_or(""), "waiting_scan" | "scanned");
            v["qrDataUrl"] = if scanning {
                keep.map(Value::String).unwrap_or(Value::Null)
            } else {
                Value::Null
            };
        }
        let phase = v["phase"].as_str().unwrap_or("idle").to_owned();
        self.prefs.xiaomi = v;
        phase
    }
    /// xiaomi_lyra_start_qr_login 然后每秒 xiaomi_lyra_poll_login，直到登录成功或报错。
    pub(super) fn xiaomi_begin(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.live.clone() else { return };
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        let mut v = blank();
        v["phase"] = json!("waiting_scan");
        self.prefs.xiaomi = v;
        cx.spawn(async move |weak, cx| {
            let mut keep: Option<String> = None;
            let mut next = Some(l.request("xiaomi_lyra_start_qr_login", Value::Null).await);
            loop {
                let reply = match next.take() {
                    Some(reply) => reply,
                    None => {
                        cx.background_executor()
                            .timer(Duration::from_millis(1000))
                            .await;
                        l.request("xiaomi_lyra_poll_login", Value::Null).await
                    }
                };
                if let Ok(v) = &reply {
                    if let Some(qr) = v["qrDataUrl"].as_str() {
                        keep = Some(qr.to_owned())
                    }
                }
                let held = keep.clone();
                let phase = weak
                    .update(cx, move |ui, cx| {
                        if GENERATION.load(Ordering::SeqCst) != generation {
                            return String::new();
                        }
                        let phase = ui.xiaomi_apply(reply, held);
                        cx.notify();
                        phase
                    })
                    .unwrap_or_default();
                if phase.is_empty() || matches!(phase.as_str(), "signed_in" | "error") {
                    break;
                }
            }
        })
        .detach();
    }
    /// 取消扫码：让后端那轮登录自生自灭，清掉本地二维码。
    fn xiaomi_cancel(&mut self) {
        GENERATION.fetch_add(1, Ordering::SeqCst);
        let mut v = self.prefs.xiaomi.clone();
        if v.is_null() {
            v = blank()
        }
        v["phase"] = json!("idle");
        v["qrDataUrl"] = Value::Null;
        v["error"] = json!("");
        self.prefs.xiaomi = v;
    }
    /// 重新拉一次 xiaomi_lyra_status（手动刷新按钮）。保留已显示的二维码，
    /// 免得轮询中途刷新把码擦掉。
    fn xiaomi_status(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.live.clone() else { return };
        let keep = self.prefs.xiaomi["qrDataUrl"].as_str().map(str::to_owned);
        cx.spawn(async move |weak, cx| {
            let reply = l.request("xiaomi_lyra_status", Value::Null).await;
            let _ = weak.update(cx, move |ui, cx| {
                ui.xiaomi_apply(reply, keep);
                cx.notify();
            });
        })
        .detach();
    }
    /// 退出登录：xiaomi_lyra_logout 回 null，成功即清空账号态。
    fn xiaomi_sign_out(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.live.clone() else { return };
        GENERATION.fetch_add(1, Ordering::SeqCst);
        cx.spawn(async move |weak, cx| {
            let reply = l.request("xiaomi_lyra_logout", Value::Null).await;
            let _ = weak.update(cx, |ui, cx| {
                match reply {
                    Ok(_) => ui.prefs.xiaomi = blank(),
                    Err(e) => {
                        let mut v = ui.prefs.xiaomi.clone();
                        if v.is_null() {
                            v = blank()
                        }
                        v["phase"] = json!("error");
                        v["error"] = json!(e);
                        ui.prefs.xiaomi = v;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}