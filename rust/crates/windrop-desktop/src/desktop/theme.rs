use super::*;
use windrop_win_shell::chrome::apps_use_dark_theme;
use std::sync::OnceLock;
include!("theme_shared.rs");
fn dark(t: &Value) -> bool {
    match t["mode"].as_str() {
        Some("light") => false,
        Some("dark") => true,
        _ => apps_use_dark_theme(),
    }
}
fn tone(_t: &Value, is_dark: bool) -> &'static str {
    if is_dark {
        "dark"
    } else {
        "light"
    }
}
fn color(t: &Value, is_dark: bool) -> &str {
    t["accent"][tone(t, is_dark)]
        .as_str()
        .or_else(|| t["colors"]["Accent"].as_str())
        .unwrap_or(if is_dark { "#4cc2ff" } else { "#0067c0" })
}
fn localized(v: &Value) -> &str {
    v[L::code()]
        .as_str()
        .or_else(|| v["en"].as_str())
        .or_else(|| v.as_str())
        .unwrap_or_default()
}
fn css_color(value: &str) -> String {
    if value.starts_with('#')
        && value.len() == 9
        && value[1..].bytes().all(|v| v.is_ascii_hexdigit())
    {
        format!("#{}{}", &value[3..], &value[1..3])
    } else {
        value.into()
    }
}
fn variable(k: &str) -> String {
    let mut key = String::from("--nd");
    for ch in k.chars() {
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            key.push('-')
        }
        key.push(ch.to_ascii_lowercase());
    }
    key
}
impl Desktop {
    pub(super) fn themes(&self) -> Vec<Value> {
        let custom = self.custom_packs();
        builtins().iter().chain(custom.iter()).map(|t|{
            let c=color(t,dark(t));
            let swatch=&t["swatch"];
            let css=if let Some(stops)=swatch["stops"].as_array(){
                let mut start=0.;
                let parts=stops.iter().map(|s|{
                    let c=s["color"].as_str().unwrap_or(c);
                    if let Some(end)=s["end"].as_f64(){
                        let item=format!("{c} {}% {}%",start*100.,end*100.);
                        start=end;item
                    }else{format!("{c} {}%",s["offset"].as_f64().unwrap_or_default()*100.)}
                }).collect::<Vec<_>>();
                format!("linear-gradient({}deg,{})",swatch["angle"].as_f64().unwrap_or(90.),parts.join(","))
            }else{swatch[tone(t,dark(t))].as_str().unwrap_or(c).into()};
            json!({"id":t["id"],"name":localized(&t["name"]),"description":localized(&t["description"]),
                "kind":t["kind"],"order":t["order"],"isBuiltIn":t.get("_css").is_none(),"baseSkin":t["base"],
                "mode":t["mode"],"author":t["author"],"version":t["version"],
                "swatch":if swatch["type"].is_string(){swatch.clone()}else{json!({"type":"solid","color":c})},"swatchCss":css})
        }).collect()
    }
    pub(super) fn theme(&self) -> Reply {
        let id = self.core.settings().map_err(err)?.accent;
        let custom = if builtins().iter().any(|p| p["id"] == id) {
            vec![]
        } else {
            self.custom_packs()
        };
        let t = builtins()
            .iter()
            .chain(custom.iter())
            .find(|p| p["id"] == id)
            .unwrap_or(&builtins()[0]);
        Self::theme_from(t, None)
    }
    pub(super) fn theme_from(t: &Value, forced: Option<bool>) -> Reply {
        let id = t["id"].as_str().unwrap_or_default().to_owned();
        let dark = forced.unwrap_or_else(|| dark(t));
        let accent = color(t, dark);
        let mut vars = json!({"--nd-accent":accent,"--nd-accent-text":accent,
            "--nd-accent-subtle":format!("color-mix(in srgb, {accent} 14%, transparent)")});
        for name in [
            "--nd-bubble-frame",
            "--nd-sending",
            "--nd-asking",
            "--nd-confirm-pill-fg",
            "--nd-relay-1",
        ] {
            vars[name] = json!(accent);
        }
        for name in ["--nd-asking-bg", "--nd-confirm-pill-bg"] {
            vars[name] = vars["--nd-accent-subtle"].clone();
        }
        if let Some(on) = t["accent"][if dark { "darkOn" } else { "lightOn" }].as_str() {
            vars["--nd-on-accent"] = json!(on);
        }
        for palette in [&t["colors"], &t[tone(t, dark)], &t[tone(t, dark)]["colors"]] {
            if let Some(colors) = palette.as_object() {
                for (k, v) in colors {
                    if let Some(c) = v.as_str() {
                        if c.starts_with("#") {
                            vars[variable(k)] = json!(css_color(c));
                        }
                    }
                }
            }
        }
        for key in [
            "cardRadius",
            "dialogRadius",
            "popupRadius",
            "buttonRadius",
            "inputRadius",
            "segmentRadius",
            "menuItemRadius",
            "buttonBorderThickness",
            "listRowRadius",
        ] {
            if let Some(n) = t["geometry"][key].as_f64().or_else(|| t[key].as_f64()) {
                vars[variable(key)] = json!(format!("{}px", n.clamp(0., 64.)));
            }
        }
        let css = match id.as_str() {
            "macos" => include_str!("../../../../../app/themes/macos.styles.css"),
            "comic" | "ink" => include_str!("../../../../../app/themes/skin-manga.css"),
            _ => t["_css"].as_str().unwrap_or_default(),
        };
        Ok(
            json!({"cssVars":vars,"themeId":t["id"],"baseSkin":t["base"],"dark":dark,
        "titleBarStyle":t["chrome"]["titleBar"].as_str().unwrap_or("windows"),
        "backdropMode":t["chrome"]["backdrop"].as_str().or_else(||t["backdrop"].as_str()).unwrap_or("mica"),"corners":t["chrome"]["corners"].as_str().unwrap_or("round"),
        "brandMark":t["brandMark"].as_str().unwrap_or("airdrop"),
        "skinStep":t["skinStep"]==true,"framedCards":t["framedCards"]==true,
        "dialogAccentBar":t["dialogAccentBar"]==true,"shadowScale":t["shadowScale"].as_f64().unwrap_or(1.),
        "artUrls":t.get("_art").cloned().unwrap_or_else(||json!({})),"uiFontFamily":t["_font"].as_str().unwrap_or(""),"sanitizedCss":css,"defaultView":t["defaultView"]}),
        )
    }
}

