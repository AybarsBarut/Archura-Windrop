# File types, web links, and clipboard support

English · [简体中文](FILE-TYPES.zh-CN.md) · [Back to README](../README.md)

This document describes how windrop's sender and receiver handle filesystem objects, web links, and clipboard items (across the Rust transfer layer `windrop-transfer` / `windrop-airdrop` and the GPUI desktop client). Sender validation checks the **filesystem object**, not an extension blacklist.

## Short version

The engine accepts every **regular file**, regardless of extension. There is no extension blacklist. The UTI map only advertises an Apple Uniform Type Identifier hint to the receiver; any unknown extension falls back to `public.data` and still transfers normally.

Only the following filesystem objects are refused, plus one send-level name collision rule:

| Refused object | Examples | Result | Client warning |
|---|---|---|---|
| Directory, package, or bundle | any folder, `.app`, `.pvt`, `.photoslibrary`, `.rtfd`, `.bundle`, `.framework`, `.plugin`, `.kext`, `.xcodeproj`, `.xcworkspace`, `.playground`, `.dSYM`, `.xcassets`, `.lproj`, directory-shaped `.pkg` | `not_a_file` | Cannot send folders directly |
| Directory reached through a junction or directory symlink | a junction such as `dir-junction` | `not_a_file` | Same as above |
| Missing or moved path | deleted download, renamed file, unreachable network path | `not_a_file` | Cannot send this file |
| Non-regular filesystem object | `\\.\NUL`, `CON`, `NUL`, `COM1`, `LPT1`, `\\.\pipe\…`, alternate data stream `file.txt:stream`, invalid path with NUL character | `not_a_file` | Cannot send this file |
| Two selected files with the same base name (case-insensitive) | `a\same.txt` + `b\same.txt` | `same_name` | Cannot send files with the same name together |

The last row is a naming collision, not a file-type restriction. Directory-shaped bundles appear as directories on Windows and cannot be sent as a single item; **flat** `.pkg`, `.zip`, `.dmg`, and `.iso` files are regular files and send normally.

## What is accepted

- Regular files with a known extension, unknown extension, or no extension;
- Empty, read-only, hidden, and system files;
- Windows shortcuts (`.lnk`) as opaque files;
- Long paths (tested at 337+ characters);
- Archives, documents, images, audio, video, installers, and disk images;
- Symbolic links to regular files (sent as the target file's contents; the link itself is not preserved);
- **Web links & shortcuts:** Direct HTTP / HTTPS URLs as well as dragged `.url` / `.webloc` files sent as native web links over AirDrop, LocalSend, and Quick Share (received link cards fetch Bilibili and YouTube titles/thumbnails where available);
- **Clipboard items (`Ctrl+V` or *Paste*):** File lists, screenshots / bitmaps, web URLs, and plain text;
- **Browser-dragged virtual images:** Dragging an image directly from a web browser onto the main panel automatically resolves and stages it for sending.

Common Apple UTI hints:

| Extension | UTI |
|---|---|
| `.jpg`, `.jpeg` | `public.jpeg` |
| `.png` | `public.png` |
| `.heic` | `public.heic` |
| `.gif` | `com.compuserve.gif` |
| `.mov` | `com.apple.quicktime-movie` |
| `.mp4` | `public.mpeg-4` |
| `.m4v` | `com.apple.m4v-video` |
| `.mp3` | `public.mp3` |
| `.pdf` | `com.adobe.pdf` |
| `.txt` | `public.plain-text` |
| `.zip` | `public.zip-archive` |
| anything else | `public.data` |

`public.data` is still transferable. iOS may save it without an inline preview or open it through a compatible app; that is a receiver UX limit, not a sender restriction.

## Receiving, sorting, and clipboard behavior

- **Auto-sort by file type:** Enable *Sort by file type* in **Settings → General** to place incoming files automatically into category subfolders (images, videos, audio, documents, archives, etc.).
- **Media format preference:** Choose Compatible (JPEG / H.264) or Original (HEIC / HEVC) with optional automatic sibling JPG creation for HEIC / Live Photos.
- **Plain text & Apple Notes:** Plain text and Apple Notes received via AirDrop are copied automatically to the Windows clipboard.
- **Preserve timestamps:** Optionally keep original file modification timestamps when saving.

## Permissions and locked files

The initial type check does not open the file. A file that cannot be read due to permissions or an exclusive lock from another app fails at send time as `unreadable` and surfaces a clear permission/busy warning rather than being silently skipped.
