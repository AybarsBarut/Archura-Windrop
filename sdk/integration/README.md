# Send with windrop · Windows SDK v1

[简体中文](README.zh-CN.md) · [Preview installer](https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.9.3) · [Runnable Rust example](../../rust/crates/windrop-sdk/examples/share.rs) · [C header](windrop_sdk.h)

Add **Send to device** next to a completed download. Your app owns the button and can own the picker. The installed windrop desktop app handles discovery, protocols and transfer. No AI assistant, MCP server, browser service or plugin installation is required.

## Choose the UI

- **Native picker:** on a user click, call `Client::discover()?.open_picker(&[path])?`. This starts `windrop.exe` with absolute paths as separate arguments (no shell, no `--send`). No connection grant needed. Launch is **not** delivery confirmation.
- **In-app picker:** run windrop v3.9.3 or later and your own backend as ordinary Windows apps in the same logon. In **Settings → General → Connect other apps**, turn on the master switch. When the user chooses Connect in your app, call `status`. In windrop, check the pending executable path and enable that row. Call `status` again on return. Once linked there are no repeated sender prompts; the receiver may still need to accept.

Use `discover` (DLL: `installation`) to show or hide the feature without registering a request. It checks the installed executable, **not** API availability. Do not call `status` in a background loop. Offer the native picker when the user prefers it; never silently send or switch recipients.

## Try it on Windows x64

Install Rust stable with MSVC build tools. Run this in PowerShell; pause after the first run of `share.exe` to enable that example in settings. Replace the last path with a real, completed file. Select a numbered recipient or press Enter to stop.

```powershell
git clone --branch v3.9.3 --depth 1 https://github.com/AybarsBarut/Archura-Windrop.git
cd windrop\rust
cargo build --locked --release -p windrop-sdk --lib --example share
.\target\release\examples\share.exe
.\target\release\examples\share.exe "C:\Downloads\demo.mp4"
```

For a Rust backend with a Tokio runtime (I/O and time enabled):

```toml
[dependencies]
windrop-sdk = { git = "https://github.com/AybarsBarut/Archura-Windrop.git", tag = "v3.9.3" }
```

```rust
use windrop_sdk::Client;

async fn connect() -> Result<bool, String> {
    let client = Client::discover()?;
    let status = client.status().await?;
    Ok(status["api"] == 1 && status["linked"] == true)
}
```

[Client source](../../rust/crates/windrop-sdk/src/lib.rs) · [Request types](../../rust/crates/windrop-api/src/lib.rs). Use `Client::from_dir` for a trusted custom installation. Never take an executable path from remote content. Pass only narrow native commands to a WebView; resolve the file from your own completed download record.

## C ABI / other native languages

The build produces `target\release\windrop_sdk.dll` and `windrop_sdk.dll.lib`. Link the import library, ship the matching DLL alongside your executable and call it from a worker thread. `nd_call` is blocking (cdecl, NUL-terminated UTF-8 JSON); copy the reply before calling `nd_free` exactly once. A null pointer is a local failure. Rust async methods return the inner `data` or an error string.

```c
#include "windrop_sdk.h"
#include <stdio.h>

int main(void) {
    char *r = nd_call("{\"op\":\"installation\"}");
    if (!r) return 1;
    puts(r);
    nd_free(r);
    return 0;
}
```

## Operations and lifecycle

| JSON `op` | Fields | Result / use |
| --- | --- | --- |
| `installation` | — | DLL only: `installed` boolean. No launch. |
| `open_picker` | `paths` | DLL local action: `state: launched`. |
| `status` | — | `api`, `version`, `linked`. An unknown caller appears as pending. |
| `devices` | — | `devices[]` with `name`, `kind`, `available` and `target`. Refresh every 2–3 seconds only while the picker is open. An initial empty list is normal. |
| `send_files` | `target`, `paths` | Initial job. 1–16 existing regular files with distinct names, absolute drive paths, ≤512 characters each. No folders or UNC paths. |
| `send_link` | `target`, `url` | Initial job. One http:// or https:// URL, ≤4096 characters, no whitespace. |
| `transfer` | `id` | Current snapshot of your own job. |
| `watch` | `id`, `after` | Pass the last `seq`. A change or heartbeat (~4 s) returns a snapshot. One outstanding watch per job is enough. |
| `cancel` | `id` | `cancel_requested`, not a final result. Continue watching. |

Show available devices with a non-null target. Return the **entire selected target unchanged**. Never reconstruct it from a name or reuse a saved target. Example messages below use illustrative IDs; your app must use the live replies.

```json
{"op":"devices"}
```
```json
{"ok":true,"data":{"devices":[{"name":"My phone","kind":"phone","available":true,"target":{"id":"demo","protocol":"localsend","generation":"g1","revision":7}}]}}
```
```json
{"op":"send_files","target":{"id":"demo","protocol":"localsend","generation":"g1","revision":7},"paths":["C:\\Downloads\\demo.mp4"]}
```
```json
{"ok":true,"data":{"id":"job-1","state":"asking","progress":0,"bytes":0,"seq":0,"terminal":false}}
```
```json
{"op":"watch","id":"job-1","after":0}
```
```json
{"ok":true,"data":{"id":"job-1","state":"sent","progress":1,"bytes":131073,"seq":2,"terminal":true}}
```

`progress` is a fraction from 0 to 1. Keep watching until `terminal` is true. Only `sent` means full success; handle `partial`, failure and interruption separately. Job IDs are limited to the calling executable, held in memory (up to 128 jobs across apps) and lost on restart or disconnection by the user. Revoking access does not recall an already submitted transfer.

## Troubleshooting

- `{"ok":false,"error":"not_linked"}`: ask the user to check the row once. A disabled or stopped host can return `unavailable`. For `identity` or `access_denied`, check the installed path and logon; do not run elevated. `not_installed` means no recognized installation.
- `stale_device` or `busy`: refresh and let the user choose again. `invalid_files`, `invalid_url` or `invalid_arguments`: check input. `unknown_job`: no matching accessible task. A failed cancellation is not proof of completion.
- After `timeout`, `transport` or `unknown_outcome`, do **not** automatically resend. Check windrop's transfer UI. A lost reply can follow a successful submission.

## Implementing v1 independently

Windows local byte pipe `\\.\pipe\windrop-app-v1-{hi:x}-{lo:x}`, where hi and lo are the high and low 32-bit halves of the token AuthenticationId, lowercase hexadecimal without padding. One request and reply per connection, each prefixed by its UTF-8 JSON byte length (little-endian u32, max 65,536 bytes). Read exactly that length, then close. Malformed frames can be disconnected. Only the seven operations from `status` through `cancel` cross the pipe.

Use identification-only client QoS. Verify the server PID, token and installed image path **before** writing data; see [Windows identity checks](../../rust/crates/windrop-api/src/identity.rs). The host identifies the caller by its executable path, not a supplied name, signature or hash. Replacing the binary at that path keeps the grant. Use a dedicated executable, not a shared interpreter. Never forward arbitrary requests from web pages. The Rust code and C header use the repository [GPL-2.0-only license](../../LICENSE).
