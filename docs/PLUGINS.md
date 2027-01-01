# windrop modules: reference

This is the reference for the module format, the bridge protocol and the store.
For a step-by-step guide (中文 / English) start with [MODULE-GUIDE.md](MODULE-GUIDE.md).

中文概要：AirDrop 及其附属组件是核心，其余都是模块。windrop 自带的模块和第三方模块用**同一个 `plugin.json` 格式**。第三方模块打包成 `.windropplugin`（zip + `plugin.json`），以独立进程运行，用下面的 JSON 行协议和 windrop 通信；它能做什么由 `permissions` 决定，windrop 会强制执行。手把手的教程见 [MODULE-GUIDE.md](MODULE-GUIDE.md)。

## Kinds of modules

| | Where it comes from | How it runs |
|---|---|---|
| windrop's own (Quick Share, Huawei Share, Xiaomi Share, LocalSend, OPPO Share, relay, Clash, Apple ID Plus, themes, device views, drag float window, Finder-style window) | Built into windrop, one `plugin.json` each in [`app/client/modules`](../app/client/modules) with `"builtin": true`. The setup installs all their files; **Settings → Plugins** turns them on or off. A new install has only AirDrop; an update keeps what was on. | In `windrop-engine.exe`, `windrop.exe`, or as windrop's own workers |
| Third-party | A `.windropplugin`: from **Settings → Store** (the reviewed official store, or a source the user added), from a file, or by double-clicking it | Its own process, on the bridge protocol below, limited to its permissions |

Categories: `ui` Interface, `protocol` Protocols, `account` Accounts,
`integration` Integrations, `tool` Tools. A third-party `protocol` module shows
on the Sharing & relay page of Settings, beside Quick Share and LocalSend, with its
switch and its settings; other modules show their settings under their entry
on the Plugins page.

## Package

A `.windropplugin` is a zip. At its root:

```
plugin.json      the manifest
folder-drop.exe  the native executable
...              anything else the module needs
```

`scripts\pack-plugin.ps1 <folder>` makes one; so does the store's **Submit**
button. The sample in [`docs/plugins/folder-drop`](plugins/folder-drop) is a
complete module that needs no network: start from it.

## plugin.json

```json
{
  "api": 2,
  "id": "org.example.myshare",
  "name": { "en": "My Share", "zh": "我的互传" },
  "description": { "en": "…", "zh": "…" },
  "version": "1.0.0",
  "kind": "transport",
  "category": "protocol",
  "minWindrop": "2.7.4",
  "entry": { "type": "exe", "program": "folder-drop.exe", "args": [] },
  "permissions": ["lan", "send-files", "receive-files", "notify"],
  "firewall": ["tcp:49152-49160", "udp:5683"],
  "settings": [
    { "key": "port", "type": "number", "label": { "en": "Port", "zh": "端口" }, "default": 49152, "min": 1024, "max": 65535 }
  ],
  "publisher": "Example",
  "homepage": "https://example.org"
}
```

| Field | Rules |
|---|---|
| `api` | `2` or `3` for this format (`3` requires `"minWindrop": "3.0.0"` or later and adds `"kind": "integration"`, `capabilities`, and `service-state` / `send-urls` / `network-events`). Left out means `1`, the format of 2.7.5-beta-1: such a module may still send and receive files but has no calls and no permission checks beyond that. The store accepts only api 2 or 3. |
| `id` | 3–64 characters of `a-z 0-9 . -`, reverse-DNS style. The install folder is named after it. `org.windrop.` is reserved for windrop's own modules (`org.windrop.sample.` excepted). |
| `name`, `description` | A string, or texts by language (`en`, `zh`, `zh-Hant`, `ja`, `ko`, `fr`, `es`). English is the fallback. |
| `version`, `minWindrop` | `1.2` to `1.2.3.4`. A module is not loaded by an older windrop. |
| `kind` | `transport` (a share protocol), or `integration` on `api` 3+. windrop's own modules may also be `ui` or `account`. |
| `category` | One of the categories above; `protocol` when left out. |
| `entry.type` | Only `exe` is accepted. Set `entry.program` to an executable inside the package. There is no interpreter fallback. |
| `entry.args` | Extra arguments, placed before windrop's own. |
| `permissions` | What the module may do through windrop (below). Shown to the user, in plain words, before installing. Unknown names are refused. |
| `firewall` | Up to 8 `tcp:` / `udp:` ports or ranges, 1024–65535; needs `lan`. For an `.exe` module the store adds inbound rules for that program, local subnet only, and removes them on uninstall. |
| `settings` | Up to 20 options windrop shows in Settings (below). |
| `requires` | Ids of modules it needs (reserved). |

