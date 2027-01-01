// SPDX-License-Identifier: GPL-2.0-only
//! The desktop resolves opaque IDs and rechecks targets after asynchronous I/O.
use super::{Access, Call, Desktop, Snapshot, authorize, now, radio};
use crate::live::Action;
use windrop_core::{
    history::TransferHistory,
    media_and_folders::{SendProblemKind, SendRules},
    settings::Settings,
};
use windrop_mcp::controls::{Access as Scope, Tool};
use windrop_win_shell::clipboard;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const BAD: &str = "bad_argument";
const STALE: &str = "stale_target";
type Result<T> = std::result::Result<T, &'static str>;

fn selected(v: &Value, keys: &[&str]) -> Value {
    let mut out = json!({});
    for &k in keys {
        if let Some(value) = v.get(k) {
            out[k] = value.clone();
        }
    }
    out
}

fn io_target(tool: &Tool, a: &Value, s: &Snapshot) -> Result<Value> {
    let mut target = json!({});
    if a["device"].is_string() {
        let peer = s.devices.iter().find(|p| p["id"] == a["device"]).ok_or(STALE)?;
        target = selected(peer, &["name", "protocol", "generation"]);
        target["revision"] = json!(s.links.revision);
    }
    if matches!(tool.name, "history_item" | "transfer_retry") {
        let r = s.history.iter().find(|r| a["id"] == r.id).ok_or(STALE)?;
        target["record"] = json!({"name":r.name,"paths":r.paths,"url":r.url});
    }
    Ok(target)
}

// Only the actor authorizes a request and dispatches a transfer. File checks,
// clipboard access and Explorer may block, so run those on a blocking worker.
enum Plan {
    LocalIo,
    Completed,
    Read(Value),
    Run(Action),
    Request(&'static str, Value),
}
use Plan::*;

pub(in crate::live) struct Pending {
    generation: u64,
    tool: &'static Tool,
    call: Call,
    target: Value,
    result: Result<Plan>,
    text: Draft,
}

// A prepared text file belongs to this call until the actor accepts the send.
#[derive(Default)]
struct Draft(Option<PathBuf>);
impl Drop for Draft {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}
type Check<'a> = &'a dyn Fn() -> Result<()>;

fn local_io(name: &str, a: &Value, s: &Snapshot, check: Check, draft: &mut Draft) -> Result<Plan> {
    check()?;
    let result = match name {
        "stage_files" => {
            let paths = a["paths"]
                .as_array()
                .ok_or(BAD)?
                .iter()
                .map(|v| v.as_str().unwrap_or_default().to_owned())
                .collect::<Vec<_>>();
            if paths
                .iter()
                .any(|p| !local_path(p) || !Path::new(p).exists())
            {
                return Err(BAD);
            }
            return Ok(Run(Action::Stage(paths)));
        }
        "send_files" | "send_text" | "send_link" | "send_clipboard" | "transfer_retry" => {
            return send(name, a, s, check, draft);
        }
        "clipboard_text" => {
            json!({"text":clipboard::read_clipboard_text().map_err(|_|STALE)?.chars().take(4096).collect::<String>()})
        }
        "clipboard_copy" => {
            check()?;
            clipboard::set_clipboard_text(a["text"].as_str().ok_or(BAD)?).map_err(|_| STALE)?;
            return Ok(Completed);
        }
        "history_item" => return history(a, s, check),
        _ => return Err(BAD),
    };
    Ok(Read(result))
}

impl Access {
    pub(in crate::live) fn finish_io(
        &mut self,
        pending: Pending,
        s: &mut Snapshot,
    ) -> Option<Action> {
        let Pending {
            generation,
            tool,
            call: (req, reply),
            target,
            result,
            mut text,
        } = pending;
        self.active_io.take();
        if reply.is_closed() {
            return None;
        }
        // A native action already submitted while permitted cannot be undone.
        // Never report it as rejected because the grant changed afterwards.
        if matches!(&result, Ok(Completed)) {
            let _ = reply.send(json!({"status":"completed"}));
            return None;
        }
        self.expire(&mut s.mcp);
        if self.generation != generation
            || authorize(tool.name, s.mcp.enabled, s.mcp.write).is_err()
        {
            let _ = reply.send(json!({"error":"access_changed"}));
            return None;
        }
        let response = match result {
            Ok(Run(action)) => {
                // Reject replaced devices or changed history after a slow disk read.
                if io_target(tool, &req["arguments"], s).is_ok_and(|t| t == target)
                {
                    return reply
                        .send(json!({"status":"requested","verified":false}))
                        .ok()
                        .map(|_| {
                            text.0.take();
                            action
                        });
                }
                json!({"error": STALE})
            }
            Ok(Read(v)) => v,
            Err(e) => json!({"error":e}),
            _ => json!({"error":BAD}),
        };
        let _ = reply.send(response);
        None
    }