use windrop_win_shell::contract::{NativeThemeTokens, RgbaColor};
pub(super) struct Active(pub Mutex<NativeThemeTokens>);
pub(super) fn tokens(payload: &Value) -> NativeThemeTokens {
    let dark = payload["dark"] == true;
    let mut t = match payload["themeId"].as_str() {
        Some("macos") => NativeThemeTokens::macos(dark),
        Some("ink") if !dark => NativeThemeTokens::ink_manga(),
        _ => NativeThemeTokens::fluent(dark),
    };
    t.dark = dark;
    t.theme_id = payload["themeId"].as_str().unwrap_or_default().into();
    t.backdrop_mode = payload["backdropMode"].as_str().unwrap_or("mica").into();
    t.use_mica = t.backdrop_mode != "solid";
    t.title_bar_style = payload["titleBarStyle"]
        .as_str()
        .unwrap_or("windows")
        .into();
    t.window_corners = payload["corners"].as_str().unwrap_or("round").into();
    let vars = &payload["cssVars"];
    for (key, channel) in [
        ("accent", &mut t.accent),
        ("text", &mut t.text),
        ("text-2", &mut t.text_2),
        ("card", &mut t.card),
        ("mica-solid", &mut t.mica_solid),
    ] {
        if let Some(hex) = vars[format!("--nd-{key}")]
            .as_str()
            .and_then(|s| s.strip_prefix('#'))
        {
            if let Ok(n) = u32::from_str_radix(hex, 16) {
                match hex.len() {
                    6 => *channel = RgbaColor::from_argb(n | 0xff000000),
                    8 => *channel = RgbaColor::from_argb(n.rotate_right(8)),
                    _ => {}
                }
            }
        }
    }
    for (key, r) in [
        ("popup-radius", &mut t.popup_radius),
        ("menu-item-radius", &mut t.menu_item_radius),
    ] {
        if let Some(n) = vars[format!("--nd-{key}")]
            .as_str()
            .and_then(|v| v.strip_suffix("px"))
            .and_then(|v| v.parse::<f32>().ok())
        {
            *r = n
        }
    }
    t
}
pub(super) fn sync(app: &AppHandle, window: &tauri::WebviewWindow) {
    if let (Some(t), Ok(hwnd)) = (app.try_state::<Active>(), window.hwnd()) {
        windrop_win_shell::chrome::sync_window_chrome(hwnd.0 as isize, &t.0.lock().unwrap());
    }
}
