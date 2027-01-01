// SPDX-License-Identifier: GPL-2.0-only
//! Owned, native feedback dialog. No networking until the explicit submit action.
use crate::*;
use std::sync::Arc;
use crate::input::Edit;
use windrop_win_shell::chrome;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::time::Duration;

fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if L::code().starts_with("zh") { zh } else { en }
}

struct Form {
    fields: [Entity<Edit>; 2],
    live: live::Live,
    photos: Vec<Arc<Image>>,
    attachments: Vec<String>,
    diagnostics: Value,
    preview: bool,
    busy: bool,
    message: String,
    receipt: Option<String>,
    pending: Option<Vec<u8>>,
    id: String,
    key: String,
}

fn background<T: std::marker::Send + 'static>(
    cx: &mut Context<Form>,
    work: impl FnOnce() -> T + std::marker::Send + 'static,
    done: impl FnOnce(&mut Form, T) + 'static,
) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || { let _ = tx.send(work()); });
    cx.spawn(async move |weak, cx| {
        let value = rx.await;
        let _ = weak.update(cx, |s, cx| {
            s.busy = false;
            s.message.clear();
            match value {
                Ok(result) => done(s, result),
                Err(_) => s.message = L::t("about.failed"),
            }
            cx.notify();
        });
    }).detach();
}

pub(super) fn open(ui: &mut Ui, owner: &mut Window, cx: &mut Context<Ui>) {
    let Some(live) = ui.live.clone() else { return };
    let handle = placement::handle(owner);
    let pos = Bounds::new(owner.bounds().center() - point(px(262.), px(284.)), size(px(524.), px(568.)));
    chrome::set_owner_enabled(handle, false);
    let result = cx.open_window(WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(pos)),
        titlebar: None, is_resizable: false, is_minimizable: false,
        kind: WindowKind::PopUp, ..Default::default()
    }, move |win, cx| {
        if let Some(rect) = chrome::owned_dialog_rect(handle, 524, 568) {
            placement::place(win, rect);
        }
        placement::install_caption(win, false, false);
        win.set_window_title(&L::t("about.bug"));
        cx.new(|cx| {
            cx.on_release(move |_: &mut Form, _| chrome::set_owner_enabled(handle, true)).detach();
            let fields: [_; 2] = std::array::from_fn(|i| {
                let f = Edit::make(cx, String::new(), false);
                f.update(cx, |e, _| {
                    e.limit = Some(if i==0 {200} else {254});
                    if i==0 {
                        e.multiline = Some((point(px(20.),px(80.)),452.));
                        e.hint = Some(tr("请用至少 10 个字描述操作步骤和遇到的问题。","Describe the issue and steps to reproduce (10+ characters)."));
                    } else {
                        e.hint = Some(tr("便于维护者联系你","For follow-up by maintainers"));
                    }
                });
                f
            });
            cx.observe(&fields[0], |_: &mut Form, _, cx| cx.notify()).detach();
            fields[0].read(cx).focus.as_ref().unwrap().clone().focus(win,cx);
            collect(&live,cx);
            let random = || uuid::Uuid::new_v4().simple().to_string();
            Form {
                fields, live, attachments: vec![], photos: vec![], diagnostics: Value::Null,
                preview: false, busy: true, receipt: None, pending: None,
                message: tr("正在整理诊断记录…","Collecting diagnostics…").into(),
                id: random(), key: random() + &random(),
            }
        })
    });
    cx.spawn(async move |weak, cx| {
        if result.await.is_err() {
            chrome::set_owner_enabled(handle, true);
            let _ = weak.update(cx, |ui, cx| { ui.prefs.message = L::t("about.failed"); cx.notify(); });
        }
    }).detach();
}

