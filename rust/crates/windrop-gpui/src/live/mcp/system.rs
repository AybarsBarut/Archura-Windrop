// SPDX-License-Identifier: GPL-2.0-only
//! Read-only Windows evidence. Resolve interface GUIDs locally; emit no aliases,
// instance IDs, network addresses, account identifiers or arbitrary log lines.
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    ptr::{null, null_mut},
};
use windows_sys::{
    core::GUID,
    Win32::{
        Devices::DeviceAndDriverInstallation::*,
        Foundation::{GetLastError, INVALID_HANDLE_VALUE},
        NetworkManagement::IpHelper::*,
        System::{Registry::*, Services::*},
    },
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn short(buf: &[u16]) -> String {
    let len = buf.iter().position(|v| *v == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect()
}
fn reg(path: &str, name: &str) -> Value {
    let mut buf = [0u16; 512];
    let mut size = size_of_val(&buf) as u32;
    let mut kind = 0;
    let error = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide(path).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_DWORD,
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    match (error, kind) {
        (0, REG_DWORD) => json!(buf[0] as u32 | ((buf[1] as u32) << 16)),
        (0, REG_SZ) => json!(short(&buf)),
        _ => Value::Null,
    }
}
fn service() -> Value {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return json!({"OpenSCManagerW_error":GetLastError()});
        }
        let svc = OpenServiceW(scm, wide("WinDropService").as_ptr(), SERVICE_QUERY_STATUS);
        let mut s: SERVICE_STATUS = std::mem::zeroed();
        let result = if svc.is_null() {
            json!({"OpenServiceW_error":GetLastError()})
        } else if QueryServiceStatus(svc, &mut s) == 0 {
            json!({"QueryServiceStatus_error":GetLastError()})
        } else {
            json!({"dwCurrentState":s.dwCurrentState, "dwWin32ExitCode":s.dwWin32ExitCode,
                   "dwServiceSpecificExitCode":s.dwServiceSpecificExitCode, "dwCheckPoint":s.dwCheckPoint,
                   "dwWaitHint":s.dwWaitHint})
        };
        if !svc.is_null() {
            CloseServiceHandle(svc);
        }
        CloseServiceHandle(scm);
        result
    }
}

fn guid(g: GUID) -> String {
    let b = g.data4;
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g.data1, g.data2, g.data3, b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]
    )
}

fn interfaces() -> (Value, HashMap<String, u32>) {
    let mut map = HashMap::new();
    let mut table = null_mut();
    let err = unsafe { GetIfTable2(&mut table) };
    if err != 0 || table.is_null() {
        return (json!({"GetIfTable2_error":err}), map);
    }
    let mut rows = Vec::new();
    unsafe {
        // Table is a variable-length array owned by IP Helper until FreeMibTable.
        let count = (*table).NumEntries;
        let start = std::ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>();
        for i in 0..count {
            let r = &*start.add(i as usize);
            map.insert(guid(r.InterfaceGuid), r.InterfaceIndex);
            let tap = matches!(
                short(&r.Alias).to_ascii_lowercase().as_str(),
                "windrop" | "windrop-tap" | "windrop-tap-backup" | "awdl0"
            );
            rows.push(json!({"ifIndex":r.InterfaceIndex,"tap":tap,"filter":r.InterfaceAndOperStatusFlags._bitfield & 2 != 0,"Type":r.Type,"Mtu":r.Mtu,
                "OperStatus":r.OperStatus,"AdminStatus":r.AdminStatus,"MediaConnectState":r.MediaConnectState,
                "PhysicalMediumType":r.PhysicalMediumType,"ReceiveLinkSpeed":r.ReceiveLinkSpeed,
                "TransmitLinkSpeed":r.TransmitLinkSpeed,"InOctets":r.InOctets,"OutOctets":r.OutOctets,
                "InErrors":r.InErrors,"OutErrors":r.OutErrors,"InDiscards":r.InDiscards,"OutDiscards":r.OutDiscards}));
        }
        FreeMibTable(table.cast());
        (json!({"count":count,"rows":rows}), map)
    }
}

fn property(set: HDEVINFO, dev: &mut SP_DEVINFO_DATA, key: u32) -> Option<String> {
    let mut buf = [0u16; 1024];
    let ok = unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            set,
            dev,
            key,
            null_mut(),
            buf.as_mut_ptr().cast(),
            size_of_val(&buf) as u32,
            null_mut(),
        )
    };
    (ok != 0).then(|| short(&buf))
}

// Hardware model and revision only. Never use a device instance path.
pub(super) fn model_id(id: &str) -> Option<String> {
    let (bus, part) = id.split_once('\\')?;
    if !matches!(bus, "PCI" | "USB") {
        return None;
    }
    let mut out = Vec::new();
    for item in part.split('&') {
        let Some((key, hex)) = item.split_once('_') else {
            break;
        };
        if !matches!(
            (key, hex.len()),
            ("VEN" | "DEV" | "VID" | "PID" | "REV", 4) | ("SUBSYS", 8) | ("REV" | "MI", 2)
        ) || !hex.bytes().all(|b| b.is_ascii_hexdigit())
        {
            break;
        }
        out.push(item);
    }
    (out.len() >= 2).then(|| format!("{}\\{}", bus, out.join("&")))
}

