# AI assistant · MCP

[v3.8.0 Preview](https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.8.0)

[简体中文](MCP) · English

![windrop AI Assistant · MCP Architecture: read-only observation and diagnosis, guarded A/B radio and buffer tuning, and automatic rollback with structured feedback reports](mcp-architecture.svg)

New installations include **AI assistant (MCP)** by default. Open the lightning bolt in windrop and copy the setup prompt into your AI client. Alternatively merge the JSON entry into its server list. For Codex, use the actual executable path from the page:

```toml
[mcp_servers.windrop]
command = 'C:\Program Files\windrop\windrop-mcp.exe'
args = ["--stdio"]
```

## Keyboard, screen readers and assisted controls

Keyboard navigation works without MCP. Use Tab or Shift+Tab, arrows on the navigation rail, Enter or Space to activate, and Escape to leave a menu or return home. Incoming requests focus Decline first.

Ask your assistant to list nearby phones and protocols, send the clipboard to a specific phone or locate a recent download. Start with `overview`.

- `devices_list` lists peers, groups, progress and offers. Select one device with `send_files`, `send_text`, `send_link` or `send_clipboard`. Archive folders as ZIP files before sending. Respond once with `receive_answer`. Use `transfer_cancel` or `transfer_retry` for outgoing transfers.
- Use `group_create` to associate protocol endpoints. Select an individual endpoint to send. `stage_files` adds files to Home. Use `wifi_list` and `wifi_saved` to inspect and connect saved networks.
- With the race plugin installed, use `race_status`, `race_protocol` and `race_action` to prepare a run. `race_result` submits a score by run ID. Profile sharing is a separate choice in the plugin.
- Use `history_query` for anonymous diagnostics. For names and paths use `history_list`, then `history_item` to locate, copy or remove a record. Removing a record keeps the files.
- `preferences_get` lists supported settings and defaults. Change one with `preference_set` or `preference_reset`. Read `adapter_options` before tuning; radio changes also require tuning permission.
- `store_list` and `plugins_list` show the catalog and installed plugins. Read the mounted page revision with `plugin_page` before using `plugin_control`. Refresh it after a page change.
- `account_login` starts local sign-in. Enter passwords and codes only in the local UI. Check releases with `update_status`.

From 3.8.2, MCP uses the switches without prompting on every call. In read-only mode, `overview` reports the device count. During an active **Allow changes** grant, local AI clients can read device names, clipboard text and history paths, transfer files and change settings. Revoking the grant or letting it expire restores read-only access. A `requested` result is not a receipt: check device progress and history after sending.

## Access

Access starts in read-only mode. Turning it off persists across restarts. Call `overview` to check the version, service and radio. **Allow changes** offers 30 minutes, 1 hour, this session or always. Always persists until revoked. Performance tuning requires a separate switch each session. Changes to access take effect immediately. Run setup again and uncheck the component to remove it.

## Troubleshooting

- Ask “Why can't my phone see my computer?” Use `diagnose` and `wiki_search`. Read the bundled Wiki offline through `windrop://wiki/slug`.
- `repair_discovery` requests a radio wake retry. Check discovery and perform a transfer. Use `set_speed_display` to toggle speed display and `undo` to restore its previous value.
- Use `history_query` to filter transfer history by date, direction and status. Use `log_query` for classified service and worker errors since MCP activation, filtered by source, category and an inclusive since_ms / until_ms range. Both accept limit and offset. MCP retains up to 8192 classified events from the last hour and clears them when disabled. The summary counts observations in the last ten minutes. Section 01 shows coverage, truncation and omitted groups. Section 10 shows the latest 32 groups by source, event, category, code and signal. First and last observations do not imply continuous failure. Use log_query for individual events.
- Retrieve a repository skill or agent using `workflow` or MCP Prompts: `fix-windrop`, `add-wifi-card`, `wifi-card-adapter`, `throughput`, `field-testing`, `report-regression`. In a checkout, clients with delegation support can hand off work to the adapter agent.

## Making themes

Ask for the style you want. With **Allow changes** on, the assistant applies the theme so you can see it, then keeps adjusting or goes back to the previous one.

`theme_list` and `theme_get` read themes, `theme_check` checks without saving, `theme_apply` saves and switches, and `theme_select` switches or goes back. The assistant can rewrite only themes made here, never ones you installed. See the [theme guide](Theme-Guide-en), which assistants read through `workflow` as `create-theme`.

## Measuring transfers

Tell the assistant which devices you have. Use `test_begin` and `test_results` on the same connection. Test one device pair at a time.

- **peer:** start on both computers. Transfer one sample in each direction, compare stages and byte counts and verify both SHA-256 hashes.
- **phone:** send a sample to the computer and back. Ask the user to open and verify it on the other device. Keep user confirmation separate from the local trace.

