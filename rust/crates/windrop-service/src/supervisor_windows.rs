// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::{
    known_networks::dpapi,
    process_runner::{self as runner, DaemonChild},
    station_dns::StationDns,
    storage, tap_mac, tap_net, wlan, wlan_backup, wlan_ipv4, wlan_wake,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
};
/// High enough that Wintun's default automatic metric (5) cannot hijack IPv4/IPv6
/// multicast routes and break Bonjour/mDNSResponder; AirDrop binds awdl0 explicitly.
const AWDL_METRIC: u32 = 9999;

fn probe_off_bus(cmd: std::process::Command) -> Result<bool> {
    let output = storage::run_output(cmd, 8)
        .map_err(|error| format!("radio recovery probe failed: {error}"))?;
    let diagnostics = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    // mtkradio prints this to stderr and exits 1 when it confirms the card is off-bus.
    if diagnostics.contains("the card stopped answering on PCIe") {
        Ok(true)
    } else if output.status.success()
        && diagnostics.contains("PROBE RECOVERY OK! MTK cleanup verified.") {
        Ok(false)
    } else if output.status.success() {
        Err(format!("radio recovery probe did not verify cleanup: {}", diagnostics.trim()))
    } else {
        Err(format!("radio recovery probe failed: {}: {}", output.status, diagnostics.trim()))
    }
}

fn awdl_metric_args(family: &str, name: &str) -> [String; 6] {
    [
        "interface".into(),
        family.into(),
        "set".into(),
        "interface".into(),
        name.into(),
        format!("metric={AWDL_METRIC}"),
    ]
}

