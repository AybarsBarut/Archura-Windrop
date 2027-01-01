// SPDX-License-Identifier: GPL-2.0-only
//! 小米互传配对窗口。
//!
//! 迁移自 app/client/XiaomiShareWindow.xaml + XiaomiShareWindow.xaml.cs 与
//! ui/src/views/DialogsView.ts 的 buildXiaomiPair：填写 Wi-Fi 名称（SSID）和
//! 网络密钥 → 向后端 `xiaomi_pairing_info` 请求配对信息与二维码 PNG。
use super::*;
use base64::Engine as _;
use input::Edit;
use windrop_core::l10n::L;
use windrop_core::runtime::CoreRuntime;
use windrop_core::xiaomi_pairing::XiaomiSharePairing;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 配对状态由引擎的 `protocol.event` / `pairing_ready` 驱动。GPUI 进程里只有
/// 一个收发引擎，用进程级状态即可，不需要给 `live::Desktop` 增加字段（测试里
/// 有多处手工构造 Desktop，增加字段会波及它们）。
static PAIRING: Mutex<Option<XiaomiSharePairing>> = Mutex::new(None);

fn pairing() -> Result<std::sync::MutexGuard<'static, Option<XiaomiSharePairing>>, String> {
    PAIRING
        .lock()
        .map_err(|_| L::t("mx.err.pairingUnavailable"))
}

pub(crate) fn reset_pairing() {
    if let Ok(mut p) = pairing() { *p = None; }
}

/// 处理 Engine 的 `pairing_ready` 事件，记录手机可连接的地址与端口。
pub(crate) fn pairing_ready(frame: &Value) {
    if frame["protocol"] != "xiaomi" || frame["data"]["event"] != "pairing_ready" {
        return;
    }
    let address = frame["data"]["address"].as_str().unwrap_or_default();
    let port: u16 = frame["data"]["port"]
        .as_u64()
        .and_then(|value| value.try_into().ok())
        .unwrap_or_default();
    if let Ok(mut state) = pairing() {
        state
            .get_or_insert_with(XiaomiSharePairing::default)
            .ready(address, port);
    }
}

/// 后端 `xiaomi_pairing_info` 的 GPUI 实现。
///
/// 与 `rust/crates/windrop-desktop/src/desktop/transfers.rs:970-1000` 保持相同的
/// JSON 契约：`{"ip","port","ssid","ready","qrDataUrl"}`。首次调用（配对地址尚未
/// 由 `pairing_ready` 协议事件写入）时启动小米协议并返回 `ready:false`，之后用
/// `pairing_ready` 事件带回的地址与端口生成二维码。
///
/// `args.ssid` 缺省（null / 非字符串）时自动探测本机 Wi-Fi 名称；显式传入空串则
/// 按空 SSID 生成（WebView 与 WPF 都依赖这一语义）。`networkKey` 只在 SSID 非空
/// 时参与 payload。
pub(crate) fn pairing_info(core: &CoreRuntime, args: &Value) -> Result<Value, String> {
    let mut state = pairing()?;
    if !core.module_enabled(windrop_core::modules::Modules::XIAOMI) {
        *state = None;
        return Err(L::t("mx.err.notInstalled"));
    }
    let pairing = state.get_or_insert_with(XiaomiSharePairing::default);
    if pairing.pairing().is_none() {
        core.protocol(
            "protocol.start",
            &json!({"protocol": "xiaomi", "qrPreview": true}),
        )?;
        return Ok(json!({
            "ip": "",
            "port": 0,
            "ssid": "",
            "ready": false,
            "qrDataUrl": "",
        }));
    }
    pairing.use_name(core.settings().map_err(|error| error.to_string())?.device_name);
    let ssid = args["ssid"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| XiaomiSharePairing::read_network_hint().ssid);
    let network_key = if ssid.is_empty() {
        ""
    } else {
        args.get("networkKey").and_then(Value::as_str).unwrap_or("")
    };
    let payload = pairing.pairing_payload(&ssid, network_key)?;
    let info = pairing.pairing().ok_or_else(|| "not ready".to_owned())?;
    let qr = windrop_media::qr::generate_png_data_url(&payload)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "ip": info.address,
        "port": info.port,
        "ssid": ssid,
        "ready": true,
        "qrDataUrl": qr,
    }))
}