Only windrop's own manifests may use `"builtin": true`, `"module"` (its name
in `modules.json`), `"files"` (its top-level names in the install folder),
`"@key"` texts (a windrop UI string) and leave out `entry`.

Build the native sample from the repository root before packaging:

```powershell
cargo build --locked --manifest-path rust/Cargo.toml -p windrop-transfer --example folder-drop
Copy-Item rust/target/debug/examples/folder-drop.exe docs/plugins/folder-drop/ -Force
```

### Permissions

| Permission | Lets the module | Without it |
|---|---|---|
| `lan` | have inbound firewall rules for its `firewall` ports | rules are not added; a `firewall` list is refused |
| `send-files` | show devices and be sent files (events `peer`, `peer_gone`, `send`) | those events are dropped |
| `receive-files` | ask to deliver files (events `asked`, `incoming`, `stored`, `lost`) | those events are dropped |
| `notify` | call `notify`: a Windows notification under its name (at most one per 3 s) | the call is refused |
| `open-url` | call `open_url`: an `http`/`https` link, opened only after the user agrees each time | the call is refused |
| `clipboard` | call `clipboard`: put text on the clipboard; windrop tells the user it did | the call is refused |
| `clipboard-read` | call `read_clipboard`: get the text on the clipboard (at most once a second; what a password manager marks as private is refused) | the call is refused |
| `dialog` | call `show_dialog`: a window with its text, up to three buttons and at most one text box ([below](#dialogs)) | the call is refused |
| `internet` | reach the internet (the sandbox's `internetClient` capability) | only the local network, if any |
| `bluetooth` | use Bluetooth through windrop, as its own protocols do: BLE scans and advertisements, GATT as client and server, RFCOMM both ways ([below](#bluetooth)) | the calls are refused |
| `wifi` | use Windows' Wi-Fi API, `Windows.Devices.WiFi`: list, join and leave networks (the sandbox's `wiFiControl` capability) | Windows refuses access |
| `local-apps` | connect to programs on this PC over `127.0.0.1` | loopback is closed |
| `service-state` | receive sanitized radio/service state updates (`api` 3) | no `service_state` messages |
| `send-urls` | receive web URL sends (`send_urls`, `api` 3) | URL sends are refused |
| `network-events` | receive live LAN address/prefix updates (`network`, `api` 3) | restarts on address change |
| `ui-bar` | call `set_bar`: show a compact status and quick-action bar in the main panel (`api` 3, [below](#interactive-bar-and-menus)) | the call is refused |
| `ui-menu` | call `set_menu`: add items to the tray menu (up to 3) and its own device right-click menus (up to 4) (`api` 3, [below](#interactive-bar-and-menus)) | the call is refused |

`clipboard-read`, `bluetooth`, `wifi` and `local-apps` need windrop 2.8.0: set
`"minWindrop": "2.8.0"`; `dialog` needs 2.8.6. Older versions refuse a manifest
that names them.

The user can turn off `internet`, `bluetooth`, `wifi`, `notify`, `open-url`,
`clipboard`, `clipboard-read` and `dialog` for an installed module in **Settings →
Plugins**; the module then restarts. Expect a call to come back with
`"error": "permission: …"` and keep working without it.

### The sandbox

Every third-party module runs in its own Windows **AppContainer**, the sandbox
UWP apps use, so permissions hold for the whole program, not only for what it
asks windrop to do:

* **Files**: it can read its own package (Setup makes the
  install folder readable to AppContainers) and write only its `--data` folder,
  the save folder when it has `receive-files`, and folders the user picked for it
  in a `folder` setting. A file the user sends with the module is opened to it,
  read only, until its `send` ends (from 2.8.0; not on drives without Windows
  permissions, such as FAT USB sticks). Nothing else in the user's profile is
  open to it.
* **Network**: none by default. A share protocol (`send-files` / `receive-files`)
  or `lan` gets the local network (`privateNetworkClientServer`); `internet` gets
  the internet (`internetClient`). Its firewall rules name its container, so they
  apply to it alone. Loopback to the PC itself is closed without `local-apps`.
* **Public networks**: Windows treats a new Wi-Fi as public, and there the
  local-network capability reaches nothing. From 2.8.0 the install adds a firewall
  rule that blocks the module from every address outside the private ranges
  (10/8, 172.16/12, 192.168/16, link-local, multicast), and with that rule in
  force the module gets the LAN on public networks too. Modules installed with an
  older version need installing once more. With `internet` the rule is not needed;
  if the user turns `internet` off, such a module keeps only private networks.
* **Bluetooth**: Windows refuses BLE scans, advertisements and RFCOMM servers to
  this kind of sandbox, so windrop runs them for the module.
* **Lifetime**: it runs in a job object that ends it and every process it started
  when windrop stops it or exits.

If the sandbox cannot be made, the module does not start (the log says why);
there is no fallback without it. Uninstalling removes the container profile;
the `--data` folder stays.

### Settings

```json
"settings": [
  { "key": "fast", "type": "switch", "label": "Fast mode", "default": true },
  { "key": "name", "type": "text", "label": "Shown name", "maxLength": 40 },
  { "key": "port", "type": "number", "label": "Port", "default": 5000, "min": 1024, "max": 65535 },
  { "key": "mode", "type": "choice", "label": "Mode",
    "options": [ { "value": "lan", "label": "LAN" }, { "value": "cloud", "label": { "en": "Cloud", "zh": "云端" } } ] },
  { "key": "outbox", "type": "folder", "label": "Folder", "hint": "Empty: the default folder" },
  { "key": "token", "type": "secret", "label": "Access token" }
]
```

`key`: 1–32 of `A-Z a-z 0-9 _`, starting with a letter. `label` is required,
`hint` optional (both a string or texts by language). `default` must fit the
type and range; without it: `false`, `min` or 0, the first option, or `""`.
`text` and `secret` take `maxLength` (1–2000, default 200); a `folder` is at
most 260 characters. windrop keeps the values per user in
`%LocalAppData%\windrop\module-settings\<id>.json`, one file per module, and
sends them in `config` when the module starts; a change restarts the module.
A `secret` (a password or token) shows as a password box and is stored
encrypted for the Windows user (DPAPI); the module gets it in plain text in
`config`.

## The bridge protocol

windrop starts the entry with:

```
--address <this PC's LAN IPv4> --name <device name> --folder <save folder> --prefix <subnet prefix length> --data <the module's own folder>
```

and restarts it when any of those or the module's settings change. It runs only
while the module is on and the PC has a LAN address. One JSON object per line,
UTF-8. `--data` is `%LocalAppData%\windrop\plugins\<id>`, kept across updates and deleted on uninstall.

### Staying discoverable

The module runs in the background the whole time, also with every windrop window
closed. `look` turns off about 90 seconds after the last panel closes; it is about
finding *other* devices. Start what makes *this PC* visible (mDNS, a UDP broadcast,
`ble_advertise`, your listening port) when the module starts, and keep it on whatever
`look` says. Otherwise phones find the PC only while a panel is open. windrop pauses
`ble_advertise` during an AirDrop transfer and then resumes it.

When someone wants to send, emit `asked` (needs `receive-files`): windrop shows its
own notification with Accept and Decline, and the choice comes back as `answer`.
Modules get no "Always accept", because a sender's name can be faked. `notify` and
`show_dialog` do not show this notification.

**windrop → module (stdin)**

| `do` | Fields | Meaning |
|---|---|---|
| `config` | `values` | Always the first line: the module's settings, every declared key. |
| `look` | `on` | Look for other devices (a panel is open) or stop. Only that: stay discoverable and keep receiving while it is off ([below](#staying-discoverable)). |
| `send` | `id`, `peer`, `files` | Send these paths to the device `peer`. `id` names this send in your `send` events. |
| `answer` | `id`, `accept` | The user's answer to your `asked`. |
| `cancel` | `id` | Cancel a send or a receive. |
| `reply` | `seq`, `ok`, `error`, `text`, `button` | The answer to one of your calls (`text`: from `read_clipboard` and `show_dialog`; `button`: from `show_dialog`). |
| `ble` | `address`, `addressType`, `rssi`, `name`, `services`, `manufacturer`, `serviceData` | An advertisement heard while `ble_scan` is on. `manufacturer` is `{"<company id>": "<hex>"}`, `serviceData` is `{"<uuid>": "<hex>"}` (16-bit UUIDs as 4 hex digits). An unchanged one comes at most twice a second. |
| `ble_stopped` | `call`, `error` | Windows ended your `ble_scan` or `ble_advertise`, for example because Bluetooth was turned off. Call again later. |
| `quit` | | Exit. windrop kills the process a second later. |

**module → windrop (stdout): events**

| `event` | Fields | Meaning | Needs |
|---|---|---|---|
| `peer` | `id`, `name`, `model` | A device to show, or an update to one. | `send-files` |
| `peer_gone` | `id` | The device left. | `send-files` |
| `send` | `id`, `state` (`sending`, `sent`, `declined`, `cancelled`, `failed`), `done`, `total`, `reason` | Progress and result of a `send`. | `send-files` |
| `asked` | `id`, `sender`, `model`, `files` (`[{name, type}]`), `total`, `waits` | Someone wants to send: windrop asks the user. | `receive-files` |
| `incoming` | `id`, `done`, `total` | Receive progress in bytes. | `receive-files` |
| `stored` | `id`, `names` | Done: these files are in the save folder you were given. | `receive-files` |
| `lost` | `id`, `reason` | The receive ended without files (`declined`, `cancelled`, or a message). | `receive-files` |

**module → windrop (stdout): calls**

`{"call": "<name>", "seq": <number>, …}`; windrop answers with
`{"do": "reply", "seq": <number>, "ok": true}` or `"ok": false, "error": "…"`.

| `call` | Fields | Needs |
|---|---|---|
| `notify` | `title` (≤ 64), `text` (≤ 256) | `notify` |
| `open_url` | `url` (http/https, ≤ 2048) | `open-url` |
| `clipboard` | `text` (≤ 64 KB) | `clipboard` |
| `read_clipboard` | | `clipboard-read` |
| `show_dialog` | `title`, `text`, `buttons`, `input`, see [Dialogs](#dialogs) | `dialog` |
| `set_bar` | `visible`, `text` (≤ 80), `tone` (`neutral`/`ok`/`warn`/`error`), `actions` (≤ 3), see [Interactive bar and menus](#interactive-bar-and-menus) | `ui-bar` |
| `set_menu` | `tray` (≤ 3 items), `peer` (≤ 4 items), see [Interactive bar and menus](#interactive-bar-and-menus) | `ui-menu` |
| `ble_scan`, `ble_advertise`, `gatt_…`, `rfcomm_…`, `bluetooth_info` | see [Bluetooth](#bluetooth) | `bluetooth` |

When Windows cannot show a notification, `notify` is answered with `"ok": false` and
`"error": "not shown: …"` with the reason, for example that notifications are turned off in
Windows Settings. For `asked`, the reason is in engine.log (search `notification:`), and the
request still waits in windrop's window.

Write logs to stderr: they go to windrop's log, prefixed with the module id.

### Dialogs

Needs `dialog` and windrop 2.8.6. windrop draws the window, in the user's theme,
with the module's name on top.

```json
{"call": "show_dialog", "seq": 7, "title": "Pair with Pixel 9?", "text": "Type the code shown on the phone.",
 "buttons": ["Cancel", "Pair"], "input": {"label": "Code", "maxLength": 6}}
{"do": "reply", "seq": 7, "ok": true, "button": 1, "text": "482913"}
```

| Field | Rules |
|---|---|
| `title` | Required, ≤ 64 characters, one line. |
| `text` | ≤ 1000 characters, plain text; `\n` starts a new line. |
| `buttons` | 1 to 3 texts of ≤ 24 characters, shown left to right; the last is the highlighted one. Left out: one OK button. |
| `input` | A one-line text box: `label` (≤ 64), `value` (what it holds at first), `maxLength` (1–200, default 200). What is typed is visible: for passwords and tokens use a `secret` setting. |

The reply comes when the user answers: `button` counts from 0, and `text` is there
with `input`, whichever button was pressed. Keep reading stdin meanwhile. Errors:

* `closed`: the user closed it without answering. The next 30 seconds answer
  `too often`.
* `busy`: your last dialog is still open. One at a time, and at most one a second
  (`too often`).
* `permission: dialog`: the user turned dialogs off, in Settings or with the link
  in the dialog itself.

The window does not take the keyboard, and it closes when the module stops.

### Native sidebar apps (3.4.4+)

All API 3 workers granted ui-bar can call set_page with a windroppage/1 document.
The host supplies the sidebar entry and widgets; the worker owns navigation, commands and data.
Read the [schema, lifecycle and runnable Rust example](https://github.com/AybarsBarut/Archura-Windrop/blob/main/DEVELOPERS.md).
Use PluginContext::set_page for a non-blocking update. Page events arrive through on_host_event.
Passing a null page unmounts it.

### Interactive bar and menus

Needs `"api": 3` with `ui-bar` and/or `ui-menu` (optional permissions the user can turn off in **Settings → Plugins**). windrop draws every element in the user's theme and clears them automatically when the module stops.

```json
{"call": "set_bar", "seq": 8, "visible": true, "text": "Not signed in", "tone": "warn",
 "actions": [{"id": "login", "label": "Sign in", "primary": true}, {"id": "refresh", "label": "Refresh"}]}
{"call": "set_menu", "seq": 9,
 "tray": [{"id": "login", "label": "Sign in to Tailscale…"}],
 "peer": [{"id": "info", "label": "Node details"}]}
```

When the user clicks a bar button, a tray menu item, or a device context-menu item on one of the module's own peers, windrop sends `ui_action` on stdin:

```json
{"do": "ui_action", "source": "bar", "id": "login"}
{"do": "ui_action", "source": "tray", "id": "login"}
{"do": "ui_action", "source": "peer", "id": "info", "peer": "node-123"}
```

* **`set_bar`**: at most 1 bar per module (`visible: false` hides it), `text` ≤ 80 chars, `tone` in `neutral` / `ok` / `warn` / `error`, up to 3 `actions` (`id`: 1–32 of `A-Za-z0-9_.-`, `label` ≤ 24 chars, optional `primary` and `enabled`).
* **`set_menu`**: up to 3 `tray` items (grouped under the module's name in the tray menu) and up to 4 `peer` items (shown only on this module's own devices); each item has `id`, `label` ≤ 32 chars, optional `checked` and `enabled`. Pass empty arrays to clear.

### Bluetooth

Needs `bluetooth` and windrop 2.8.0. Bytes are hex. A UUID is 4 hex digits
(`fe2c`) or the full form; windrop answers with the full form. `conn` and
`server` are numbers windrop gives out; they end with the module's process. A
module with this permission also runs while the PC has no network; `--address`
is then empty.

| `call` | Fields | Answer |
|---|---|---|
| `bluetooth_info` | | `on`, and with an adapter `address`, `le`, `server` (can be a GATT server), `extended`, `classic` |
| `ble_scan` | `on`, `active` (also ask devices for their scan response), `extended` (also extended advertisements) | |
| `ble_advertise` | `on`; `company` (0–65535) with `data`, and / or `service` with `serviceData`; `extended`. At most 28 bytes with their headers, 200 with `extended`. Apple's company id (76) is refused: its beacons disturb nearby iPhones. | |
| `gatt_connect` | `address`, `addressType` (`public` / `random`, as in `ble`), `service` (only this one; faster) | `conn`, `name`, `mtu`, `services`: `[{uuid, characteristics: [{handle, uuid, properties}]}]` |
| `gatt_read` | `conn`, `handle` | `data` |
| `gatt_write` | `conn`, `handle`, `data` (≤ 512 bytes), `response` (default: yes if the characteristic allows it) | |
| `gatt_subscribe` | `conn`, `handle`, `on` | then `gatt_value` messages |
| `gatt_serve` | `service`, `characteristics`: `[{uuid, properties, value}]`, `connectable`, `discoverable` (both default true), `serviceData` | `server` |
| `gatt_set` | `server`, `uuid`, `data`, `notify` (also send it to subscribers) | `notified`: how many got it |
| `gatt_close` | `conn` or `server` | |
| `rfcomm_connect` | `address`, `service` | `conn` |
| `rfcomm_listen` | `service`, `name` (shown to the far end) | `server` |
| `rfcomm_send` | `conn`, `data` (≤ 64 KB) | when it is written; wait for it before sending much more |
| `rfcomm_close` | `conn` (after what was sent before) or `server` | |

`properties` are `read`, `write`, `write-no-response`, `notify` and `indicate`.
A GATT server answers reads with the current `value` by itself.

| `do` | Fields | Meaning |
|---|---|---|
| `gatt_value` | `conn`, `handle`, `data` | A notification or indication you subscribed to. |
| `gatt_written` | `server`, `uuid`, `device`, `offset`, `data` | A device wrote to your characteristic. |
| `gatt_subscribers` | `server`, `uuid`, `count` | Devices subscribed to your characteristic. |
| `gatt_closed` | `conn` or `server` | The device went, or Windows stopped the server. |
| `rfcomm_opened` | `server`, `conn`, `address` | A device connected to your service. |
| `rfcomm_data` | `conn`, `data` | Bytes from the far end. It is a stream: do your own framing. |
| `rfcomm_closed` | `conn` | The connection ended. |

At most 16 connections and 8 servers at a time. While an AirDrop transfer runs,
scans and advertisements pause by themselves and then go on; connections stay.
Apple's notification service (ANCS) is left out of `gatt_connect`: it would hand
the module every notification of a paired iPhone.

What windrop does to keep modules apart:

* Ids you send are yours alone: windrop prefixes them (`plugin:<id>:…` for
  devices, `pluginreq:<id>:…` for requests) and takes the prefix off again in
  its commands, so a module never sees or affects another protocol's devices.
* Only the events above pass, and only with their permission; anything else
  (AirDrop's own events among them) is dropped. `address` and `folder` fields
  are dropped too.
* Requests from modules are never accepted automatically, remembered by name or
  relayed: the user answers each one.

## Installing, removing, trust

* Before installing, windrop shows the module's name, version, publisher,
  program, ports, permissions and SHA-256, and whether it was reviewed, then
  asks for administrator rights (UAC). The elevated step copies the file first,
  checks it against the SHA-256 the user saw, unpacks it only inside
  `{app}\plugins\<id>\` and adds the firewall rules.
* Installing from a file has no review step: any valid module installs once the
  user agrees, marked **not reviewed**. Permissions apply to every module.
* The same id installed again is compared by version (`1.0` and `1.0.0` are the
  same): windrop asks to update, to install the same version again, or to
  replace a newer version with an older one. Newly asked permissions are listed.
* **Settings → Plugins** shows newer versions from the store and updates one or
  all modules with one question and one UAC prompt. An update is offered only
  from the official store or the source the module was installed from (any
  source, for a module installed from a file). Settings and `--data` are kept;
  if an update fails, the old version stays.
* The module is stopped before its files are replaced or removed (`quit`, then
  ended after a second).
* Uninstalling deletes the folder, the firewall rules, the module's settings and
  `--data`. Received files stay.
  Turning a module off only stops it, without administrator rights.
* windrop restarts after an install, update or uninstall. It keeps the radio.

## The online store

**Settings → Store** lists:

1. **The official store**: the [`windrop-store`](https://github.com/AybarsBarut/Archura-Windrop)
   repository. A module gets there only through a pull request the maintainer
   reviews and merges; CI then builds the package, pins its SHA-256 and signs
   `index.json`. windrop checks that signature (ECDSA P-256; two keys are
   built into windrop, the one CI signs with and an offline backup, so the
   signing key can be replaced without stranding older clients), so a mirror can
   serve the bytes but cannot change the list.
   Entries are marked **reviewed**.
2. **Sources the user added**: any GitHub repository. With `plugin.json` at its
   root it is one module (the `.windropplugin` of its latest release, checked
   against GitHub's SHA-256 digest of that asset); with `index.json` at its root
   it is a catalog. Marked **not reviewed**.

### index.json

```json
{
  "format": 1,
  "plugins": [
    {
      "manifest": { "…": "the module's plugin.json" },
      "download": "https://github.com/…/org.example.myshare-1.0.0.windropplugin",
      "sha256": "…64 hex…",
      "size": 123456,
      "repo": "owner/name"
    }
  ],
  "themes": [
    {
      "type": "theme",
      "id": "sakura",
      "name": "Sakura",
      "author": "someone",
      "version": "1.0",
      "preview": "https://raw.githubusercontent.com/…/themes/sakura/preview.png",
      "download": "https://raw.githubusercontent.com/…/themes/sakura/sakura.windroptheme",
      "sha256": "…64 hex…",
      "size": 12345
    }
  ]
}
```

windrop downloads the package (GitHub first, then the updater's mirrors),
checks size and SHA-256, and installs it only if the `plugin.json` inside has
the listed id and version.

`themes` lists `.windroptheme` packages ([THEMES.md](THEMES.md)); they appear
under **Themes** in the store, with the preview image, and install per user
without administrator rights after the same size and SHA-256 check (the theme
id inside must match). An entry in `plugins` with a `type` other than
`"plugin"`, or in `themes` with a `type` other than `"theme"`, is skipped, so a
later kind of entry does not break older versions.

### Getting a module into the official store

1. **A pull request with the source**: add `plugins/<id>/` (the module folder)
   to `windrop-store`.
2. **A pull request with a mapping**: keep the module in your own repository
   and add `mappings/<id>.json` (`{"repo": "owner/name", "tag": "v1.0.0",
   "asset": "<file>.windropplugin", "sha256": "…"}`). Each new version is a new
   pull request, so every version is reviewed.
3. **From the app**: Settings → Store → **Submit to the store…** checks and
   packs the module, opens the store's submission form with its id, version and
   SHA-256 filled in, and shows the file to drop into it. The store's CI turns
   the submission into a pull request.

In every case the maintainer reviews and merges; nothing is listed before that.

### Getting a theme into the official store

A pull request adding `themes/<id>/` to `windrop-store`: `<id>.windroptheme`
(the id from its `theme.json`, which also needs `author`) and a
`preview.png` / `.jpg` / `.webp` of at most 2 MB. Run
`windrop.exe --validate-theme <id>.windroptheme` first. A theme may contain only
`theme.json`, `styles.xaml`, images in `assets/` and fonts in `fonts/`; the
store's CI refuses anything else.

### Accessible pages / 无障碍页面

For `windroppage/1`, supply a short localized `ariaLabel` on an input, checkbox, switch, progress row, button or footer action. Use 1–120 characters without control characters. Example:

```json
{"kind":"switch","id":"auto","title":"Auto","ariaLabel":"Automatically save incoming photos","checked":true}
```

The host uses the visible label or title when a spoken name is absent. Keep IDs stable and action names distinct. Publish a new page when checked state, availability or progress changes. The desktop resolves `plugin_control` against the current owner and page revision through the same dispatch path as a click. Native-only and disabled actions are not dispatched.

插件作者可为输入框、复选框、开关、进度、按钮与页脚操作提供本地化读屏名称。状态改变后重新发布页面，保留控件 ID。无需增加插件权限。
