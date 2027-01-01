# Plugins, store and themes

[简体中文](Plugins-Store-and-Themes) · English

Since v2.7.4, windrop's features beyond AirDrop are **modules you can add or remove**. Leaving out what you don't use keeps the app simpler and lighter.

- **New install**: only AirDrop and the radar view are on.
- **Upgrade from an older version**: whatever you had on stays on.

## Adding built-in modules

1. Open **Settings → Plugins**.
2. Click **Add** on the modules you want (or **Remove** on ones you don't). You can choose several at once.
3. Click **Apply changes** and say Yes to the Windows administrator prompt. windrop restarts itself.

Built-in modules come with the installer, so there's nothing extra to download.

| Module | What it does | After adding it |
|---|---|---|
| OPPO Share | Share with OPPO, OnePlus and realme phones | Turn on **Enable OPPO Share** in Settings → Sharing & relay |
| Xiaomi Share | Share with Xiaomi and Redmi phones | Turn on its switch; sign in under Settings → Accounts for Same-account mode, or use Everyone mode without sign-in |
| Quick Share | Share with Android phones that have Quick Share | Turn on its switch |
| Huawei Share | Share with Huawei and HarmonyOS devices | Turn on its switch |
| LocalSend | Share with devices running LocalSend | Turn on its switch |
| Relay between protocols | Pass received files on to another device by rule | Turn relay on and add rules |
| Apple ID Plus (`v3.3.5+`, optional) | Sign-in extension for Apple IDs with hardware security keys (FIDO) | Install under Settings → Plugins → Account, then explicitly enable it in Apple ID settings (see [Apple ID and Contacts Only](Apple-ID-Contacts-Only-en)) |
| Clash TUN switching | With a proxy in TUN mode, its outbound interface follows windrop's Wi-Fi | Nothing |
| Theme manager | Change themes and import custom ones | Pick a theme in Settings → General |
| Drag float window | Appears at the screen edge while you drag files; drop on it to send | Check it's on in Settings → General |
| Finder-style window | A window just like the Mac's AirDrop | Turn on "Completely like Finder" in Settings → General |
| Radar / List / Grid view | Three ways to show nearby devices | With two or more, the panel can switch between them (hidden when only one is installed); at least one stays |

Settings for modules you haven't added don't appear. For the protocols, see [Android and LocalSend](Android-and-LocalSend-en); for the floating and Finder-style windows, see [Sending and receiving](Sending-and-Receiving-en).

## The store: modules and themes by other people

**Settings → Store** installs modules and themes made by others. The official store is just getting started; submissions are welcome.

| Source | Reviewed? | How to install |
|---|---|---|
| The official store, [windrop-store](https://github.com/AybarsBarut/Archura-Windrop) | Reviewed by the maintainer; catalog signed with **ECDSA P-256** and verified by SHA-256 | Install it right in the store |
| Someone's GitHub repository | **Not reviewed** | Enter `owner/repo` under **Module sources** |
| A `.windropplugin` file | **Not reviewed** | Click **Install from file…** |

Install unreviewed modules only from people you trust.

### Updating and uninstalling third-party modules

- **Update**: in **Settings → Plugins**, a module with a newer version shows **Update to …**. **Update all** does them together with one administrator prompt. Settings and data are kept. Updates come only from the official store or the module's original source; a module installed from a file can also be updated from a source you added.
- **Installing twice**: if a module is already installed, windrop tells you whether the file is an update, the same version or an older one, and you decide.
- **Uninstall & clean shutdown**: before updating or uninstalling a running plugin, windrop stops it cleanly first (preventing "another program is using this file"), and asks for confirmation before uninstalling. Removing deletes the module's files, settings, data and firewall rules together; files you received stay.

### What third-party modules can do

Third-party modules run in a Windows sandbox (**AppContainer**) and can use only the permissions they ask for. Before installing, windrop lists those permissions and any ports to open — such as using the local network or the internet, sending or receiving files, receiving web links, showing notifications or pop-up windows, opening web addresses, reading or writing clipboard text, using Bluetooth, switching Wi-Fi, connecting to other programs on the PC, plus `api: 3` capabilities:

- `service-state` / `send-urls` / `network-events`: read service state, send web URLs, and listen for network changes;
- `ui-bar`: show a compact, themed status and quick-action bar at the top of the main panel (`set_bar`);
- `ui-menu`: add quick entries to the tray menu (up to 3) and the module's own device right-click menus (up to 4) via `set_menu`, cleared automatically when the plugin stops.

After installing, you can turn off optional permissions one by one in **Settings → Plugins**. Anything a module didn't ask for is blocked. It can't read your files freely either: only its own folder, the save folder if it receives files, folders you pick for it, and files you send through it. Passwords and other secrets in a module's settings are encrypted by Windows.

## Appearance and themes (`v3.3.4+` Rust + GPUI)

![windrop GPUI Settings and Themes](https://raw.githubusercontent.com/AybarsBarut/Archura-Windrop/main/docs/screenshots/gpui-settings.png)

Starting with `v3.3.4` Stable, windrop runs on the native **Rust + GPUI** desktop client with built-in appearance controls:

- **Native Windows Fluent materials**: supports **Mica / Mica Alt / Acrylic / Solid** (Home and Send use light Acrylic; Settings, History, and Wi-Fi use Mica; automatically falls back to Solid when transparency is off, high contrast is active, or compositing is unavailable; Ink manga and Comic themes stay solid).
- **One-click appearance switch**: click the top-right icon to cycle **System / Dark / Light** mode and save your choice (fixed light/dark themes keep their own palette).
- **Live card corner-radius slider**: adjust card corner radius live with a one-click reset under **Settings → General**.
- **UI font selector (`v3.3.6+`)**: pick a custom UI font under **Settings → General**, defaulting to Windows' font with automatic validation and safe fallback if a system font cannot be recognized.

Add **Theme manager**, then pick from the nine built-in themes in **Settings → General** (Same as Windows, Colourful, Blue, Indigo, Teal, Rose, Ink manga, Comic, macOS Glass) or install custom `.windroptheme` packs:

- drop it into **Settings → General**, which installs and applies it right away;
- drop it on the main panel or the Finder-style window, which asks first;
- click **Import theme…** in **Settings → General**, or install directly from **Settings → Store**.

> **Legacy theme compatibility**: existing `.windroptheme` packs (v1 / v2 / v3) continue to work on GPUI for **colors, Fluent materials, and geometry (such as corner radii)**, **but legacy WPF `styles.xaml` is no longer supported on GPUI**. If you require XAML-based themes, the legacy `v3.2.0` WPF release remains available on GitHub Releases.

Click **Remove theme** to get rid of one. Themes are kept in `%LocalAppData%\windrop\themes\`; **Themes folder** opens it.

## Making your own

- Modules: the [module guide](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/MODULE-GUIDE.md) starts from a sample; the full reference is [PLUGINS.md](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/PLUGINS.md).
- **Store module requirements**: the official store accepts manifest `"api": 2` or `"api": 3` (`api 3` requires `"minWindrop": "3.0.0"` or later and adds `integration` kind, `capabilities`, and `service-state` / `send-urls` / `network-events` / `ui-bar` / `ui-menu` permissions). windrop no longer ships a Python runtime, so a module's entrypoint **must be a standalone `.exe` binary**; older Python-script modules do not load and are no longer accepted by the store ([#460](https://github.com/AybarsBarut/Archura-Windrop/issues/460)).
- Themes: [Theme guide](Theme-Guide-en). Colours, shapes, icons, backgrounds, radar, font and motion can all change: click in Settings, ask an AI assistant, or write one yourself.
- Submitting to the store: click **Submit to the store…** in Settings → Store to open the GitHub submission form, or send a PR to [windrop-store](https://github.com/AybarsBarut/Archura-Windrop) (for compiled `.exe` modules, `mappings/<id>.json` pointing to a GitHub Release asset is recommended; include a link to the source code for review). The module is listed once the maintainer has reviewed it.
