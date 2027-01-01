# Diagnostics and feedback

[简体中文](Diagnostics-and-Feedback) · English

windrop supports many cards the developers don't own, so **logs are the only way to fix problems**. Please always attach a diagnostic report to an issue; without one, problems are usually very hard to pin down.

## Step 1: make a diagnostic report

Use any of these:

- Click the bottom-left **`ⓘ` icon (About & updates)** in the main window → **Generate diagnostic report…** (uses the same save flow as the tray; click **Collect logs** next to it if you want the installed tool to gather the full runtime logs)
- Right-click the tray icon → **Diagnostic report…**
- Start menu → **windrop - diagnostic report**

Windows asks for administrator rights; click Yes (logs and driver state are readable only by administrators).

When it finishes, **two files appear on your Desktop** and the report opens in Notepad:

| File | Contents | What to do with it |
|---|---|---|
| `windrop-report-<time>.md` | Summary: windrop and Windows versions, card and driver, a step-by-step check of the last radio start, status of the AirDrop worker inside the unified `windrop-engine.exe` process, network and Bluetooth details, a timeline of device discovery, key log lines (since `v3.3.6`, stale logs from earlier runs are flagged separately from the current session, [#545](https://github.com/AybarsBarut/Archura-Windrop/issues/545)) | **Already on your clipboard: paste it into the issue** |
| `windrop-logs-<time>.txt` | The full logs | **Drag it into the issue as an attachment** |

### Privacy in the report

Wi-Fi names (SSIDs), MAC addresses, private IP addresses, your user name and computer name are replaced locally with placeholders like `<SSID-1>` and `<MAC-2>`. The report is generated on your PC and windrop **never uploads anything automatically**. **Look it over yourself before posting.**

### windrop isn't installed, or it's a very old version

Download [`installer/report.ps1`](https://github.com/AybarsBarut/Archura-Windrop/blob/main/installer/report.ps1) and run it from a command prompt:

```
powershell -ExecutionPolicy Bypass -File report.ps1
```

It also works without windrop installed, to see your card model and whether it's supported.

## Step 2: open an issue

1. Go to <https://github.com/AybarsBarut/Archura-Windrop/issues> and **search first** for the same problem. If it's there, add your report to that issue.
2. Otherwise click **New issue → 问题反馈 / Bug report** and fill in the template:
   - **Version**: shown in bottom-left `ⓘ` → **About & updates** (which also has direct links to Issues, GitHub Wiki, and the QQ group);
   - **Wi-Fi card**: pick from the list, or "其他 / other";
   - **What happened**: what you did, what message you saw, what you expected. Be specific, e.g. "Concurrent mode, router on 5 GHz, iPhone 15 on iOS 18; iPhone → PC works, PC → iPhone stalls at 30%";
   - **Diagnostic report**: paste the report from the clipboard, then drag in `windrop-logs-*.txt`.
3. Make the report right after the problem happens, so the logs contain that moment.

## Other logs that can help

| Situation | How to get it |
|---|---|
| Transfers are unexpectedly slow (timing breakdown) | `%LOCALAPPDATA%\windrop\airdrop-speed.log` (records upload and peer-confirmation timings, plus redacted receive (RX) phase timings and throughput since `v3.3.1` — receive, finalize, response; no filenames, URLs, or device names are written) |
| Apple ID sign-in fails | Settings → Accounts → **Export sign-in log…** (redacted) |
| An OPPO / OnePlus / realme phone isn't found (OPPO Share) | Settings → Sharing & relay → **Scan & export BLE diagnostics…** (redacted) |
| One-click restore failed | `C:\ProgramData\windrop\restore.log` |
| Installation failed | `C:\ProgramData\windrop\install.log` |

Normally the diagnostic report already includes the service, radio, unified transfer engine (`windrop-engine.exe`, including Bluetooth advertise/pause/resume events and third-party plugin host logs), install and restore logs, so you don't need to hunt for them. Since v3.1.7, errors such as port conflicts also name the protocol that failed instead of attributing everything to AirDrop ([#481](https://github.com/AybarsBarut/Archura-Windrop/issues/481), [#489](https://github.com/AybarsBarut/Archura-Windrop/issues/489)); since v3.3.6, the diagnostic script recognizes the AirDrop worker inside the unified `windrop-engine.exe` process and flags stale logs from prior runs ([#545](https://github.com/AybarsBarut/Archura-Windrop/issues/545)).

## What these two log lines mean

Two lines in the service log exist for diagnosis; when a report shows them, here is what they say:

| Line | Meaning |
|---|---|
| `ports: Windows IPv6 TCP exclusions cover N of 27 AirDrop receiver ports, including …` | Windows (Hyper-V / WinNAT / Docker and friends) holds port ranges the AirDrop receiver needs, so binding them fails with `WinError 10013`. If a report shows this line and receiving fails, follow "The log shows `WinError 10013`" in the [FAQ](FAQ-and-Troubleshooting-en). If not all 27 ports are covered, the engine picks a free one by itself and there's nothing to do. |
| `station: TX Block Ack on TID 0 timed out; sending unaggregated (the access point sent N request(s) and M answer(s); we sent K action frame(s))` | The counters from a failed A-MPDU negotiation, which tell who is at fault: **N** requests the access point sent us, **M** answers it gave to ours, **K** action frames we actually sent. M staying 0 means the access point never answered; K far below the request count means our frames never left ([#88](https://github.com/AybarsBarut/Archura-Windrop/issues/88)). |

Neither line in a report means neither problem happened.

## About "please support my card"

Each chip needs its own driver port, and the developers can only port cards they have. Please use the [new card template](https://github.com/AybarsBarut/Archura-Windrop/issues/new?template=new_card.yml); the developers explain which route could work, and close the issue for now if nobody takes it on. PRs from people who own the card are very welcome: see [Supported cards](Supported-Cards-en).

## Community

- User QQ group: **1137780084** (discussion and real-hardware test reports)
