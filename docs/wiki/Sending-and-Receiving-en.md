# Sending and receiving

[简体中文](Sending-and-Receiving) · English

## Opening windrop

- Click the cat icon in the system tray, or press the global shortcut (**Win+Shift+D** by default; customize it under **Settings → General → Global shortcut**).
- Starting with `v3.3.4`, the native **Rust + GPUI unified window** brings Home and Settings together behind a collapsible sidebar (`☰`). Home and Settings each remember their own width; the window slides cleanly away from the taskbar, stays open on click-away, remembers where you dragged it, and supports **touchscreen** single-finger tap, list scrolling, and slider dragging (`v3.3.6+`).
- Nearby devices show on the fixed-center **Radar** with a soft breathing halo and progress arcs. Add the List, Grid, or Finder-style view in [Settings → Plugins](Plugins-Store-and-Themes-en) to switch layouts anytime.

The tray icon reflects live state — amber when waiting for your confirmation and showing progress while receiving. Switch between colour and monochrome icons in Settings.

## iPhone / Mac → PC (receiving)

1. Verify the top status bar shows **Ready** (receiving is on). If receiving is off, click the status dropdown or tray menu and choose **Everyone** (or **Contacts Only**).
2. On your iPhone: Control Center → AirDrop → **Everyone for 10 Minutes** (or **Contacts Only** if your PC has an Apple ID identity; see [Apple ID and Contacts Only](Apple-ID-Contacts-Only-en)).
3. On your iPhone, tap Share → AirDrop and select your PC's name.
4. Click **Accept** (or **Always accept**) on the Windows notification. Notification action buttons work whether the main window is open or cold-starting.
5. Files save to `Downloads\windrop` by default. Change the path or turn on **Sort by file type** under **Settings → General** to organize photos, videos, audio, documents, and archives automatically into subfolders.

**Rich Windows notifications:**
- **Photos:** inline preview image + one-click **Copy to clipboard**;
- **Videos:** Windows-extracted cover frame thumbnail;
- **Web links (`.url` / `.webloc`):** fetches titles and cover art for Bilibili (`b23.tv`) and YouTube links with one-click open.

**Who can send to me:** Switch between **Receiving Off**, **Contacts Only**, and **Everyone** from the top status dropdown or tray menu, just like on an iPhone.

**Auto-accept:** Under **Settings → Network & receiving**, choose **Off** (ask every time), **Contacts** (auto-accept your own devices and contacts; requires an Apple ID identity), or **Everyone**.

**Photo format & timestamps:** Pick **Compatible (JPG)** (iPhone converts to JPG / H.264 before sending) or **Original (HEIC / HEVC)**. *Auto-create JPG for HEIC / Live Photos* is on by default; *Preserve original file timestamps* is optional.

**Received text:** Enable *Auto-copy received text to clipboard* under **Settings → Network & receiving** so incoming plain text and Apple Notes copy straight to your clipboard.

**Trusted devices:** Devices marked **Always accept** appear in Settings and can be removed anytime. windrop checks the name, the model and the sender's Apple ID (only a hash of it is stored on this PC), so another device using the same name still asks. Devices without a verified Apple ID don't offer **Always accept**.

## PC → iPhone / Mac (sending)

Pick whichever way fits your workflow:

- In File Explorer, **right-click files → Send with windrop** (Windows 11 top-level menu, classic menu, and *Send to*), then pick a device.
- Select files in File Explorer and press **Win+Shift+D**.
- Use the Windows **Share** sheet and choose windrop.
- Open the main panel, drag files into the drop zone (or click **+ Add files**), and click a device — or drop files straight onto a device bubble.
- Click **Paste** or press **Ctrl+V** on Home to send copied files, screenshots, web URLs, or plain text (windrop reads the clipboard only when you paste).
- Use the **floating drop window** (below).

![Home panel: radar, drop/paste zone, and recent transfers (Chinese UI shown)](https://raw.githubusercontent.com/AybarsBarut/Archura-Windrop/main/docs/screenshots/gpui-home.png)

The receiving device should be awake and unlocked, with AirDrop enabled and nearby.

### Web links, text, and browser images

- **Web links:** AirDrop, LocalSend, and Quick Share receive a native link (including dragged `.url` / `.webloc` shortcuts); OPPO Share and Huawei Share receive a `.txt` file. A link sent alongside files also becomes a `.txt`.
- **Plain text:** Pasted text sends as a `.txt` file.
- **Browser images:** Images dragged straight out of a web browser are resolved and sent as actual image files rather than links.

### Floating drop window

Enable **Drag float window** in **Settings → Plugins**, and make sure *Show floating drop window when dragging files* is on under **Settings → General**. Dragging files or links from the desktop, Explorer, or a browser slides out a compact edge panel:

- drop directly on a device to send right away;
- drop on the staging area to select multiple recipients at once;
- docks on the right by default, and can be dragged anywhere or pinned on top.

### Default send devices

If you regularly send to the same device, **right-click it → Set as default send device** in the main panel or floating window (multiple allowed). Right-click sends, shortcuts, and floating-bar drops then go straight to them (waiting up to ~12 seconds if temporarily offline).

### Finder-style window

If you prefer macOS's AirDrop window, enable **Finder-style window** in **Settings → Plugins** and turn on *Completely like Finder* in **Settings → General**.

## Good to know when sending

- **Certificate-pinned AirDrop targets (`v3.3+`):** Once you choose a recipient, sends and retries stay bound to that device's certificate handle so files never land on a namesake ([#507](https://github.com/AybarsBarut/Archura-Windrop/pull/507)).
- **Cancel a transfer:** Click the active device icon once (turns into a red cross saying *Click again to cancel*), then click again.
- **Files 8 GB and larger:** AirDrop has no 8 GB single-file cap and switches archive formats automatically (PC-to-PC 8 GB+ transfers require `v3.0.9+` on both PCs, [#476](https://github.com/AybarsBarut/Archura-Windrop/issues/476)).
- **Automatic PC name:** Follows your Windows computer name unless you set a custom name; saving a blank name restores automatic tracking ([#479](https://github.com/AybarsBarut/Archura-Windrop/issues/479)).
- **Fewer duplicate notifications:** When the main panel, send window, Finder window, or floating drop window is visible on screen, transfer status stays in-window instead of firing duplicate toasts ([#481](https://github.com/AybarsBarut/Archura-Windrop/issues/481)).
- **What can't be sent:** Folders can't be sent directly (zip them first), and two files with the same name can't be sent together. Every other regular file works with no extension blacklist — see [File types](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/FILE-TYPES.md).

## Differences in On-demand mode

If you use **AirDrop only when sharing** (or your card is On-Demand only):

- The radar shows *On standby: the card is taken briefly when you send*.
- Opening the main panel or expanding the floating drop window also takes the card to scan for devices.
- Sending takes the card first before searching — **Windows loses Wi-Fi on that card during the transfer**.
- When a nearby iPhone opens AirDrop, Bluetooth triggers an automatic takeover so your PC appears.
- After being idle (90 seconds by default), the card returns to Windows automatically.

See [Modes](Modes-Concurrent-vs-On-Demand-en).

## History

Toggle between **Recent received** and **Recent sent** at the bottom of Home, or click **All history** to search, resend, copy links, or open files. Clearing history never deletes saved files on disk.