fn collect(live: &live::Live, cx: &mut Context<Form>) {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    live.send(live::Action::Feedback(tx));
    background(cx, move || {
        let mut data = rx.recv_timeout(Duration::from_secs(8)).ok()?;
        if !data["log_entries"].is_array() || !data["log_window"]["events"].is_number() { return None; }
        data["system"] = live::mcp::feedback_system();
        if !data["system"]["windows"].is_object() { return None; }
        Some(data)
    }, |s, data| {
        if let Some(logs) = data {
            s.diagnostics = logs;
        } else {
            s.message = tr("日志采集失败，请重新采集","Capture failed. Retry to submit.").into();
        }
    });
}

fn valid_email(value: &str) -> bool {
    if value.is_empty() { return true; }
    let Some((local, host)) = value.split_once('@') else {return false};
    !local.is_empty() && !host.contains('@') && host.contains('.') &&
        host.split('.').all(|part|!part.is_empty()) && !value.chars().any(char::is_whitespace) &&
        value.encode_utf16().count()<=254
}

fn pick() -> Result<Option<Vec<u8>>, ()> {
    use std::io::Read;
    let Some(path) = rfd::FileDialog::new().add_filter("PNG / JPEG / WebP", &["png","jpg","jpeg","webp"]).pick_file()
        else { return Ok(None) };
    let mut data = Vec::new();
    std::fs::File::open(path).map_err(|_| ())?.take(16_777_217).read_to_end(&mut data).map_err(|_| ())?;
    if data.len() > 16_777_216 { return Err(()); }
    let mut reader = ::image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().map_err(|_| ())?;
    if !matches!(reader.format(), Some(::image::ImageFormat::Png | ::image::ImageFormat::Jpeg | ::image::ImageFormat::WebP)) {
        return Err(());
    }
    let mut limits = ::image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 << 20);
    reader.limits(limits);
    let picture = reader.decode().map_err(|_| ())?;
    for size in [1600, 1024] {
        let mut out = vec![];
        let rgb = picture.thumbnail(size, size).to_rgb8();
        ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80).encode_image(&rgb).map_err(|_| ())?;
        if out.len() <= 1_048_576 { return Ok(Some(out)); }
    }
    Err(())
}

fn send(body: Vec<u8>) -> Result<&'static str, u16> {
    // The second production origin serves only public tickets, never admin sessions.
    const SECONDARY: &str = "https://github.com/AybarsBarut/Archura-Windrop/";
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| 0u16)?;
    rt.block_on(async {
        let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(45))
            .build().map_err(|_| 0u16)?;
        for (attempt, site) in [super::SITE, SECONDARY, super::SITE].into_iter().enumerate() {
            if attempt != 0 { tokio::time::sleep(Duration::from_secs(1 << attempt)).await; }
            if let Ok(r) = client.post(format!("{site}api/feedback/submit"))
                .header("Content-Type", "application/json").body(body.clone()).send().await {
                if r.status().is_client_error() {
                    if r.status().as_u16()==403 && r.headers().get("cf-mitigated").is_some_and(|h|h=="challenge") {
                        continue;
                    }
                    return Err(r.status().as_u16());
                }
                if r.status().is_success() {
                    if let Ok(bytes) = r.bytes().await {
                        if serde_json::from_slice::<Value>(&bytes).is_ok_and(|v| v["ok"] == true) { return Ok(site); }
                    }
                }
            }
        }
        Err(0)
    })
}

impl Form {
    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.diagnostics.is_null() { return; }
        if self.pending.is_none() {
            let fields = self.fields.each_ref().map(|f| f.read(cx).text.trim().to_string());
            if !(10..=200).contains(&fields[0].chars().count()) {
                self.message = tr("请输入 10–200 字的问题描述","Enter 10–200 characters").into();
                cx.notify();
                return;
            }
            if !valid_email(&fields[1]) {
                self.message = tr("请填写有效的邮箱，或留空","Enter a valid email or leave blank").into();
                cx.notify();
                return;
            }
            self.pending = serde_json::to_vec(&json!({
                "id":self.id,"key":self.key,"fields":[fields[0]],"email":fields[1],
                "logs":self.diagnostics,"images":self.attachments
            })).ok();
        }
        let Some(body) = self.pending.clone() else { return };
        self.busy = true;
        self.message = tr("正在上传，请勿关闭窗口…","Uploading — keep this window open…").into();
        cx.notify();
        background(cx, move || send(body), |s, result| match result {
            Ok(site) => {
                s.receipt = Some(format!("{site}feedback/#{}.{}", s.id, s.key));
                s.pending = None;
            }
            Err(status) => {
                if status != 0 { s.pending = None; }
                s.message = match status {
                    429 => tr("提交过于频繁，请稍后再试","Rate limited. Try later."),
                    0 => tr("结果未知，请重试原提交","No receipt. Retry same report."),
                    _ => tr("未提交，请检查内容或稍后再试","Check report or retry later."),
                }.into();
            }
        });
    }
}

