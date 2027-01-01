# Theme packs on the Rust + GPUI desktop (`.windroptheme`)

**v3.3.4+ (Rust + GPUI Stable):** `.windroptheme` packs use the same validator. GPUI natively reads supported palette tokens (light/dark accents, surfaces, borders, text), window backdrop materials (`mica`, `tabbed` / Mica Alt, `acrylic`, `solid`), geometry tokens (such as card corner radius, also adjustable live in **Settings → General**, along with the built-in **UI font selector**), and declarative window layout options (`layout`) from v1/v2/v3 manifests.

**Start with the theme guide: [中文](wiki/Theme-Guide.md) · [English](wiki/Theme-Guide-en.md).** It covers shapes, pictures, icons, radar, font, motion, importing art in Settings and making themes with an AI assistant. This page keeps the `layout` reference and notes on older builds.

GPUI does **not** execute legacy WPF `styles.xaml` or experimental WebView2 `styles.css`. Keep colors, materials, geometry, and `layout` in `theme.json` for portable, zero-code themes that work cleanly across releases without requiring executable permissions. The CSS and WPF notes below are kept for reference with legacy `v3.2.x` builds.

> **中文提示（`v3.3.4+` GPUI 正式版）**：GPUI 客户端会直接复用现有 `.windroptheme`（v1/v2/v3）中的配色、窗口材质（Mica / Mica Alt / Acrylic / 纯色）、几何圆角与声明式布局（`layout`）设置，但**不再执行旧版 WPF 的 `styles.xaml` 或早期 WebView 试验版的 `styles.css`**。卡片圆角和界面字体也可以在 **设置 → 常规** 中实时调整。

```json
{
  "schemaVersion": 3,
  "id": "lagoon",
  "name": { "en": "Lagoon", "zh": "海湾" },
  "accent": { "light": "#10776D", "dark": "#75D6C7" },
  "layout": {
    "rail": "top",
    "header": "top",
    "sections": ["files", "nearby", "recent"],
    "gridColumns": "auto",
    "density": "compact"
  }
}
```

## Declarative layout options (`layout`, GPUI)

Themes can customize the main window's structure through an optional `layout` object in `theme.json` while keeping every built-in interaction intact (no custom scripts or button hijacking):

| Field | Values | Default | Effect |
|---|---|---|---|
| `rail` | `"left"` \| `"right"` \| `"top"` \| `"bottom"` | `"left"` | Places the navigation rail on the left, right, top bar, or bottom bar. |
| `header` | `"top"` \| `"bottom"` | `"top"` | Places the main window title bar (and its drag region, wordmark, and menu) at the top or bottom edge. |
| `sections` | Array of `"nearby"`, `"files"`, `"recent"` (1–3 unique items) | `["nearby", "files", "recent"]` | Reorders the main panel sections (any omitted section is appended in default order so no feature is hidden). |
| `gridColumns` | `1` \| `2` \| `3` \| `4` \| `"auto"` | `2` | Sets the number of columns in Grid device view (`"auto"` adapts to panel width; fixed values clamp safely on narrow windows). |
| `density` | `"compact"` \| `"comfortable"` \| `"spacious"` | `"comfortable"` | Adjusts card/row heights and spacing across the device list, grid, and main sections. |

> **布局字段说明（中文）**：在 `theme.json` 中添加可选的 `layout` 对象即可声明式调整 GPUI 主窗口布局：`rail` 控制导航栏位置（`left` / `right` / `top` / `bottom`），`header` 控制标题栏在顶部或底部（`top` / `bottom`），`sections` 调整主面板「附近设备 / 拖拽暂存区 / 最近传输」的先后顺序（始终保留全部默认交互），`gridColumns` 控制网格视图列数（`1`–`4` 或 `"auto"`），`density` 调整紧凑度（`compact` / `comfortable` / `spacious`）。主题仍保持纯数据、无代码执行，与 `.windropplugin` 沙盒插件分离管理。