/// 后端已经把二维码画成 PNG data URL，这里只解码成 GPUI 图片。
fn qr_image(url: &str) -> Option<Arc<Image>> {
    let data = url.strip_prefix("data:image/png;base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
}

/// 打开小米互传配对窗口；已经打开时置前而不是再开一个。
pub fn open(parent: &Ui, cx: &mut App) {
    if let Some(existing) = cx
        .windows()
        .iter()
        .filter_map(|handle| handle.downcast::<Pairing>())
        .next()
    {
        let _ = existing.update(cx, |_, window, _| window.activate_window());
        return;
    }
    thread_local! { static OPENING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    if OPENING.with(|flag| flag.replace(true)) {
        return;
    }
    let owner = parent.clone();
    let live = parent.live.clone();
    let (target, scale, _) = placement::target(420., 520., false);
    let bounds = Bounds::new(
        point(px(target.left as f32 / scale), px(target.top as f32 / scale)),
        size(
            px(target.width() as f32 / scale),
            px(target.height() as f32 / scale),
        ),
    );
    let title = L::t("mx.pairTitle");
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::Normal,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        },
        move |window, cx| {
            placement::place(window, target);
            #[cfg(windows)]
            touch::install(placement::handle(window));
            window.set_window_title(&title);
            let owner = owner.clone();
            let live = live.clone();
            cx.new(|cx| {
                let pairing = Pairing::new(owner, live, cx);
                let focus = pairing.ssid.read(cx).focus.clone();
                if let Some(handle) = focus { handle.focus(window, cx); }
                pairing
            })
        },
    );
    cx.spawn(async move |_| {
        if let Err(e) = opening.await {
            eprintln!("Could not open Xiaomi pairing: {e}");
        }
        OPENING.with(|flag| flag.set(false));
    }).detach();
}

/// 自绘小按钮（标签来自运行时本地化字符串）。

struct Pairing {
    /// 父窗口不被持有：窗口关闭不依赖主窗口存活；保留引用是为了与 Finder 的
    /// 弹窗约定一致，并保证销毁顺序里 UI 先于全局资源释放。
    _parent: Ui,
    live: Option<live::Live>,
    ssid: Entity<Edit>,
    key: Entity<Edit>,
    reveal: bool,
    qr: Option<Arc<Image>>,
    ip: String,
    port: u16,
    ready: bool,
    status: String,
    error: bool,
    /// 每次输入变化 / 新请求都 +1；在途请求回来时代号不一致就丢弃。
    generation: u64,
    /// 最近一次观察到的输入内容，避免回填 SSID 触发新一轮请求。
    seen_ssid: String,
    seen_key: String,
    _subs: Vec<Subscription>,
}

impl Pairing {
    fn new(owner: Ui, live: Option<live::Live>, cx: &mut Context<Self>) -> Self {
        let ssid = Edit::named(cx, String::new(), false, L::t("mx.ssid"));
        ssid.update(cx, |edit, _| edit.limit = Some(64));
        let key = Edit::named(cx, String::new(), true, L::t("mx.networkKey"));
        key.update(cx, |edit, _| edit.limit = Some(128));
        let mut pairing = Pairing {
            _parent: owner,
            live,
            ssid,
            key,
            reveal: false,
            qr: None,
            ip: String::new(),
            port: 0,
            ready: false,
            status: L::t("mx.account.loading"),
            error: false,
            generation: 0,
            seen_ssid: String::new(),
            seen_key: String::new(),
            _subs: Vec::new(),
        };
        let ssid_sub = cx.observe(
            &pairing.ssid,
            |this: &mut Pairing, _: Entity<Edit>, cx: &mut Context<Pairing>| {
                this.on_changed(cx);
            },
        );
        let key_sub = cx.observe(
            &pairing.key,
            |this: &mut Pairing, _: Entity<Edit>, cx: &mut Context<Pairing>| {
                this.on_changed(cx);
            },
        );
        pairing._subs.push(ssid_sub);
        pairing._subs.push(key_sub);
        pairing.schedule(cx, true, Duration::ZERO, true);
        pairing
    }