### Automating AirDrop receive tests

Use the read-only `test_events` tool on the existing local MCP connection. Before sending, call it with an empty cursor to mark the current position. Start only when `busy` is false.

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"test_events","arguments":{"cursor":""}}}
```

Parse `result.content[0].text` as JSON after checking `isError`. Pass the returned `cursor` unchanged on the next call. Drain immediately while `more` is true, otherwise poll about once per second. Each reader has its own cursor. This tool works independently of the 32-entry `test_results` window.

- Schema 1 returns up to 64 events in ascending `seq` order. Each event has `unix_ms`, `request` (a worker-local number) and `event`. Match the same request from `asked` (file and link counts, estimated `total`) through `accepted` and sampled `incoming` (`done`, `total` in bytes).
- Only the latest `incoming` sample per request is kept. Each update gets a fresh sequence number. Sequence numbers can skip. Check `gap` for missing records.
- `stored` confirms local storage. For uploads it includes `bytes`, `receive_ms` and `ack_sent` (the local response write succeeded). These can be null for inline data or an older worker. For positive durations, MB/s = bytes / (1000 × receive_ms). Verify the file hash and sender separately, even if the ACK was written. Never resend solely because the ACK failed.
- `declined`, `expired`, `left`, `cancelled`, `timeout` and `lost` end an unsuccessful request. An empty page or an idle desktop alone does not mean completion.
- The desktop keeps the latest 512 events in memory after the first call. If a reader falls behind, the worker or desktop restarts, MCP is disabled and re-enabled, or the desktop loses events, the next read reports `gap: true` and a null cursor. Treat that run as inconclusive. Start a fresh observation before the next transfer. The tool omits names, paths, peer identifiers and raw errors.

## Tuning

Save `profile_export`. Measure three or more baseline runs. Hold direction, device, distance and file size constant. From `overview`, choose one supported option (highThroughput, coexPlan, stationWifi6, fastUnlock or dataPlaneAccel). When idle, call `trial_start` with that key, current boolean baseline and lost_windows. Wait for radioTrial and radio readiness, then repeat the measurements. Compare median speeds with `compare_runs`. Repeat incomplete windows. End with `trial_stop` or let the service restore normal settings after 120 seconds. A 120-second cooldown follows. During a trial, choose Save in the assistant page to keep it. Use `channel_trial` for automatic channel selection (0), 6, 44 or 149.

Use `buffer_status` with a running protocol (airdrop, localsend, quickshare, mta, xiaomi, xiaomi-lyra or huaweishare) for current values, units, defaults and limits. Lyra sendLanes (1–32) and receiveLanes (1–8) are counts. Pass a 1 KiB precision patch to `buffer_trial`, for example `{"protocol":"airdrop","values":{"fileRead":384}}`. Start a new transfer and check the socket readback. The assistant page exports, imports and restores tuning profiles. Import checks the nekotune/1 format, SHA-256, hardware ID, supported options and bounds.

Install adapter experiments from the store or open a local `.nekoexp` file. Matching switches appear under Card & advanced → Experimental. Toggle a feature, review the linked settings and save. [Package structure](Experiments).

## Troubleshooting and reports

Start with `diagnose`. Match the incident to the protocol, direction, time and stage. Explain what happened, a likely cause and one check. Stop if resolved. Otherwise show the copyable `prepare_feedback` report in chat first.

The Markdown report contains Windows build and driver fields, service and protocol states, interface counters, radio and buffer settings, event timestamps, errors, measurements and audit entries. Keep the initial assessment separate. The assistant asks “Can you file or add to a GitHub Issue?” and waits for an explicit answer.

If you answer no, copy the report to the windrop QQ group **1137780084**. With write access, `save_report` saves a `.md` file under `%LOCALAPPDATA%\windrop\reports`. Press Win+R, paste the returned `notepad.exe` command and press Enter. In Notepad press Ctrl+A and Ctrl+C. Paste into the group, or drag the file into chat. Send the steps separately.

## Issues and PRs

After an explicit yes, suggest an existing thread, a bug report, a new adapter request or a tested fix PR. Draft a comment or a title and filled-in template, and provide the link.

Use `audit` to review the last 32 write requests. Start with `prepare_feedback` and use `pr_reference` to match the merge SHA and format the original author mention. Load `report-regression` and use the client's GitHub connection or gh. Search existing issues, collect reproduction steps, identify the introducing commit and mention the original PR author on confirmed regressions. Review the body, evidence and mentions before posting.

The local bridge uses stdio and Windows named pipes. Diagnostics include card model, protocols, stages and counters. Local paths, filenames, SSIDs and credentials stay out of these results. Cloud clients may send results to their model provider.
