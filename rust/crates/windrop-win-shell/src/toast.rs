// SPDX-License-Identifier: GPL-2.0-only
//! WinRT XML Toast notifications (`Windows.UI.Notifications`) (`app/client/Shell.cs`).

use crate::contract::ToastPayload;
use crate::shell_reg::{register_identity, register_protocol, AUMID};
use windrop_core::media_and_folders::MediaTypes;
use std::path::Path;
use windows::core::HSTRING;
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{
    NotificationSetting, ToastNotification, ToastNotificationManager,
};

/// Explains why Windows will not display a toast notification (`None` when enabled).
pub fn blocked_reason(setting: NotificationSetting) -> Option<&'static str> {
    match setting {
        NotificationSetting::Enabled => None,
        NotificationSetting::DisabledForApplication => {
            Some("windrop's notifications are turned off in Windows Settings")
        }
        NotificationSetting::DisabledForUser => {
            Some("notifications are turned off in Windows Settings")
        }
        NotificationSetting::DisabledByGroupPolicy => {
            Some("notifications are turned off by group policy")
        }
        _ => Some("notifications are not available"),
    }
}

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c < ' ' && !matches!(c, '\t' | '\n' | '\r') => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn path_to_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let encoded = raw.trim_start_matches('/').split('/').enumerate().map(|(i, component)| {
        if i == 0 && component.len() == 2 && component.ends_with(':') {
            component.to_owned()
        } else {
            percent_encode_component(component)
        }
    }).collect::<Vec<_>>().join("/");
    format!("file:///{encoded}")
}

fn hero_xml(hero: Option<&Path>) -> String {
    let Some(p) = hero else {
        return String::new();
    };
    if !p.exists() || !MediaTypes::is_toast_previewable(p) {
        return String::new();
    }
    format!(
        "\n                <image placement=\"hero\" src=\"{}\"/>",
        xml_escape(&path_to_file_uri(p))
    )
}

/// Builds the WinRT Toast XML payload and optional notification tag.
pub fn build_toast_xml(payload: &ToastPayload) -> (String, Option<String>, Option<String>) {
    match payload {
        ToastPayload::Ask {
            id,
            what,
            hero_image_path,
            allow_always,
            title_text,
            accept_label,
            always_accept_label,
            decline_label,
            ..
        } => {
            let eid = percent_encode_component(id);
            let accept = xml_escape(&format!("windrop:answer?id={eid}&accept=1"));
            let always = xml_escape(&format!("windrop:answer?id={eid}&accept=1&always=1"));
            let decline = xml_escape(&format!("windrop:answer?id={eid}&accept=0"));
            let always_xml = if *allow_always {
                format!(
                    "<action content=\"{}\" arguments=\"{always}\" activationType=\"protocol\"/>",
                    xml_escape(always_accept_label)
                )
            } else {
                String::new()
            };
            let hero = hero_xml(hero_image_path.as_deref());
            let xml = format!(
                "<toast scenario=\"reminder\" launch=\"windrop:open\" activationType=\"protocol\">\n\
                 <visual><binding template=\"ToastGeneric\">\n\
                   <text>{}</text>\n\
                   <text>{}</text>{hero}\n\
                 </binding></visual>\n\
                 <actions>\n\
                   <action content=\"{}\" arguments=\"{accept}\" activationType=\"protocol\"/>\n\
                   {always_xml}\n\
                   <action content=\"{}\" arguments=\"{decline}\" activationType=\"protocol\"/>\n\
                 </actions>\n\
                </toast>",
                xml_escape(title_text),
                xml_escape(what),
                xml_escape(accept_label),
                xml_escape(decline_label),
            );
            (xml, Some(format!("ask-{id}")), None)
        }
        ToastPayload::Update {
            title_text,
            body_text,
            now_label,
            later_label,
            ..
        } => {
            let xml = format!(
                "<toast launch=\"windrop:update\" activationType=\"protocol\">\n\
                 <visual><binding template=\"ToastGeneric\">\n\
                   <text>{}</text>\n\
                   <text>{}</text>\n\
                 </binding></visual>\n\
                 <actions>\n\
                   <action content=\"{}\" arguments=\"windrop:update\" activationType=\"protocol\"/>\n\
                   <action content=\"{}\" arguments=\"dismiss\" activationType=\"system\"/>\n\
                 </actions>\n\
                </toast>",
                xml_escape(title_text),
                xml_escape(body_text),
                xml_escape(now_label),
                xml_escape(later_label),
            );
            (xml, Some("update".to_string()), None)
        }
        ToastPayload::Done {
            id,
            title,
            body,
            folder,
        } => {
            let launch = match folder {
                Some(f) => format!(
                    "windrop:folder?path={}",
                    percent_encode_component(&f.to_string_lossy())
                ),
                None => "windrop:open".to_string(),
            };
            let xml = format!(
                "<toast launch=\"{}\" activationType=\"protocol\">\n\
                 <visual><binding template=\"ToastGeneric\">\n\
                   <text>{}</text>\n\
                   <text>{}</text>\n\
                 </binding></visual>\n\
                </toast>",
                xml_escape(&launch),
                xml_escape(title),
                xml_escape(body),
            );
            (xml, None, Some(format!("ask-{id}")))
        }
        ToastPayload::Received {
            id,
            title,
            body,
            folder,
            record_id,
            hero_image_path,
            is_link,
            batch_id,
            subtitle,
            open_link_label,
            copy_link_label,
            copy_label,
            open_folder_label,
        } => {
            let folder_s = folder.to_string_lossy();
            let launch = if *is_link {
                if let Some(ref rid) = record_id {
                    format!("windrop:openurl?id={}", percent_encode_component(rid))
                } else {
                    format!(
                        "windrop:folder?path={}",
                        percent_encode_component(&folder_s)
                    )
                }
            } else {
                format!(
                    "windrop:folder?path={}",
                    percent_encode_component(&folder_s)
                )
            };
            let hero = hero_xml(hero_image_path.as_deref());
            let sub_xml = match subtitle.as_deref() {
                Some(s) if !s.is_empty() => {
                    format!("\n                <text>{}</text>", xml_escape(s))
                }
                _ => String::new(),
            };
            let actions_xml = if let Some(ref rid) = record_id {
                let copy_arg = if let Some(ref bid) = batch_id {
                    format!("windrop:copy?batch={}", percent_encode_component(bid))
                } else {
                    format!("windrop:copy?id={}", percent_encode_component(rid))
                };
                if *is_link {
                    let open_arg = format!("windrop:openurl?id={}", percent_encode_component(rid));
                    format!(
                        "<actions>\n\
                           <action content=\"{}\" arguments=\"{}\" activationType=\"protocol\"/>\n\
                           <action content=\"{}\" arguments=\"{}\" activationType=\"protocol\"/>\n\
                         </actions>",
                        xml_escape(open_link_label),
                        xml_escape(&open_arg),
                        xml_escape(copy_link_label),
                        xml_escape(&copy_arg),
                    )
                } else {
                    let folder_arg = format!(
                        "windrop:folder?path={}",
                        percent_encode_component(&folder_s)
                    );
                    format!(
                        "<actions>\n\
                           <action content=\"{}\" arguments=\"{}\" activationType=\"protocol\"/>\n\
                           <action content=\"{}\" arguments=\"{}\" activationType=\"protocol\"/>\n\
                         </actions>",
                        xml_escape(copy_label),
                        xml_escape(&copy_arg),
                        xml_escape(open_folder_label),
                        xml_escape(&folder_arg),
                    )
                }
            } else {
                String::new()
            };
            let xml = format!(
                "<toast launch=\"{}\" activationType=\"protocol\">\n\
                 <visual><binding template=\"ToastGeneric\">\n\
                   <text>{}</text>\n\
                   <text>{}</text>{sub_xml}{hero}\n\
                 </binding></visual>\n\
                 {actions_xml}\n\
                </toast>",
                xml_escape(&launch),
                xml_escape(title),
                xml_escape(body),
            );
            (xml, None, Some(format!("ask-{id}")))
        }
        ToastPayload::Plugin {
            plugin,
            title,
            body,
        } => {
            let xml = format!(
                "<toast launch=\"windrop:open\" activationType=\"protocol\">\n\
                 <visual><binding template=\"ToastGeneric\">\n\
                   <text>{}</text>\n\
                   <text>{}</text>\n\
                   <text placement=\"attribution\">{}</text>\n\
                 </binding></visual>\n\
                </toast>",
                xml_escape(title),
                xml_escape(body),
                xml_escape(plugin),
            );
            (xml, None, None)
        }
        ToastPayload::Copied { title, body } => {
            let xml = format!(
                "<toast launch=\"windrop:open\" activationType=\"protocol\">\n\
                 <visual><binding template=\"ToastGeneric\">\n\
                   <text>{}</text>\n\
                   <text>{}</text>\n\
                 </binding></visual>\n\
                </toast>",
                xml_escape(title),
                xml_escape(body),
            );
            (xml, Some("copied".to_string()), None)
        }
    }
}