// Physical USB radios only. Never include Bluetooth peers, instance IDs,
// friendly names, pairings or network interfaces in this list (#662).
fn bluetooth_model(id: &str) -> Option<String> {
    let model = model_id(id)?;
    (model.starts_with(r"USB\VID_") && model.split('&').nth(1)?.starts_with("PID_"))
        .then_some(model)
}

fn adapters(map: &HashMap<String, u32>) -> Value {
    let set = unsafe {
        SetupDiGetClassDevsW(null(), null(), null_mut(), DIGCF_PRESENT | DIGCF_ALLCLASSES)
    };
    if set == INVALID_HANDLE_VALUE as isize || set == 0 {
        return json!({"SetupDiGetClassDevsW_error":unsafe{GetLastError()}});
    }
    let mut rows = Vec::new();
    let mut bluetooth = Vec::new();
    let mut result = json!({});
    let mut dev: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
    dev.cbSize = size_of_val(&dev) as u32;
    for i in 0..u32::MAX {
        if unsafe { SetupDiEnumDeviceInfo(set, i, &mut dev) } == 0 {
            let code = unsafe { GetLastError() };
            if code != 259 {
                result["SetupDiEnumDeviceInfo_error"] = json!(code);
            }
            break;
        }
        let class = match guid(dev.ClassGuid).as_str() {
            "{4D36E972-E325-11CE-BFC1-08002BE10318}" => "Net",
            "{42C93386-3172-4834-9A73-D5DBE38443F8}" => "WinAwdlRadio",
            "{88BAE032-5A81-49F0-BC3D-A4FF138216D6}" => "USBDevice",
            "{E0CBF06C-CD8B-4647-BB8A-263B43F0F974}" => "Bluetooth",
            _ => continue,
        };
        let Some(id) = property(set, &mut dev, SPDRP_HARDWAREID)
            .and_then(|v| model_id(&v.to_ascii_uppercase()))
        else {
            continue;
        };
        // Match only the WinUSB bindings in driver/winusb/windrop_winusb.inf.
        if class == "USBDevice"
            && !matches!(
                id.split("&REV_").next(),
                Some(
                    r"USB\VID_0DB0&PID_991D"
                        | r"USB\VID_2357&PID_0150"
                        | r"USB\VID_0BDA&PID_C820&MI_02"
                        | r"USB\VID_0BDA&PID_C811"
                        | r"USB\VID_A69C&PID_88DE"
                )
            )
            && !(id.starts_with(r"USB\VID_0BDA&PID_C820&REV_") && id.ends_with("&MI_02"))
        {
            continue;
        }
        let mut status = 0;
        let mut problem = 0;
        let cr = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dev.DevInst, 0) };
        if class == "Bluetooth" {
            if let Some(model) = bluetooth_model(&id) {
                let mut bt = json!({"hardwareId":model, "CONFIGRET":cr});
                if cr == 0 {
                    bt["problem"] = json!(problem);
                    bt["DN_STARTED"] = json!(status & DN_STARTED != 0);
                }
                bluetooth.push(bt);
            }
            continue;
        }
        let mut row = json!({"class":class,"hardwareId":id,"DeviceDesc":property(set,&mut dev,SPDRP_DEVICEDESC),
            "Service":property(set,&mut dev,SPDRP_SERVICE),"CONFIGRET":cr});
        if cr == 0 {
            row["status"] = json!(status);
            row["problem"] = json!(problem);
            row["DN_STARTED"] = json!(status & DN_STARTED != 0);
        }
        if let Some(sub) = property(set, &mut dev, SPDRP_DRIVER) {
            let key = format!(r"SYSTEM\CurrentControlSet\Control\Class\{sub}");
            for field in [
                "DriverDesc",
                "DriverVersion",
                "DriverDate",
                "ProviderName",
                "InfPath",
                "InfSection",
            ] {
                let value = reg(&key, field);
                if field == "InfPath"
                    && value.as_str().is_some_and(|s| s.contains(['/', '\\', ':']))
                {
                    continue;
                }
                row[field] = value;
            }
            row["ifIndex"] = json!(reg(&key, "NetCfgInstanceId")
                .as_str()
                .and_then(|s| map.get(&s.to_ascii_uppercase())));
        }
        rows.push(row);
    }
    unsafe {
        SetupDiDestroyDeviceInfoList(set);
    }
    rows.sort_by_key(|d| (d["class"] == "Net", d["problem"] == 0));
    if rows.len() > 16 {
        result["omitted"] = json!(rows.len() - 16);
        rows.truncate(16);
    }
    bluetooth.sort_by_key(|d| d["problem"] == 0);
    bluetooth.truncate(8);
    result["bluetooth_usb"] = json!(bluetooth);
    result["rows"] = json!(rows);
    result
}