```powershell
windrop.exe --validate-theme lagoon.windroptheme
windrop.exe --demo --theme=lagoon.windroptheme
```

## Experimental WebView CSS reference (retired pre-GPUI branch)

Earlier pre-GPUI experimental builds accepted an optional `styles.css` (`schemaVersion: 3`) with `.nd-` selectors, `url(nd-theme://assets/example.png)`, and document-local `metrics.uiFont` (`font://Display.ttf#Display`) validated by [packs.rs](../rust/crates/windrop-desktop/src/desktop/packs.rs). These CSS rules are ignored on GPUI.

## Legacy pack reference (WPF only)

Every theme in windrop — **all 9 built-in themes** (`system`, `colourful`, `blue`, `indigo`, `teal`, `rose`, `ink`, `comic`, **`macos`**) and every user-installed theme — runs through the same **Theme Pack v2** engine ([`app/client/Theme.cs`](../app/client/Theme.cs) + [`app/client/ThemeXamlSandbox.cs`](../app/client/ThemeXamlSandbox.cs)).

## Installing a theme

1. **Drag and drop**:
   - Drag any `.windroptheme` file (single JSON or ZIP theme pack) into **Settings → General** — windrop validates, installs, and applies it immediately.
   - Or drag it onto the **main panel** or **Finder window** background — windrop prompts to confirm before installing. (Dropping onto a peer device still sends the file normally.)
2. **Import & manage**:
   - Use **Import theme…** and **Themes folder** (`%LocalAppData%\windrop\themes\`) in **Settings → General**, or right-click / click **Remove theme** on any custom swatch.

## What a `.windroptheme` pack can customize

A `.windroptheme` file can be either a **single UTF-8 JSON file** (<= 256 KB) or a **ZIP archive renamed to `.windroptheme`** (<= 16 MB):

```
my-theme.windroptheme (ZIP)
├── theme.json            # Manifest: colors, light/dark modes, chrome, geometry, art slots
├── styles.xaml           # Optional sandboxed WPF ResourceDictionary overriding ANY control or menu
├── assets/               # Optional PNG/JPG/WEBP/GIF/BMP/ICO art (backgrounds, logos, hub, device icons)
└── fonts/                # Optional .ttf / .otf fonts
```

- **Window chrome (`chrome`)**: `titleBar` (`"windows"` | `"macos"` traffic lights), `backdrop` (`"mica"` | `"acrylic"` frosted blur | `"tabbed"` | `"solid"`), `corners` (`"round"` | `"roundSmall"` | `"square"`).
- **Parametric geometry (`geometry`)**: corner radii (`cardRadius`, `buttonRadius`, `dialogRadius`, `popupRadius`, `inputRadius`, `segmentRadius`, `menuItemRadius`) and paddings/borders.
- **Custom art slots (`art`) & image brushes**: replace the brand mark, radar hub icon, per-device icons (`phone`, `tablet`, `laptop`, `desktop`, `default`), window background, and radar artwork via `asset://...`.
- **Sandboxed `styles.xaml`**: override any control or menu style (`WinCard`, `WinButton`, `WinPrimary`, `WinToggle`, `Pivot`, `Segment`, `SegmentBox`, `ModeCard`, `WinTextBox`, `WinCombo`, `WinContextMenu`, `WinMenuItem`, `TrayMenuPanel`, `TrayMenuItem`, `AskBubble`, `ScrollBar`, `MacTrafficDot`). A strict XML AST whitelist blocks XAML RCE gadgets, external URIs, DTDs, and arbitrary CLR namespaces.

## Authoring with AI or CLI

Connect an assistant to windrop's MCP server and ask for a theme, or invoke the repo's **`create-theme`** skill (`.agents/skills/create-theme/SKILL.md`). Built-in packs in [`app/client/Themes/`](../app/client/Themes/) are good starting points.

```powershell
# List what would be skipped
windrop.exe --validate-theme .\my-theme.windroptheme

# Open demo data with the theme; a running windrop is not affected
windrop.exe --demo --theme=.\my-theme.windroptheme
```