pub fn show_toast(payload: &ToastPayload) -> Option<String> {
    if let Ok(exe) = std::env::current_exe() {
        register_protocol(&exe.to_string_lossy());
    }
    register_identity();
    let (xml, tag, clear_ask_tag) = build_toast_xml(payload);
    let err = show_xml(&xml, tag.as_deref());
    if let Some(ask_tag) = clear_ask_tag {
        remove_tag(&ask_tag);
    }
    err
}

pub fn dismiss_ask(id: &str) {
    remove_tag(&format!("ask-{id}"));
}

fn remove_tag(ask_tag: &str) {
    if let Ok(hist) = ToastNotificationManager::History() {
        let _ = hist.RemoveGroupedTagWithId(
            &HSTRING::from(ask_tag),
            &HSTRING::from("windrop"),
            &HSTRING::from(AUMID),
        );
    }
}

fn show_xml(xml: &str, tag: Option<&str>) -> Option<String> {
    let doc = match XmlDocument::new() {
        Ok(d) => d,
        Err(e) => return Some(e.to_string()),
    };
    if let Err(e) = doc.LoadXml(&HSTRING::from(xml)) {
        return Some(e.to_string());
    }
    let toast = match ToastNotification::CreateToastNotification(&doc) {
        Ok(t) => t,
        Err(e) => return Some(e.to_string()),
    };
    if let Some(t) = tag {
        let _ = toast.SetTag(&HSTRING::from(t));
        let _ = toast.SetGroup(&HSTRING::from("windrop"));
    }
    let notifier = match ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))
    {
        Ok(n) => n,
        Err(e) => return Some(e.to_string()),
    };
    if let Err(e) = notifier.Show(&toast) {
        return Some(e.to_string());
    }
    match notifier.Setting() {
        Ok(setting) => blocked_reason(setting).map(str::to_string),
        Err(_) => None,
    }
}

#[test]
fn hero_uri_escapes_path_without_losing_drive() {
    assert_eq!(path_to_file_uri(Path::new(r"C:\猫 1\100%#2.jpg")),
               "file:///C:/%E7%8C%AB%201/100%25%232.jpg");
}