impl Render for Form {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::LABEL_INDEX.with(|n| n.set(0));
        let mut d = div().on_key_down(accessibility::dialog_tab).size_full().relative().bg(material::dialog_background(w, cx)).font_family(ui_face())
            .child(at(0.,0.,480.,42.).window_control_area(WindowControlArea::Drag))
            .child(strong(txt(20.,21.,438.,L::t("about.bug"),14.,INK)))
            .child(at(0.,42.,524.,1.).bg(rgb(EDGE)))
            .child(press(
                caption_close(at(481., 0., 43., 42.), 20., 21., 11.),
                1,
                cx,
                |_, w, _| w.remove_window(),
            ).aria_label(L::t("send.close")));
        if let Some(link) = self.receipt.clone() {
            let copy = link.clone();
            return d.child(icon(34.,100.,"\u{e73e}",24.,TEAL))
                .child(strong(txt(58.,100.,418.,tr("已收到你的反馈","Report received"),19.,INK)))
                .child(txt(20.,157.,484.,format!("#{}",self.id),14.,INK))
                .child(at(20.,190.,484.,90.).text_color(rgb(SUB)).text_size(px(14.)).child(tr(
                    "关闭前请保存私密链接，凭链接可查询进度和维护者回复。请勿公开分享。","Save the private link before closing. Anyone with it can see progress and maintainer replies.")))
                .child(click(button(20.,292.,216.,38.,tr("复制私密链接","Copy private link"),false),2,cx,move |s,_,cx|{
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    s.message = tr("已复制","Copied").into();
                    cx.notify();
                }))
                .child(click(button(246.,292.,220.,38.,tr("查询进度","Track progress"),true),3,cx,move |_,_,cx|cx.open_url(&link)))
                .child(txt(20.,360.,484.,self.message.clone(),13.,TEAL));
        }
        if self.preview {
            let logs = serde_json::to_string_pretty(&self.diagnostics).unwrap_or_default();
            return d.child(at(16.,54.,492.,445.).id("bug-log").overflow_y_scroll().overflow_x_scroll()
                .text_color(rgb(INK)).text_size(px(12.)).line_height(px(17.)).child(logs.clone()))
                .child(click(button(20.,514.,200.,36.,tr("复制记录","Copy diagnostics"),false),4,cx,move |_,_,cx|{
                    cx.write_to_clipboard(ClipboardItem::new_string(logs.clone()));
                }))
                .child(click(button(350.,514.,154.,36.,tr("返回","Back"),true),5,cx,|s,_,cx|{
                    s.preview = false; cx.notify();
                }));
        }
        let count = self.fields[0].read(cx).text.chars().count();
        d = d.child(strong(txt(20.,62.,375.,tr("问题描述","Issue description"),13.,INK)))
            .child(txt(442.,62.,62.,format!("{count}/200"),12.,SUB))
            .child(at(20.,80.,484.,122.).child(self.fields[0].clone()))
            .child(strong(txt(20.,224.,390.,tr("问题截图（选填）","Screenshots (optional)"),13.,INK)))
            .child(txt(472.,224.,32.,format!("{}/4",self.photos.len()),12.,SUB));
        for (i,p) in self.photos.iter().enumerate() {
            d = d.child(click(panel(20.+i as f32*123.,241.,114.,66.,7.,CARD)
                .child(img(p.clone()).size_full())
                .child(at(90.,3.,20.,20.).shape(Part::Chip, 10.).bg(rgb(CARD)).child(icon(10.,10.,"\u{e8bb}",10.,INK))),
                10+i,cx,move |s,_,cx|{s.photos.remove(i);s.attachments.remove(i);cx.notify();}));
        }
        if self.photos.len()<4 {
            d = d.child(click(panel(20.+self.photos.len() as f32*123.,241.,114.,66.,7.,CARD)
                .child(icon(57.,22.,"\u{e710}",15.,TEAL))
                .child(center(57.,45.,106.,tr("添加截图","Add image"),12.,INK)),6,cx,|s,_,cx|{
                    if s.busy || s.photos.len()>=4 {return;}
                    s.busy=true;
                    s.message=tr("正在添加截图…","Adding screenshot…").into();
                    cx.notify();
                    background(cx,pick,|s,result| match result {
                        Ok(Some(bytes)) => {
                            s.attachments.push(STANDARD.encode(&bytes));
                            s.photos.push(Arc::new(Image::from_bytes(ImageFormat::Jpeg,bytes)));
                        }
                        Ok(None) => (),
                        Err(_) => s.message=tr("请选用较小的 PNG/JPG/WebP","Choose a smaller PNG/JPG/WebP").into(),
                    });
                }));
        }
        let ready = !self.diagnostics.is_null();
        d = d.child(strong(txt(20.,328.,472.,tr("联系邮箱（选填）","Contact email (optional)"),13.,INK)))
            .child(at(20.,345.,484.,36.).child(self.fields[1].clone()))
            .child(panel(20.,396.,484.,98.,8.,CARD)
                .child(icon(22.,24.,"\u{e9d9}",14.,TEAL))
                .child(strong(txt(39.,24.,263.,if ready {tr("诊断日志 · 已附带（必传）","Diagnostics attached · Required")} else {tr("诊断日志 · 必传","Diagnostics required")},13.,INK)))
                .child(at(15.,47.,452.,46.).text_color(rgb(SUB)).text_size(px(12.)).line_height(px(16.)).child(tr(
                    "提交时将描述、邮箱、截图和脱敏日志发至官网，供授权维护者排查。记录保留 90 天，截图 30 天。请先遮挡敏感信息。",
                    "Text, email, screenshots and redacted logs go to maintainers via Cloudflare. Reports: 90 days; images: 30 days. Hide sensitive details.")))
                .child(click(button(322.,9.,147.,30.,if ready {tr("预览日志","Review logs")} else {tr("重新采集","Retry capture")},false),7,cx,|s,_,cx|{
                    if s.busy {return;}
                    if s.diagnostics.is_null() {
                        s.busy=true;
                        s.message=tr("正在整理诊断记录…","Collecting diagnostics…").into();
                        collect(&s.live,cx);
                    } else {s.preview=true;}
                    cx.notify();
                })));
        if self.busy || self.pending.is_some() {
            d = d.child(at(0.,43.,524.,450.).bg(rgb(BG)).occlude()
                .child(txt(20.,190.,484.,self.message.clone(),14.,INK)));
        }
        d = d.child(txt(20.,532.,310.,if self.message.is_empty() {
            tr("提交后请保存私密查询链接","Save the private link after submission").to_owned()
        } else {self.message.clone()},12.,SUB));
        if !self.busy && ready {
            d = d.child(click(button(340.,513.,164.,38.,if self.pending.is_some() {tr("重试","Retry")} else {tr("确认提交","Submit report")},true),9,cx,|s,_,cx|s.submit(cx)));
        }
        d
    }
}


#[cfg(test)]
mod tests {
    use super::valid_email;
    #[test]
    fn optional_contact() {
        for s in ["","a+b@example.org","a@b.co.uk"] { assert!(valid_email(s)); }
        for s in ["a","a@","@b.co","a@@b.co","a@.co","a@b..com","a b@example.org"] { assert!(!valid_email(s)); }
    }
}