    fn on_changed(&mut self, cx: &mut Context<Self>) {
        let ssid = self.ssid.read(cx).text.clone();
        let key = self.key.read(cx).text.clone();
        if ssid == self.seen_ssid && key == self.seen_key {
            return;
        }
        self.seen_ssid = ssid;
        self.seen_key = key;
        self.schedule(cx, false, Duration::from_millis(180), true);
    }

    /// 重新请求配对信息。
    ///
    /// - `detect_network`：本次 `ssid` 传 null，让后端自动探测本机 Wi-Fi 名称；
    /// - `delay`：输入防抖；
    /// - `clear`：先清掉旧二维码并显示加载态，避免短暂展示过期内容。
    fn schedule(
        &mut self,
        cx: &mut Context<Self>,
        detect_network: bool,
        delay: Duration,
        clear: bool,
    ) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        if clear {
            self.qr = None;
            self.ready = false;
            self.error = false;
            self.status = L::t("mx.account.loading");
            cx.notify();
        }
        let Some(live) = self.live.clone() else {
            self.qr = None;
            self.ready = false;
            self.error = true;
            self.status = L::t("mx.err.notReady");
            cx.notify();
            return;
        };
        let args = if detect_network {
            json!({"ssid": Value::Null, "networkKey": ""})
        } else {
            let ssid = self.ssid.read(cx).text.trim().to_owned();
            let key = self.key.read(cx).text.clone();
            json!({"ssid": ssid, "networkKey": key})
        };
        cx.spawn(async move |weak, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
                if weak
                    .update(cx, |this, _| this.generation == generation)
                    .ok()
                    != Some(true)
                {
                    return;
                }
            }
            let mut not_ready = 0u32;
            loop {
                if weak
                    .update(cx, |this, _| this.generation == generation)
                    .ok()
                    != Some(true)
                {
                    break;
                }
                let reply = live.request("xiaomi_pairing_info", args.clone()).await;
                let poll = weak
                    .update(cx, |this, cx| {
                        if this.generation != generation {
                            return None;
                        }
                        match reply {
                            Ok(value) if value["ready"] != true => {
                                this.qr = None;
                                this.ready = false;
                                this.error = false;
                                this.status = L::t("mx.err.notReady");
                                cx.notify();
                                Some(true)
                            }
                            Ok(value) => {
                                let ip = value["ip"].as_str().unwrap_or_default().to_owned();
                                let port = value["port"]
                                    .as_u64()
                                    .unwrap_or_default()
                                    .min(u16::MAX as u64)
                                    as u16;
                                let next_ssid = value["ssid"].as_str().unwrap_or_default();
                                if detect_network
                                    && this.ssid.read(cx).text.is_empty()
                                    && !next_ssid.is_empty()
                                {
                                    this.seen_ssid = next_ssid.to_owned();
                                    this.ssid.update(cx, |edit, cx| {
                                        edit.reset(next_ssid.to_owned());
                                        cx.notify();
                                    });
                                }
                                this.ip = ip;
                                this.port = port;
                                this.qr =
                                    value["qrDataUrl"].as_str().and_then(qr_image);
                                this.ready = true;
                                this.error = false;
                                if this.ssid.read(cx).text.trim().is_empty() {
                                    this.status = L::t("mx.fillSsid");
                                } else {
                                    this.status = L::t("mx.qrReady");
                                }
                                cx.notify();
                                Some(false)
                            }
                            Err(error) => {
                                this.qr = None;
                                this.ready = false;
                                this.error = true;
                                this.status = error;
                                cx.notify();
                                Some(false)
                            }
                        }
                    })
                    .ok()
                    .flatten();
                match poll {
                    Some(true) => {
                        // The engine reports ready=false until the Xiaomi
                        // protocol is up. Poll quickly at first, then back off
                        // and give up instead of querying forever.
                        not_ready += 1;
                        if not_ready > 30 {
                            break;
                        }
                        let wait = if not_ready < 8 { 750 } else { 1500 };
                        cx.background_executor()
                            .timer(Duration::from_millis(wait))
                            .await;
                    }
                    _ => break,
                }
            }
        })
        .detach();
    }
}