    pub(in crate::live) fn control(
        &mut self,
        tool: &'static Tool,
        call: Call,
        s: &mut Snapshot,
        d: &Desktop,
        tr: &mut crate::live::transfers::Transfers,
        io: &mut tokio::task::JoinSet<Pending>,
    ) -> Option<Action> {
        let (req, reply) = call;
        if reply.is_closed() {
            return None;
        }
        self.expire(&mut s.mcp);
        let args = &req["arguments"];
        let result = (|| -> Result<Plan> {
            authorize(tool.name, s.mcp.enabled, s.mcp.write)?;
            if !tool.valid(args) {
                return Err(BAD);
            }
            if matches!(
                tool.name,
                "adapter_set" | "profile_save" | "profile_restore"
            ) && !s.mcp.tune
            {
                return Err("trial_permission");
            }
            if tool.name == "transfer_cancel" {
                let device = args["device"].as_str().ok_or(BAD)?;
                let id = tr.outgoing_id(device).ok_or(STALE)?.to_owned();
                tr.cancel_confirmed(d, device, &id).map_err(|_| STALE)?;
                return Ok(Read(json!({"status":"requested","verified":false})));
            }
            let result = plan(tool.name, args, s, d, !tr.finished())?;
            if matches!(&result, LocalIo) && !io.is_empty() {
                return Err("busy");
            }
            Ok(result)
        })();
        s.mcp.calls += 1;
        if self.audit.len() == 32 {
            self.audit.pop_front();
        }
        let outcome = if result.is_err() {
            "rejected"
        } else {
            "requested"
        };
        self.audit
            .push_back(json!({"unix_ms":now(),"operation":tool.name,"outcome":outcome}));
        if result.is_ok() && tool.access == Scope::Write {
            s.mcp.changes += 1;
        }
        match result {
            Err(code) => {
                let _ = reply.send(json!({"error":code}));
            }
            Ok(Completed) => {
                let _ = reply.send(json!({"status":"completed"}));
            }
            Ok(LocalIo) => {
                let target = match io_target(tool, args, s) {
                    Ok(target) => target,
                    Err(code) => {
                        let _ = reply.send(json!({"error":code}));
                        return None;
                    }
                };
                let (permit, cancel) = tokio::sync::oneshot::channel();
                self.active_io = Some(cancel);
                let until = self.until;
                let generation = self.generation;
                let snap = Snapshot {
                    devices: s.devices.clone(),
                    links: s.links.clone(),
                    history: s.history.clone(),
                    ..Snapshot::default()
                };
                io.spawn_blocking(move || {
                    let check = || {
                        if reply.is_closed()
                            || permit.is_closed()
                            || until.is_some_and(|end| std::time::Instant::now() >= end)
                        {
                            Err("access_changed")
                        } else {
                            Ok(())
                        }
                    };
                    let mut text = Draft::default();
                    let result = local_io(tool.name, &req["arguments"], &snap, &check, &mut text);
                    Pending {
                        text,
                        generation,
                        tool,
                        call: (req, reply),
                        target,
                        result,
                    }
                });
            }
            Ok(Read(data)) => {
                let _ = reply.send(data);
            }
            Ok(Run(action)) => {
                if reply
                    .send(json!({"status":"requested","verified":false}))
                    .is_ok()
                {
                    return Some(action);
                }
            }
            Ok(Request(name, args)) => {
                let (tx, rx) = tokio::sync::oneshot::channel::<crate::live::Reply>();
                tokio::spawn(async move {
                    let value = match rx.await {
                        Ok(Ok(v)) if name == "fetch_store_catalog" => {
                            let plugins = v["plugins"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter(|p| p["reviewed"] == true)
                                .take(80)
                                .map(|p| {
                                    selected(p, &["id", "name", "version", "sha256", "permissions"])
                                })
                                .collect::<Vec<_>>();
                            json!({"plugins":plugins})
                        }
                        Ok(Ok(_)) => json!({"status":"completed"}),
                        _ => json!({"error":"action_failed"}),
                    };
                    let _ = reply.send(value);
                });
                return Some(Action::Request(name, args, tx));
            }
        }
        None
    }
}

const BOOL_KEYS: &[&str] = &[
    "Discoverable",
    "LocalSendOn",
    "QuickShareOn",
    "HuaweiShareOn",
    "XiaomiShareOn",
    "MtaOn",
    "MtaV1On",
    "ShowTransferSpeed",
    "CheckUpdates",
    "PreviewUpdates",
    "DeleteInstallerAfterInstall",
    "PreserveTimestamps",
    "AutoCopyReceivedText",
    "DragFloatWindow",
    "SortReceivedFiles",
    "StartWithWindows",
    "Hotkey",
    "FinderLook",
    "AppleIdOn",
    "RelayOn",
];
const CHOICES: &[(&str, &[&str])] = &[
    ("DeviceView", &["radar", "list", "grid"]),
    ("ColorMode", &["system", "light", "dark"]),
    ("Receive", &["everyone", "contacts"]),
    ("XiaomiMode", &["account", "everyone"]),
];
fn preference(key: &str, value: Option<&Value>) -> Result<Value> {
    let default = json!(Settings::default());
    let v = value.unwrap_or(&default[key]);
    let valid = BOOL_KEYS.contains(&key) && v.is_boolean()
        || CHOICES
            .iter()
            .any(|(k, choices)| key == *k && v.as_str().is_some_and(|s| choices.contains(&s)))
        || key == "CardRadius" && (v.is_null() || v.as_u64().is_some_and(|r| r <= 24));
    if !valid {
        return Err(BAD);
    }
    Ok(json!({(key):v}))
}
use windrop_api::local_path;
fn send(name: &str, a: &Value, s: &Snapshot, check: Check, draft: &mut Draft) -> Result<Plan> {
    let peer = s
        .devices
        .iter()
        .find(|p| p["id"] == a["device"] && windrop_core::linked_devices::available(p))
        .ok_or(STALE)?;
    let files = match name {
        "send_files" => a["paths"]
            .as_array()
            .ok_or(BAD)?
            .iter()
            .map(|v| v.as_str().unwrap_or_default().to_owned())
            .collect(),
        "send_link" => vec![a["url"].as_str().ok_or(BAD)?.to_owned()],
        "send_clipboard" => {
            check()?;
            clipboard::extract_clipboard_payload()
        }
        "send_text" => {
            check()?;
            let path = windrop_win_shell::ole_drop::write_shared_temp(
                None,
                "message",
                ".txt",
                a["text"].as_str().ok_or(BAD)?.as_bytes(),
            )
            .map_err(|_| "storage")?;
            let name = path.to_string_lossy().into_owned();
            draft.0 = Some(path);
            vec![name]
        }
        "transfer_retry" => {
            let r = s
                .history
                .iter()
                .find(|r| a["id"] == r.id && r.direction == "sent")
                .ok_or(STALE)?;
            if r.is_link() {
                vec![r.url.clone()]
            } else {
                r.paths.clone()
            }
        }
        _ => return Err(BAD),
    };
    if files.is_empty()
        || files.iter().any(|f| {
            if TransferHistory::is_web_url(f) {
                name == "send_files" || f.chars().any(char::is_control)
            } else {
                name == "send_link" || !local_path(f) || !Path::new(f).exists()
            }
        })
    {
        return Err(BAD);
    }
    if let Some(problem) = SendRules::check(&files) {
        return Err(match problem.kind {
            SendProblemKind::Folder => "folder_unsupported",
            _ => BAD,
        });
    }
    Ok(Run(Action::Transfer(
        "send_to_devices",
        windrop_api::Target::capture(peer, s.links.revision).ok_or(STALE)?.send(&files),
    )))
}

fn history(a: &Value, s: &Snapshot, check: Check) -> Result<Plan> {
    let r = s.history.iter().find(|r| a["id"] == r.id).ok_or(STALE)?;
    match a["operation"].as_str().ok_or(BAD)? {
        "delete" => return Ok(Run(Action::Delete(Some(r.id.clone())))),
        "copy" => {
            let paths = r
                .paths
                .iter()
                .filter(|p| local_path(p))
                .map(PathBuf::from)
                .collect::<Vec<_>>();
            let link = TransferHistory::is_web_url(&r.url).then_some(r.url.as_str());
            check()?;
            if paths.is_empty() && link.is_none()
                || !clipboard::set_clipboard_dual(&paths, link, r.is_received()).ok
            {
                return Err(STALE);
            }
        }
        "open" | "locate" => {
            // Match history UI: never execute received files.
            let target = if a["operation"] == "open" && TransferHistory::is_web_url(&r.url) {
                r.url.clone()
            } else {
                let path = r
                    .paths
                    .iter()
                    .filter(|p| local_path(p))
                    .map(Path::new)
                    .find(|p| p.exists())
                    .ok_or(STALE)?;
                let dir = if path.is_dir() {
                    path
                } else {
                    path.parent().ok_or(STALE)?
                };
                dir.to_string_lossy().into_owned()
            };
            let text: Vec<_> = target.encode_utf16().chain([0]).collect();
            check()?;
            let status = unsafe {
                windows_sys::Win32::UI::Shell::ShellExecuteW(
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    text.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    1,
                )
            };
            if status as usize <= 32 {
                return Err(STALE);
            }
        }
        _ => return Err(BAD),
    }
    Ok(Completed)
}

fn options(p: &Value) -> Vec<Value> {
    p["settings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["type"] != "secret" && r["key"].as_str().is_some_and(|s| !s.starts_with('$')))
        .map(|r| selected(r, &["key", "type", "label", "choices"]))
        .collect()
}
fn plan(name: &str, a: &Value, s: &mut Snapshot, d: &Desktop, busy: bool) -> Result<Plan> {
    let id = a["id"].as_str().unwrap_or_default();
    let key = a["key"].as_str().unwrap_or_default();
    let output = match name {
        "devices_list" => {
            let devices = s
                .devices
                .iter()
                .take(80)
                .map(|p| {
                    let mut v = selected(
                        p,
                        &[
                            "name",
                            "id",
                            "protocol",
                            "state",
                            "isDefault",
                            "status",
                            "progress",
                            "canCancel",
                            "busy",
                            "presence",
                        ],
                    );
                    v["available"] = json!(windrop_core::linked_devices::available(p));
                    v["group"] = json!(s.links.owner(p).map(|g| &g.name));
                    v["request"] = selected(
                        &p["ask"],
                        &[
                            "id",
                            "wants",
                            "receiving",
                            "progress",
                            "status",
                            "totalBytes",
                        ],
                    );
                    v
                })
                .collect::<Vec<_>>();
            let groups = s
                .links
                .groups
                .iter()
                .map(|g| json!({"id":g.id,"name":g.name,"members":g.entries.len()}))
                .collect::<Vec<_>>();
            json!({"devices":devices,"groups":groups,"busy":busy,"protocols":s.protocols})
        }
        "group_create" | "group_remove" => {
            use windrop_core::linked_devices::{Entry, Group, discoverable};
            if s.links_invalid {
                return Err(STALE);
            }
            let mut book = s.links.clone();
            if name == "group_create" {
                let mut group = Group::new(a["name"].as_str().ok_or(BAD)?.trim().to_owned());
                for device in a["devices"].as_array().ok_or(BAD)? {
                    let p = s
                        .devices
                        .iter()
                        .find(|p| p["id"] == *device && discoverable(p))
                        .ok_or(STALE)?;
                    if book.owner(p).is_some() || group.entries.iter().any(|e| e.matches(p)) {
                        return Err(BAD);
                    }
                    group.entries.push(Entry::capture(p));
                }
                book.groups.push(group);
            } else {
                let index = book.groups.iter().position(|g| g.id == id).ok_or(STALE)?;
                book.groups.remove(index);
            }
            if !book.valid() {
                return Err(BAD);
            }
            return Ok(Run(Action::Links(book)));
        }
        "staged_list" => {
            json!({"paths":s.files.iter().take(64).collect::<Vec<_>>(),"count":s.files.len()})
        }
        "stage_files" => return Ok(LocalIo),
        "stage_remove" => {
            let path = s
                .files
                .iter()
                .find(|p| a["path"] == p.as_str())
                .ok_or(STALE)?;
            return Ok(Run(Action::Unstage(path.clone())));
        }
        "stage_clear" => return Ok(Run(Action::Clear)),
        "send_files" | "send_text" | "send_link" | "send_clipboard" | "transfer_retry"
        | "clipboard_text" | "clipboard_copy" | "history_item" => return Ok(LocalIo),
        "receive_answer" => {
            let p = s
                .devices
                .iter()
                .find(|p| p["ask"]["id"] == a["request"] && p["ask"]["receiving"] != true)
                .ok_or(STALE)?;
            return Ok(Run(Action::Transfer(
                "answer_request",
                json!({"requestId":p["ask"]["id"],"accept":a["accept"]}),
            )));
        }
        "device_favorite" => {
            let p = s
                .devices
                .iter()
                .find(|p| p["id"] == a["device"])
                .ok_or(STALE)?;
            if !windrop_core::linked_devices::discoverable(p) {
                return Err(STALE);
            }
            if (p["isDefault"] == true) != (a["enabled"] == true) {
                return Ok(Run(Action::Transfer(
                    "toggle_default_device",
                    json!({"deviceId":a["device"]}),
                )));
            }
            json!({"status":"unchanged"})
        }
        "history_list" => {
            let q = a["query"].as_str().ok_or(BAD)?.to_lowercase();
            let rows=s.history.iter().filter(|r|r.name.to_lowercase().contains(&q)||r.peer.to_lowercase().contains(&q))
                .take(30).map(|r|json!({"id":r.id,"name":r.name,"peer":r.peer,"direction":r.direction,"status":r.status,
                    "bytes":r.bytes,"when":r.when,"paths":r.paths.iter().take(3).collect::<Vec<_>>() })).collect::<Vec<_>>();
            json!({"items":rows})
        }
        "preferences_get" => {
            let settings = json!(d.core.settings().map_err(|_| STALE)?);
            let default = json!(Settings::default());
            let mut fields = json!({});
            for k in BOOL_KEYS
                .iter()
                .copied()
                .chain(CHOICES.iter().map(|v| v.0))
                .chain(["CardRadius"])
            {
                fields[k] = json!({"value":settings[k],"default":default[k]});
                if let Some((_, choices)) = CHOICES.iter().find(|(key, _)| *key == k) {
                    fields[k]["choices"] = json!(choices);
                }
            }
            fields
        }
        "preference_set" | "preference_reset" => {
            return Ok(Run(Action::Settings(preference(key, a.get("value"))?)));
        }
        "adapter_options" => {
            json!({"current":radio(&s.wifi),"available":crate::hardware::assisted_options(&s.wifi),"trial_allowed":s.mcp.tune})
        }
        "adapter_set" => {
            if busy {
                return Err("busy");
            }
            let cmd = crate::hardware::assisted_command(&s.wifi, key, &a["value"])
                .ok_or("unsupported")?;
            return Ok(Run(Action::Service(cmd)));
        }
        "wifi_action" => {
            return Ok(Run(Action::Service(
                json!({"do":if a["operation"]=="scan"{"wifi-scan"}else{"wifi-disconnect"}}),
            )));
        }
        "wifi_list" => {
            let networks = |k: &str| {
                s.wifi[k]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(80)
                    .map(|n| {
                        selected(
                            n,
                            &["ssid", "dbm", "security", "saved", "connected", "auto"],
                        )
                    })
                    .collect::<Vec<_>>()
            };
            json!({"state":s.wifi["wifi"],"ssid":s.wifi["ssid"],"networks":networks("networks"),"known":networks("known")})
        }
        "wifi_saved" => {
            let ssid = &a["ssid"];
            if !s.wifi["known"]
                .as_array()
                .is_some_and(|v| v.iter().any(|n| n["ssid"] == *ssid))
            {
                return Err(STALE);
            }
            let cmd = match a["operation"].as_str().ok_or(BAD)? {
                "connect" => json!({"do":"wifi-connect","hidden":true,"ssid":ssid}),
                "forget" => json!({"do":"wifi-forget","ssid":ssid}),
                "auto_on" | "auto_off" => {
                    json!({"do":"wifi-auto","ssid":ssid,"on":a["operation"]=="auto_on"})
                }
                _ => return Err(BAD),
            };
            return Ok(Run(Action::Service(cmd)));
        }
        "race_status" => {
            json!({"available":s.race.is_object(),"protocols":s.race["protocols"],"protocol":s.race["protocol"],
            "direction":s.race["dir"],"busy":s.race["busy"].is_string(),"file_ready":s.race["file"]["hash"].is_string(),
            "run":s.race["view"]["record"]["proof"]["run"]})
        }
        "race_protocol" | "race_action" | "race_result" => {
            if !s.race.is_object() {
                return Err(STALE);
            }
            if s.race["busy"].is_string() && a["operation"] != "cancel" {
                return Err("busy");
            }
            let cmd = match name {
                "race_protocol"
                    if s.race["protocols"]
                        .as_array()
                        .is_some_and(|p| p.contains(&a["protocol"])) =>
                {
                    json!({"op":"protocol","protocol":a["protocol"]})
                }
                "race_result" if s.race["view"]["record"]["proof"]["run"] == a["run"] => {
                    json!({"op":a["operation"],"run":a["run"],"share":false})
                }
                "race_action" => match a["operation"].as_str().ok_or(BAD)? {
                    "send" | "receive" => {
                        json!({"op":"arm","dir":if a["operation"]=="send"{0}else{1}})
                    }
                    "login" | "logout" | "generate" | "cancel" => json!({"op":a["operation"]}),
                    _ => return Err(BAD),
                },
                _ => return Err(STALE),
            };
            return Ok(Run(Action::Race(cmd)));
        }
        "plugins_list" => {
            let plugins = d
                .installed()
                .map_err(|_| STALE)?
                .iter()
                .map(|p| {
                    let mut v = selected(p, &["id", "name", "version", "enabled", "category"]);
                    v["settings"] = json!(options(p));
                    v
                })
                .collect::<Vec<_>>();
            json!({"plugins":plugins,"modules":s.available.as_ref(),"pages":s.apps.items().map(|(_,p)|json!({"id":p.owner,"name":p.name})).collect::<Vec<_>>()})
        }
        "store_list" => {
            return Ok(Request(
                "fetch_store_catalog",
                json!({"sources":d.core.settings().map_err(|_|STALE)?.store_sources}),
            ));
        }
        "plugin_install" => {
            let entry = d
                .catalog
                .lock()
                .map_err(|_| STALE)?
                .reviewed_entry(id, a["sha256"].as_str().ok_or(BAD)?)
                .ok_or(STALE)?;
            return Ok(Request("install_store_plugin", json!({"entry":entry})));
        }
        "plugin_remove" | "plugin_enable" | "plugin_setting" => {
            let installed = d.installed().map_err(|_| STALE)?;
            let p = installed
                .iter()
                .find(|p| p["id"] == id && p["error"].is_null())
                .ok_or(STALE)?;
            let cmd = match name {
                "plugin_remove" => "remove_plugin",
                "plugin_enable" => "plugin_enabled",
                _ if options(p).iter().any(|v| v["key"] == key) => "save_plugin_setting",
                _ => return Err(BAD),
            };
            return Ok(Request(cmd, a.clone()));
        }
        "plugin_page" | "plugin_control" => {
            let slot = s.apps.find(id).ok_or(STALE)?;
            let page = s.apps.page(slot).ok_or(STALE)?;
            if name == "plugin_control" {
                let rev = a["revision"].as_u64().ok_or(BAD)?;
                let action = a["action"].as_str().ok_or(BAD)?;
                s.apps
                    .dispatch(slot, rev, action, &a["inputs"])
                    .map_err(|_| STALE)?;
                return Ok(Run(Action::App(
                    slot,
                    rev,
                    action.into(),
                    a["inputs"].clone(),
                )));
            }
            let mut controls = vec![];
            let mut add = |v: &Value| {
                if v["id"].is_string() && v.get("native").is_none() {
                    controls.push(selected(
                        v,
                        &[
                            "id",
                            "kind",
                            "label",
                            "title",
                            "disabled",
                            "checked",
                            "ariaLabel",
                        ],
                    ));
                }
            };
            for section in page.doc["sections"].as_array().into_iter().flatten() {
                for row in section["rows"].as_array().into_iter().flatten() {
                    add(row);
                    if row["disabled"] != true {
                        for b in row["buttons"].as_array().into_iter().flatten() {
                            add(b);
                        }
                    }
                }
            }
            add(&page.doc["footer"]);
            json!({"revision":page.rev,"controls":controls})
        }
        "account_status" => {
            json!({"login_request":s.login_request,"apple_present":s.apple_present,"xiaomi_signed_in":crate::live::accounts::xiaomi()["signedIn"]})
        }
        "account_login" => {
            s.login_request = Some("pending");
            s.control_page = (
                s.control_page.0.wrapping_add(1),
                format!("{}_login", a["account"].as_str().ok_or(BAD)?),
            );
            json!({"status":"requested","next":"Complete sign-in locally."})
        }
        "profile_save" | "profile_restore" => {
            if busy {
                return Err("busy");
            }
            return Ok(Run(Action::McpSave(name == "profile_restore")));
        }
        "account_logout" => {
            return Ok(Request(
                if a["account"] == "apple" {
                    "appleid_sign_out"
                } else {
                    "xiaomi_lyra_logout"
                },
                Value::Null,
            ));
        }
        "desktop_page" => {
            if s.login_request == Some("pending") {
                s.login_request = Some("cancelled");
            }
            s.control_page = (
                s.control_page.0.wrapping_add(1),
                a["page"].as_str().ok_or(BAD)?.to_owned(),
            );
            json!({"status":"requested","verified":false})
        }
        "update_status" => {
            json!({"current":windrop_core::APP_VERSION,"pending":s.update_tag,"preview":s.update_preview})
        }
        "update_check" => return Ok(Run(Action::Update(None))),
        "update_install" => {
            let tag = s
                .update_tag
                .clone()
                .filter(|t| a["tag"] == *t)
                .ok_or(STALE)?;
            return Ok(Run(Action::Update(Some(tag))));
        }
        _ => return Err("unknown_action"),
    };
    Ok(Read(output))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_send_rejects_directories_before_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let file = tempfile::NamedTempFile::new().unwrap();
        let mut state = Snapshot::default();
        state.devices.push(json!({"id":"peer","generation":"current","protocol":"airdrop"}));
        let mut draft = Draft::default();
        let directory = json!({"device":"peer","paths":[dir.path()]});
        assert!(matches!(send("send_files", &directory, &state, &|| Ok(()), &mut draft), Err("folder_unsupported")));
        let mixed = json!({"device":"peer","paths":[file.path(),dir.path()]});
        assert!(matches!(send("send_files", &mixed, &state, &|| Ok(()), &mut draft), Err("folder_unsupported")));
        let regular = json!({"device":"peer","paths":[file.path()]});
        assert!(matches!(send("send_files", &regular, &state, &|| Ok(()), &mut draft), Ok(Run(Action::Transfer("send_to_devices", _)))));
        let duplicate = json!({"device":"peer","paths":[file.path(),file.path()]});
        assert!(matches!(send("send_files", &duplicate, &state, &|| Ok(()), &mut draft), Err(BAD)));
        assert!(draft.0.is_none());
    }
    #[test]
    fn permission_and_credential_fields_are_not_preferences() {
        for k in [
            "McpEnabled",
            "PluginsOff",
            "AlwaysAccept",
            "StoreSources",
            "HotkeyKeys",
            "UpdateSource",
            "AppleIdUserAgent",
        ] {
            assert!(preference(k, Some(&json!(true))).is_err());
            assert!(preference(k, None).is_err());
        }
        assert!(preference("Discoverable", Some(&json!("false"))).is_err());
        assert!(preference("DeviceView", Some(&json!("list"))).is_ok());
        assert!(preference("ShowTransferSpeed", None).is_ok());
    }
    #[test]
    fn slow_io_does_not_target_a_replacement_peer() {
        let mut s = Snapshot::default();
        s.devices.push(json!({"id":"a","generation":"before"}));
        let tool = windrop_mcp::controls::find("send_text").unwrap();
        let a = json!({"device":"a","text":"hello"});
        let original = io_target(tool, &a, &s).unwrap();
        s.devices[0]["generation"] = json!("after");
        assert_ne!(original, io_target(tool, &a, &s).unwrap());
        s.devices.clear();
        assert!(io_target(tool, &a, &s).is_err());
    }
    #[test]
    fn file_preparation_checks_the_original_grant_before_staging() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let a = json!({"paths":[file.path()]});
        let mut s = Snapshot::default();
        s.mcp.enabled = true;
        s.mcp.write = true;
        let tool = windrop_mcp::controls::find("stage_files").unwrap();
        let mut access = Access::default();
        for generation in [0, 1] {
            let (reply, mut rx) = tokio::sync::oneshot::channel();
            let target = io_target(tool, &a, &s).unwrap();
            let pending = Pending {
                tool,
                generation: 0,
                call: (json!({"arguments":a}), reply),
                target,
                text: Draft::default(),
                result: local_io(tool.name, &a, &s, &|| Ok(()), &mut Draft::default()),
            };
            access.generation = generation;
            let action = access.finish_io(pending, &mut s);
            assert_eq!(matches!(action, Some(Action::Stage(_))), generation == 0);
            assert_eq!(rx.try_recv().unwrap()["error"].is_string(), generation != 0);
        }
    }

    #[test]
    fn revoked_io_has_no_native_side_effect_and_drops_text() {
        let mut s = Snapshot::default();
        let mut access = Access::default();
        let (permit, cancel) = tokio::sync::oneshot::channel();
        access.active_io = Some(cancel);
        access.configure(&mut s.mcp, false, false);
        assert!(permit.is_closed());
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.path().to_owned();
        let mut draft = Draft(Some(path.clone()));
        drop(file.keep().unwrap());
        let result = local_io(
            "send_text",
            &json!({}),
            &s,
            &|| Err("access_changed"),
            &mut draft,
        );
        assert!(matches!(result, Err("access_changed")));
        drop(draft);
        assert!(!path.exists());
    }
    #[test]
    fn paths_and_secrets() {
        for path in [
            r"\\host\share",
            r"\\.\pipe\name",
            "relative.txt",
            "C:/abc:stream",
            "https://example.org",
        ] {
            assert!(!local_path(path));
        }
        assert!(local_path(r"C:\photos\image.jpg"));
        assert!(options(&json!({"settings":[{"key":"pwd","type":"secret"}]})).is_empty());
    }
}