fn set_awdl_metric(name: &str) -> std::result::Result<(), String> {
    let netsh = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
        .join(r"System32\netsh.exe");
    let mut errors = Vec::new();
    for family in ["ipv4", "ipv6"] {
        let mut cmd = std::process::Command::new(&netsh);
        cmd.args(awdl_metric_args(family, name));
        if let Err(e) = storage::run(cmd, 10) {
            errors.push(format!("{family}: {e}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}
#[derive(Default)]
struct Children {
    radio: Option<DaemonChild>,
    awdl: Option<DaemonChild>,
}
pub struct WindowsHardwareBackend {
    plugins: Vec<AdapterProfile>,
    data: PathBuf,
    root: PathBuf,
    dns: StationDns,
    children: Mutex<Children>,
    sender: mpsc::SyncSender<Output>,
    receiver: Mutex<mpsc::Receiver<Output>>,
    scanning: Arc<AtomicBool>,
    awdl_gen: Arc<AtomicU64>,
    initialized: AtomicBool,
    suspend_retained: AtomicBool,
}
fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Handle::current().block_on(f)
}
impl WindowsHardwareBackend {
    fn radio_stopped(children: &Children) -> bool {
        children.radio.as_ref().is_none_or(|radio| {
            matches!(block(radio.try_exit_status()), Ok(Some(_)))
        })
    }
    pub fn new(data: PathBuf, plugins: Vec<AdapterProfile>) -> Self {
        let (sender, receiver) = mpsc::sync_channel(4096);
        Self {
            plugins,
            data,
            root: std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .to_owned(),
            dns: Default::default(),
            children: Default::default(),
            sender,
            receiver: Mutex::new(receiver),
            scanning: Default::default(),
            awdl_gen: Default::default(),
            initialized: AtomicBool::new(false),
            suspend_retained: AtomicBool::new(false),
        }
    }
    fn spawn(
        &self,
        exe: &Path,
        args: Vec<String>,
        generation: u64,
        radio: bool,
    ) -> Result<DaemonChild> {
        let tx = self.sender.clone();
        let scan = self.scanning.clone();
        DaemonChild::spawn(exe, args, move |line| {
            if radio {
                let text = crate::control_parser::normalize_radio_line(&line);
                if text.starts_with('{') {
                    if let Ok(v) = serde_json::from_str::<Value>(text) {
                        if v["event"] == "scan" && v["state"].is_string() {
                            scan.store(v["state"] == "started", Ordering::Release)
                        }
                    }
                }
                if text.starts_with("event: scan-") {
                    scan.store(text.starts_with("event: scan-started"), Ordering::Release)
                }
            }
            let _ = tx.try_send(Output {
                generation,
                radio,
                line,
            });
        })
        .map_err(|e| format!("{}: {e}", exe.display()))
    }
    fn bind_key(c: &CardInfo) -> &str {
        &c.instance_id
    }
    fn bind(&self, c: &CardInfo, inf: &Path, proxy: bool) -> Result<()> {
        let key = Self::bind_key(c);
        if card::pending_bind(key).is_some() {
            return Err("driver bind pending".into());
        }
        let path = inf.to_str().ok_or("invalid INF")?;
        // Never use a hardware-wide update: a second identical NIC may be online.
        card::bind_instance(&c.instance_id, path, None).map_err(|e| e.to_string())?;
        for _ in 0..if proxy { 300 } else { 50 } {
            let observed = self.find(Some(&c.instance_id));
            if if proxy {
                observed.is_some_and(|o| o.started && card::taken_by_our_proxy(&o))
            } else {
                card::vendor_driver_started(observed.as_ref(), &c.instance_id, path)
            } {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100))
        }
        Err("driver did not start".into())
    }
    fn cleanup(&self) {
        let dir = self.data.join("run");
        if storage::check(&dir).is_ok() {
            let _ = fs::remove_file(dir.join("sta.conf"));
        }
    }
}
impl HardwareBackend for WindowsHardwareBackend {
    fn bind_pending(&self, c: &CardInfo) -> bool {
        card::pending_bind(Self::bind_key(c)).is_some()
    }
    fn background(&self, job: Box<dyn FnOnce() + Send>) -> Option<std::thread::JoinHandle<()>> {
        Some(std::thread::spawn(job))
    }
    fn repair_awdl_ipv6(&self) -> crate::awdl_ipv6::Ipv6 {
        crate::awdl_ipv6::repair()
    }
    fn still_off_bus(&self, c: &CardInfo) -> Result<bool> {
        if c.profile.chip != crate::card_catalog::ChipKind::Mt792x {
            return Err("this radio has no supported recovery probe".into());
        }
        let mut cmd = std::process::Command::new(
            self.root
                .join("radio")
                .join(radio_backends::chip_exe_name(c.profile.chip)),
        );
        // --probe keeps older binaries from entering normal bring-up if they do
        // not know --verify-cleanup; the success marker above then fails closed.
        cmd.args(["--probe", "--verify-cleanup"]);
        probe_off_bus(cmd)
    }
    fn initialize(&self) -> Result<()> {
        storage::secure_dir(&self.data).map_err(|e| e.to_string())?;
        self.initialized.store(true, Ordering::Release);
        self.cleanup();
        Ok(())
    }
    fn known(&self) -> KnownNetworks {
        KnownNetworks::load(&self.data, dpapi)
    }
    fn persist(&self, c: &ServiceConfig) -> Result<()> {
        if !self.initialized.load(Ordering::Acquire) {
            return Err("service settings storage is not initialized".into());
        }
        // Keep the Windows service's PascalCase property names, including the OnDemand acronym.
        fn upper(v: &mut Value) {
            if let Some(o) = v.as_object_mut() {
                for (mut k, v) in std::mem::take(o) {
                    if k == "quickReleaseOndemand" {
                        k = "quickReleaseOnDemand".into()
                    }
                    if let Some(ch) = k.get_mut(..1) {
                        ch.make_ascii_uppercase()
                    }
                    o.insert(k, v);
                }
            }
        }
        let mut v = json!(c);
        if let Some(m) = v["unsupportedNetworks"].as_object_mut() {
            for item in m.values_mut() {
                upper(item)
            }
        }
        upper(&mut v);
        v["Mode"] = json!(format!("{:?}", c.mode));
        let bytes = serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?;
        storage::atomic(
            &self.data.join("service.json"),
            &bytes,
        ).map_err(|e| e.to_string())
    }
    fn find(&self, id: Option<&str>) -> Option<CardInfo> {
        card::find_with_plugins(id, &self.plugins)
    }
    fn candidates(&self) -> Vec<CardCandidate> {
        card::candidates()
    }
    fn manual(&self, hw: &str, model: &str) {
        card::set_manual_selection(hw, model)
    }
    fn native_private(&self, id: Uuid, net: &WlanNetwork) -> bool {
        use crate::network_category::{profile, Category};
        profile(id, None) == Category::Private && wlan::current(false, Some(id))
            .is_some_and(|current| current.ssid == net.ssid && current.bssid == net.bssid
                && current.security == net.security && !current.open)
    }
    fn tap_category(&self, id: Uuid, private: bool) -> crate::network_category::Category {
        use crate::network_category::{profile, Category};
        let Some(tap) = tap_net::station_tap_find(Some(id)) else { return Category::Unavailable };
        // Never promote a station waiting for DHCP or lacking a gateway.
        let ready = tap.pair().is_some();
        let result = profile(id, Some(private && ready));
        if private && !ready { Category::Unavailable } else { result }
    }
    fn native(&self, c: &CardInfo) -> Native {
        let id = c.network_interface_id;
        let (current, current_denied) = id.map_or((None, false), |i| {
            for _ in 0..12 {
                if !wlan::is_connecting(Some(i)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(250))
            }
            wlan::current_with_access(true, Some(i))
        });
        Native {
            current,
            current_denied,
            saved: id.map(wlan::saved_profiles).unwrap_or_default(),
            mac: id.and_then(tap_mac::windows_wifi_mac),
            radio: id.and_then(wlan::software_radio_enabled),
        }
    }
    fn wired(&self) -> bool {
        wlan::wired_up()
    }
    fn backup(&self, c: &CardInfo) -> Result<()> {
        if let Some(id) = c.network_interface_id {
            if wlan::interfaces().iter().any(|i| i.0 == id) {
                wlan_backup::restore(&self.data, id, &c.instance_id, None, &|| false)
                    .map_err(|e| e.to_string())?;
                wlan_backup::save(&self.data, id, &c.instance_id).map_err(|e| e.to_string())?;
                wlan_ipv4::save(&self.data, id).map_err(|e| e.to_string())?;
            }
        }
        wlan_wake::save(&self.data, &c.instance_id, &wlan_wake::Cim);
        Ok(())
    }
    fn bind_proxy(&self, c: &CardInfo) -> Result<()> {
        let name = &c.profile.proxy_inf_name;
        if name.is_empty() {
            return Ok(());
        }
        if Path::new(name).file_name() != Some(std::ffi::OsStr::new(name)) {
            return Err("invalid proxy INF".into());
        }
        crate::recovery::prepare(&self.data, c).map_err(|e| format!("Wi-Fi snapshot: {e}"))?;
        self.bind(c, &self.root.join("driver").join(name), true)
    }
    fn bind_vendor(&self, c: &CardInfo, inf: &str) -> Result<()> {
        let root =
            PathBuf::from(std::env::var_os("SystemRoot").ok_or("missing SystemRoot")?).join("INF");
        let mut p = crate::recovery::vendor_for(&self.data, c).unwrap_or_else(|| PathBuf::from(inf));
        if !p.is_file() {
            p = card::find_vendor_inf_in_store(&c.profile).into()
        }
        if !p.parent().is_some_and(|d| {
            d.to_string_lossy()
                .eq_ignore_ascii_case(&root.to_string_lossy())
        }) || !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("inf"))
            || storage::check(&p).is_err()
        {
            return Err("no safe Windows vendor INF".into());
        }
        let raw = fs::read(&p).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&raw)
            .replace('\0', "")
            .to_ascii_lowercase();
        if text.contains(&c.profile.proxy_inf_stem().to_ascii_lowercase()) {
            return Err("refusing proxy as vendor INF".into());
        }
        self.bind(c, &p, false)
    }
    fn vendor_running(&self, c: &CardInfo) -> bool {
        for _ in 0..50 {
            if self
                .find(Some(&c.instance_id))
                .is_some_and(|o| {
                    o.instance_id.eq_ignore_ascii_case(&c.instance_id)
                        && o.started && o.problem == 0 && !card::bound_to_our_proxy(&o)
                })
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100))
        }
        false
    }
    fn restart(&self, c: &CardInfo) -> bool {
        card::pending_bind(Self::bind_key(c)).is_none()
            && card::restart(&c.instance_id).unwrap_or(false)
    }
    fn restore(
        &self,
        c: &CardInfo,
        p: &str,
        r: Option<bool>,
        reconnect: bool,
        cancel: &dyn Fn() -> bool,
    ) -> bool {
        let cfg = ServiceConfig::load(&self.data.join("service.json"));
        let mac = if cfg.hardware_mac_card.eq_ignore_ascii_case(&c.instance_id) {
            cfg.hardware_mac.as_str()
        } else {
            ""
        };
        let ok = wlan_backup::restore_and_connect(&self.data, &c.instance_id, p, mac, r, reconnect, cancel);
        if ok && !cancel() {
            crate::recovery::complete(&self.data, &c.instance_id);
        }
        ok
    }
    fn sync_wake(&self, c: &CardInfo, cancel: &dyn Fn() -> bool) {
        wlan_wake::sync(&self.data, &c.instance_id, &wlan_wake::Cim, cancel)
    }
    fn tap(&self) -> Option<Adapter> {
        // Right after boot the service can be ahead of Windows listing the adapter (#789).
        let booting = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } < 300_000;
        for attempt in 0..if booting { 20 } else { 1 } {
            if let Some(a) = tap_net::station_tap_find(None) {
                if attempt > 0 {
                    tracing::info!("the TAP adapter appeared after {} ms", attempt * 500);
                }
                return Some(a);
            }
            if booting {
                std::thread::sleep(Duration::from_millis(500))
            }
        }
        tracing::warn!("no usable TAP adapter; {}", tap_net::station_tap_missing());
        None
    }
    fn station(
        &self,
        t: &Adapter,
        n: &WlanNetwork,
        c: &ServiceConfig,
        instance: &str,
    ) -> Result<String> {
        let m = tap_mac::station_mac(
            &tap_mac::StationMacConfig {
                keep_windows_mac: c.keep_windows_mac,
                windows_mac: c.windows_mac.clone(),
                windows_mac_card: c.windows_mac_card.clone(),
                hardware_mac: c.hardware_mac.clone(),
                hardware_mac_card: c.hardware_mac_card.clone(),
            },
            Some(instance),
        )
        .unwrap_or_default();
        let p = wlan::write_sta_config(
            &self.data,
            n,
            &t.radio_id,
            c.data_plane_accel,
            c.station_wifi6,
            &m,
        )
        .map_err(|e| e.to_string())?;
        wlan_ipv4::apply_to_station(&self.data, t.id);
        Ok(p.to_string_lossy().into_owned())
    }
    fn release(&self, id: Uuid) -> Result<()> {
        tap_net::release_tap_net(id)
    }
    fn has_gateway(&self, id: Uuid) -> bool {
        tap_net::station_tap_has_ipv4_gateway(id)
    }
    fn captive_portal(&self, id: Uuid) -> bool {
        crate::network_category::captive_portal(id)
    }
    fn ping(&self, id: Uuid) -> Gateway {
        let Some((src, dst)) = tap_net::station_tap_find(Some(id)).and_then(|a| a.pair()) else {
            return Gateway::Missing;
        };
        if crate::icmp::ping(src, dst, 1000) {
            Gateway::Alive(dst)
        } else {
            Gateway::Silent(dst)
        }
    }
    fn dns(&self, id: Uuid, joined: Instant) {
        if let Some(a) = tap_net::station_tap_find(Some(id)) {
            if let Some((src, _)) = a.pair() {
                self.dns.check(&self.data, id, a.name, src, joined)
            }
        }
    }
    fn radio(&self, l: RadioLaunch, g: u64) -> Result<()> {
        let exe = l
            .exe_path
            .map(PathBuf::from)
            .unwrap_or_else(|| self.root.join("radio").join(l.exe_name));
        self.scanning.store(false, Ordering::Release);
        let mut children = self.children.lock().unwrap_or_else(|e| e.into_inner());
        if self.suspend_retained.load(Ordering::Acquire) {
            return Err("radio start was cancelled for suspend".into());
        }
        children.radio = Some(self.spawn(&exe, l.args, g, true)?);
        Ok(())
    }
    fn ensure_firmware(&self, c: &CardInfo) -> Result<()> {
        use crate::card_catalog::ChipKind;
        if matches!(
            c.profile.chip,
            ChipKind::Rtl8852 | ChipKind::Rtl8821 | ChipKind::Rtl8852Usb | ChipKind::Plugin
        ) {
            return Ok(());
        }
        let dev_spec = if let Some(fam) = c.profile.radio_family.as_deref().filter(|s| !s.is_empty()) {
            fam.to_string()
        } else {
            format!("{}:{}", c.profile.vendor_id, c.profile.device_id)
        };
        let fw_dir = self.root.join("radio").join("firmware");
        let engine = self.root.join("windrop-engine.exe");
        let cli = self.root.join("windrop-cli.exe");
        let (program, prefix): (PathBuf, &[&str]) = if engine.is_file() {
            (engine, &["cli", "fetch-firmware"])
        } else if cli.is_file() {
            (cli, &["fetch-firmware"])
        } else {
            return Ok(());
        };
        let mut cmd = std::process::Command::new(&program);
        cmd.args(prefix)
            .args(["--device", &dev_spec, "--dest"])
            .arg(&fw_dir);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let out = cmd
            .output()
            .map_err(|e| format!("failed to launch firmware fetcher {}: {e}", program.display()))?;
        if out.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if err.is_empty() {
                format!("firmware download for {dev_spec} exited with {}", out.status)
            } else {
                err
            })
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn awdl(&self, ch: i32, he: bool, single: bool, stable: bool, no_rotation: bool, no_ldpc: bool, g: u64) -> Result<()> {
        let exe = self.root.join("awdl/awdld.exe");
        let mut args = vec!["-c".into(), ch.to_string()];
        if he && runner::probe_awdld_high_throughput(&exe) {
            args.extend(["-H".into(), "-M".into(), "1500".into()])
        }
        if single {
            args.extend(["-s".into(), "1".into()])
        }
        if stable && runner::probe_awdld_fixed_address(&exe) {
            args.extend(["-a".into(), runner::stable_awdl_mac().into()])
        }
        if no_rotation && runner::probe_awdld_no_rotation(&exe) {
            args.push("-R".into());
        }
        if no_ldpc && runner::probe_awdld_no_ldpc(&exe) {
            args.push("-L".into());
        }
        self.children.lock().unwrap_or_else(|e| e.into_inner()).awdl = Some(self.spawn(&exe, args, g, false)?);
        let token = self.awdl_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let awdl_gen = self.awdl_gen.clone();
        let tx = self.sender.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            std::thread::sleep(Duration::from_millis(300));
            let mut attempts = 0u32;
            while awdl_gen.load(Ordering::Acquire) == token {
                if let Some(name) = tap_net::awdl_adapter_name() {
                    attempts += 1;
                    let final_attempt = attempts >= 5 || started.elapsed() >= Duration::from_secs(30);
                    match set_awdl_metric(&name) {
                        Ok(()) => return,
                        Err(why) if final_attempt => {
                            if awdl_gen.load(Ordering::Acquire) == token {
                                let _ = tx.try_send(Output {
                                    generation: g,
                                    radio: false,
                                    line: format!("could not set {name} metric={AWDL_METRIC}: {why}"),
                                });
                            }
                            return;
                        }
                        Err(_) => {}
                    }
                } else if started.elapsed() >= Duration::from_secs(30) {
                    if awdl_gen.load(Ordering::Acquire) == token {
                        let _ = tx.try_send(Output {
                            generation: g,
                            radio: false,
                            line: "could not find awdl0 adapter to set metric".into(),
                        });
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        Ok(())
    }
    fn stop(&self, t: ChipTraits, only: bool) -> bool {
        self.awdl_gen.fetch_add(1, Ordering::AcqRel);
        let mut children = self.children.lock().unwrap_or_else(|e| e.into_inner());
        if self.suspend_retained.load(Ordering::Acquire) {
            // Retention protects a live DMA allocation. A dead or absent process
            // cannot be killed; ordinary stop still reports a failed exit and
            // drains its diagnostics without clearing the card recovery hold.
            if !Self::radio_stopped(&children) { return false; }
            self.suspend_retained.store(false, Ordering::Release);
        }
        let awdl = children.awdl.take();
        let radio = if only { None } else { children.radio.take() };
        drop(children);
        if radio.is_some() && t.finish_scan_before_stop {
            let start = Instant::now();
            while self.scanning.load(Ordering::Acquire) && start.elapsed().as_secs() < 15 {
                std::thread::sleep(Duration::from_millis(100))
            }
        }
        use radio_backends::RadioStop::*;
        let radio_stop = match t.stop {
            QuitCheckExit => runner::RadioStop::QuitCheckExit,
            Quit => runner::RadioStop::Quit,
            ExitsOnPipeClose => runner::RadioStop::ExitsOnPipeClose,
            Kill => runner::RadioStop::Kill,
        };
        let ok = block(runner::kill_daemons(
            radio.as_ref(),
            awdl.as_ref(),
            runner::KillDaemonsOptions {
                radio_stop,
                finish_scan_before_stop: t.finish_scan_before_stop,
                timeout_override: None,
            },
        ));
        if !only {
            self.cleanup()
        }
        ok
    }
    fn suspend(&self, _: ChipTraits, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut children = match self.children.try_lock() {
            Ok(children) => children,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                self.retain_radio();
                return false;
            }
        };
        if self.suspend_retained.load(Ordering::Acquire) && !Self::radio_stopped(&children) {
            return false;
        }
        self.suspend_retained.store(true, Ordering::Release);
        let clean = children.radio.as_ref().is_none_or(|radio| {
            block(radio.suspend(deadline.saturating_duration_since(Instant::now())))
        });
        if clean {
            self.suspend_retained.store(false, Ordering::Release);
            children.radio.take();
            self.awdl_gen.fetch_add(1, Ordering::AcqRel);
            if let Some(awdl) = children.awdl.as_ref() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let stopped = block(async {
                    tokio::time::timeout(remaining,
                        awdl.stop_gracefully(runner::RadioStop::Kill, Duration::ZERO)).await
                }).is_ok();
                // DMA is already clean. Keep an unfinished pipe client for the
                // serialized resume/stop rather than exceeding the callback budget.
                if stopped { children.awdl.take(); }
            }
            self.cleanup();
        }
        else if Self::radio_stopped(&children) {
            self.suspend_retained.store(false, Ordering::Release);
        }
        clean
    }
    fn retain_radio(&self) {
        self.suspend_retained.store(true, Ordering::Release);
    }
    fn command(&self, line: &str) {
        if self.suspend_retained.load(Ordering::Acquire) { return; }
        if let Some(r) = &self.children.lock().unwrap_or_else(|e| e.into_inner()).radio {
            let _ = block(async {
                tokio::time::timeout(Duration::from_secs(2), r.send_stdin_line(line)).await
            });
        }
    }
    fn alive(&self, radio: bool) -> bool {
        let c = self.children.lock().unwrap_or_else(|e| e.into_inner());
        let child = if radio { &c.radio } else { &c.awdl };
        child
            .as_ref()
            .is_some_and(|p| matches!(block(p.try_exit_status()), Ok(None)))
    }
    fn radio_present(&self) -> Option<bool> {
        match self.children.try_lock() {
            Ok(children) => Some(children.radio.is_some()),
            Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner().radio.is_some()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }
    fn output(&self) -> Vec<Output> {
        self.receiver
            .lock()
            .unwrap()
            .try_iter()
            .take(4096)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn absent_radio_releases_retention_before_a_new_suspend_cycle() {
        tokio::task::spawn_blocking(|| {
            let dir = tempfile::tempdir().unwrap();
            let backend = WindowsHardwareBackend::new(dir.path().to_owned(), Vec::new());
            let traits = chip_traits(crate::card_catalog::ChipKind::Mt792x);
            backend.retain_radio();
            assert!(backend.stop(traits, false));
            assert!(!backend.suspend_retained.load(Ordering::Acquire));
            backend.retain_radio();
            assert!(backend.suspend(traits, SUSPEND_BUDGET));
            assert!(!backend.suspend_retained.load(Ordering::Acquire));
            let script = dir.path().join("clean-radio.cmd");
            fs::write(&script, "@echo off\r\nset /p command=\r\nexit /b 0\r\n").unwrap();
            let profile = builtin_profiles().into_iter()
                .find(|p| p.chip == crate::card_catalog::ChipKind::Mt792x).unwrap();
            let mut launch = radio_backends::build_radio_launch(&RadioStart::new(profile, 6));
            launch.exe_path = Some(r"C:\Windows\System32\cmd.exe".into());
            launch.args = vec!["/d".into(), "/c".into(), script.to_str().unwrap().into()];
            backend.retain_radio();
            assert!(backend.radio(launch.clone(), 1).is_err(), "suspend cancels a late process spawn");
            assert!(backend.stop(traits, false));
            backend.radio(launch, 1).unwrap();
            assert!(backend.suspend(traits, SUSPEND_BUDGET));
            assert!(backend.suspend(traits, SUSPEND_BUDGET));
            assert!(!backend.suspend_retained.load(Ordering::Acquire));
        }).await.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn failed_exit_releases_retention_but_keeps_its_fault_diagnostics() {
        tokio::task::spawn_blocking(|| {
            let dir = tempfile::tempdir().unwrap();
            let backend = WindowsHardwareBackend::new(dir.path().to_owned(), Vec::new());
            let cmd = Path::new(r"C:\Windows\System32\cmd.exe");
            let traits = chip_traits(crate::card_catalog::ChipKind::Mt792x);
            for suspend in [false, true] {
                let child = backend.spawn(cmd,
                    vec!["/d".into(), "/c".into(), "echo shutdown: DMA stop could not be verified 1>&2 & exit /b 7".into()],
                    7, true).unwrap();
                assert!(!block(child.wait()).unwrap().success());
                backend.children.lock().unwrap().radio = Some(child);
                backend.retain_radio();
                assert!(!if suspend { backend.suspend(traits, SUSPEND_BUDGET) } else { backend.stop(traits, false) });
                assert!(!backend.suspend_retained.load(Ordering::Acquire));
                assert!(backend.output().iter().any(|line| line.generation == 7
                    && line.line.contains("DMA stop could not be verified")));
                // A dead process cannot indefinitely veto future stop/return;
                // the supervisor's separate persisted cleanup hold still applies.
                assert_eq!(backend.stop(traits, false), !suspend);
                assert!(backend.stop(traits, false));
            }
        }).await.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn failed_suspend_retains_radio_and_awdl_across_both_stop_paths() {
        tokio::task::spawn_blocking(|| {
            let backend = WindowsHardwareBackend::new(std::env::temp_dir(), Vec::new());
            let ping = Path::new(r"C:\Windows\System32\PING.EXE");
            {
                let mut children = backend.children.lock().unwrap();
                children.radio = Some(DaemonChild::spawn(ping, ["-n", "30", "127.0.0.1"], |_| {}).unwrap());
                children.awdl = Some(DaemonChild::spawn(ping, ["-n", "30", "127.0.0.1"], |_| {}).unwrap());
            }
            let traits = chip_traits(crate::card_catalog::ChipKind::Mt792x);
            assert!(!backend.suspend(traits, SUSPEND_BUDGET));
            assert!(!backend.stop(traits, false));
            assert!(!backend.stop(traits, true));
            assert!(backend.alive(true) && backend.alive(false));
            // Explicit teardown of our dummy children, never a real radio.
            let mut children = backend.children.lock().unwrap();
            for child in [children.radio.take(), children.awdl.take()].into_iter().flatten() {
                let _ = block(child.stop_gracefully(runner::RadioStop::Kill, Duration::ZERO));
            }
        }).await.unwrap();
    }

    fn probe_command(script: &str) -> std::process::Command {
        let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let mut cmd = std::process::Command::new(shell);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        cmd
    }

    #[test]
    fn nonzero_probe_preserves_off_bus_stderr() {
        let cmd = probe_command("[Console]::Error.WriteLine('PROBE FAILED: the card stopped answering on PCIe (every register reads 0xffffffff)'); exit 1");
        assert_eq!(probe_off_bus(cmd), Ok(true));
    }

    #[test]
    fn failed_probe_preserves_the_regproxy_error() {
        let cmd = probe_command("[Console]::Error.WriteLine('PROBE FAILED: regproxy unavailable'); exit 1");
        let error = probe_off_bus(cmd).unwrap_err();
        assert!(error.contains("regproxy unavailable"), "probe diagnostic lost: {error}");
    }

    #[test]
    fn successful_probe_is_healthy_with_stderr_output() {
        let cmd = probe_command("[Console]::Error.WriteLine('PROBE RECOVERY OK! MTK cleanup verified.'); exit 0");
        assert_eq!(probe_off_bus(cmd), Ok(false));
    }

    #[test]
    fn successful_legacy_probe_does_not_verify_cleanup() {
        let cmd = probe_command("[Console]::Error.WriteLine('PROBE OK! MTK chip ready for bring-up.'); exit 0");
        assert!(probe_off_bus(cmd).is_err(), "register access alone must not release the recovery hold");
    }

    #[test]
    fn failed_cleanup_probe_cannot_release_hold_with_a_success_marker() {
        let cmd = probe_command("[Console]::Error.WriteLine('PROBE RECOVERY OK! MTK cleanup verified.'); exit 1");
        assert!(probe_off_bus(cmd).is_err());
    }

    #[test]
    fn captured_probe_keeps_a_bounded_timeout() {
        let cmd = probe_command("Start-Sleep -Seconds 5");
        let error = storage::run_output(cmd, 1).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    }

    #[test]
    fn legacy_command_runner_preserves_stdout_and_exit_errors() {
        let cmd = probe_command("[Console]::Out.Write('result'); [Console]::Error.Write('diagnostic'); exit 0");
        assert_eq!(storage::run(cmd, 8).unwrap(), "result");
        let cmd = probe_command("[Console]::Error.Write('diagnostic'); exit 1");
        let error = storage::run(cmd, 8).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Other);
        assert!(error.to_string().contains("exit code: 1"));
    }

    #[test]
    fn missing_recovery_probe_returns_an_error_without_touching_hardware() {
        let temp = tempfile::tempdir().unwrap();
        let mut hw = WindowsHardwareBackend::new(temp.path().to_owned(), vec![]);
        hw.root = temp.path().to_owned();
        let profile = builtin_profiles().into_iter()
            .find(|p| p.chip == crate::card_catalog::ChipKind::Mt792x).unwrap();
        let card = CardInfo {
            instance_id: "PCI\\mock".into(),
            hardware_id: profile.hardware_id(),
            service: profile.proxy_service.clone(),
            inf_path: "proxy.inf".into(),
            provider: profile.proxy_provider.clone(),
            profile,
            problem: 0,
            network_interface_id: None,
            started: true,
        };
        let error = hw.still_off_bus(&card).unwrap_err();
        assert!(error.contains("radio recovery probe failed"));
    }

    #[test]
    fn awdl_metric_args_format_ipv4_and_ipv6() {
        assert_eq!(
            awdl_metric_args("ipv4", "awdl0"),
            ["interface", "ipv4", "set", "interface", "awdl0", "metric=9999"]
        );
        assert_eq!(
            awdl_metric_args("ipv6", "awdl0"),
            ["interface", "ipv6", "set", "interface", "awdl0", "metric=9999"]
        );
    }
}