impl Render for Pairing {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::LABEL_INDEX.with(|n| n.set(0));
        let endpoint = if self.ready && !self.ip.is_empty() {
            L::f("mx.endpoint", &[&self.ip, &self.port])
        } else {
            L::t("mx.err.notReady")
        };
        let placeholder = if self.error {
            L::t("mx.err.qr")
        } else {
            L::t("mx.account.loading")
        };
        let status_color = if self.error { RED } else { SUB };
        let reveal = self.reveal;
        let mut root = div()
            .on_key_down(accessibility::dialog_tab)
            .size_full()
            .bg(material::background(_window, cx))
            .font_family(ui_face())
            .relative()
            .overflow_hidden()
            .child(at(0., 0., 420., 4.).bg(rgb(0xff6900)))
            .child(at(0., 4., 420., 40.).window_control_area(WindowControlArea::Drag))
            .child(
                at(16., 14., 64., 20.)
                    .bg(rgb(0xfff0e5))
                    .shape(Part::Chip, 5.)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        label(L::t("mx.pairPill"), 10., 0xa33e00)
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
            .child(strong(txt(88., 24., 280., L::t("mx.pairTitle"), 15., INK)))
            .child(press(
                caption_close(at(380., 4., 40., 40.), 20., 20., 10.),
                980,
                cx,
                |_, window, _| window.remove_window(),
            ).aria_label(L::t("send.close")))
            .child(
                at(112., 54., 196., 196.)
                    .bg(rgb(0xffffff))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(EDGE)),
            );
        if let Some(qr) = self.qr.clone() {
            root = root.child(at(122., 64., 176., 176.).child(img(qr).size_full()));
        } else {
            root = root.child(center(210., 152., 180., placeholder, 11., SUB));
        }
        root.child(center(210., 266., 388., endpoint, 11., SUB))
            .child(txt(16., 288., 388., L::t("mx.ssid"), 11., SUB))
            .child(at(16., 298., 388., 30.).child(self.ssid.clone()))
            .child(txt(16., 338., 300., L::t("mx.networkKey"), 11., SUB))
            .child(at(16., 348., 332., 30.).child(self.key.clone()))
            .child(click(
                button(
                    354.,
                    348.,
                    50.,
                    30.,
                    L::t(if reveal { "mx.hideKey" } else { "mx.showKey" }),
                    false,
                ),
                981,
                cx,
                |this, _, cx| {
                    let reveal = !this.reveal;
                    this.reveal = reveal;
                    this.key.update(cx, |edit, cx| {
                        edit.secret = !reveal;
                        cx.notify();
                    });
                },
            ))
            .child(
                at(16., 384., 388., 28.)
                    .text_size(px(11.))
                    .line_height(px(13.))
                    .text_color(rgb(SUB))
                    .child(L::t("mx.networkKeyHint")),
            )
            .child(
                panel(16., 416., 388., 44., 7., CARD).child(
                    at(8., 6., 372., 32.)
                        .text_size(px(11.))
                        .line_height(px(13.))
                        .text_color(rgb(SUB))
                        .child(L::t("mx.keepOn")),
                ),
            )
            .child(at(0., 466., 420., 1.).bg(rgb(EDGE)))
            .child(
                at(16., 476., 172., 32.)
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(label(self.status.clone(), 11., status_color)),
            )
            .child(click(
                button(196., 476., 104., 32., L::t("mx.refresh"), false),
                982,
                cx,
                |this, _, cx| {
                    this.schedule(cx, false, Duration::ZERO, false);
                },
            ))
            .child(click(
                button(308., 476., 96., 32., L::t("dialog.confirm"), true),
                983,
                cx,
                |_, window, _| window.remove_window(),
            ))
    }
}