// Filter interfaces can precede physical cards. Join by GUID first and put
// matched devices ahead of virtual adapters before applying the output bound.
fn prioritize(rows: &mut Vec<Value>, devices: &Value) {
    let physical = devices["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d["ifIndex"].as_u64())
        .collect::<Vec<_>>();
    let faults = |r: &Value| {
        ["InErrors", "OutErrors", "InDiscards", "OutDiscards"]
            .iter()
            .any(|k| r[*k].as_u64().unwrap_or(0) > 0)
    };
    let important = |r: &Value| {
        physical.contains(&r["ifIndex"].as_u64().unwrap_or(0)) || r["tap"] == true || faults(r)
    };
    rows.retain(|r| {
        important(r)
            || (r["OperStatus"] != 6
                && (r["OperStatus"] == 1
                    || r["InOctets"].as_u64().unwrap_or(0) > 0
                    || r["OutOctets"].as_u64().unwrap_or(0) > 0))
    });
    rows.sort_by_key(|r| {
        let index = r["ifIndex"].as_u64().unwrap_or(0);
        (
            !physical.contains(&index),
            !important(r),
            r["OperStatus"] != 1,
            r["filter"] == true,
            r["Type"] != 71,
            index,
        )
    });
    // Coalesce only healthy filter layers with identical status and counters.
    let mut seen = std::collections::HashSet::new();
    rows.retain_mut(|r| {
        let keep = important(r);
        let index = r["ifIndex"].take();
        let obj = r.as_object_mut().unwrap();
        let filter = obj.remove("filter") == Some(json!(true));
        obj.remove("tap");
        let unique = seen.insert(r.to_string());
        r["ifIndex"] = index;
        keep || !filter || unique
    });
}

#[test]
fn bluetooth_diagnostics_exclude_peers_and_instance_paths() {
    assert_eq!(bluetooth_model(r"USB\VID_8087&PID_0029&REV_0001").as_deref(),
               Some(r"USB\VID_8087&PID_0029&REV_0001"));
    assert!(bluetooth_model(r"BTHENUM\DEV_001122334455").is_none());
    assert!(bluetooth_model(r"USB\VID_8087&PID_0029\SERIAL").is_none());
    assert!(bluetooth_model(r"PCI\VEN_8086&DEV_2723").is_none());
}

#[test]
fn drop_idle_keep_physical_tap_and_errors() {
    let mut rows = vec![
        json!({"ifIndex":1,"OperStatus":6}),
        json!({"ifIndex":2,"OperStatus":2}),
        json!({"ifIndex":3,"OperStatus":2,"tap":true}),
        json!({"ifIndex":4,"OperStatus":2,"InErrors":1}),
        json!({"ifIndex":5,"OperStatus":1}),
        json!({"ifIndex":6,"OperStatus":1,"filter":true}),
        json!({"ifIndex":7,"OperStatus":2,"OutOctets":100}),
        json!({"ifIndex":8,"OperStatus":2}),
    ];
    prioritize(&mut rows, &json!({"rows":[{"ifIndex":8}]}));
    assert_eq!(
        rows.iter()
            .map(|r| r["ifIndex"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [8, 3, 4, 5, 7]
    );
}
#[test]
fn retain_physical_interfaces_before_limits() {
    let mut rows = (1..=320)
        .map(|i| json!({"ifIndex":i,"OperStatus":1}))
        .collect::<Vec<_>>();
    prioritize(&mut rows, &json!({"rows":[{"ifIndex":318}]}));
    assert_eq!(rows[0]["ifIndex"], 318);
}

pub(super) fn capture() -> Value {
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let mut os = json!({"arch":std::env::consts::ARCH});
    for field in [
        "EditionID",
        "DisplayVersion",
        "CurrentMajorVersionNumber",
        "CurrentMinorVersionNumber",
        "CurrentBuildNumber",
        "UBR",
        "InstallationType",
    ] {
        os[field] = reg(key, field);
    }
    let (mut rows, ids) = interfaces();
    let devices = adapters(&ids);
    if let Some(all) = rows["rows"].as_array_mut() {
        let total = all.len();
        prioritize(all, &devices);
        all.truncate(256);
        let omitted = total - all.len();
        rows["omitted"] = json!(omitted);
    }
    let mut svc = service();
    svc["Start"] = reg(
        r"SYSTEM\CurrentControlSet\Services\WinDropService",
        "Start",
    );
    json!({"windows":os,"WinDropService":svc,"net_devices":devices,"interfaces":rows})
}

#[test]
fn excludes_instance_ids() {
    assert_eq!(
        model_id(r"PCI\VEN_8086&DEV_2725&SUBSYS_01234567&REV_01").as_deref(),
        Some(r"PCI\VEN_8086&DEV_2725&SUBSYS_01234567&REV_01")
    );
    assert_eq!(
        model_id(r"USB\VID_1234&PID_5678&SERIAL_NUMBER").as_deref(),
        Some(r"USB\VID_1234&PID_5678")
    );
    assert_eq!(model_id(r"USB\VID_1234&PID_5678\SERIAL"), None);
    assert_eq!(model_id(r"ROOT\PRIVATE"), None);
}
