# Theme guide

[简体中文](Theme-Guide) · English

A theme changes looks, never behaviour. **Every field is optional.** Anything left out keeps its default look, and a field that cannot be read is skipped on its own while the rest still applies. The advice here is only advice: make what you like.

## Three ways to make one

1. **In Settings**: add the Themes module, then open **Settings → General → Custom art**. Click an item and pick a picture; it applies at once. The first change is saved as a copy called "My theme".
2. **With an AI assistant**: connect it as described in [AI assistant · MCP](MCP-en), turn on **Allow changes**, and ask for the style you want.
3. **By hand**: write one JSON file, name it `.windroptheme`, and drop it into **Settings → General**.

Pictures are copied into the theme, so the originals can be deleted. **Export theme…** gives you one `.windroptheme` file to share or to [send to the store](Plugins-Store-and-Themes-en). The place and time stored in photos are removed on import.

## For an AI assistant

1. Ask what mood the user wants only if they gave no hint. Otherwise start.
2. Call `theme_list`, and `theme_get` when changing an existing theme.
3. Write the theme. Be bold: use `shape`, `radar`, `motion` and drawings, not colours alone. Draw pictures as text in `images`; a request holds at most 64 KB.
4. Call `theme_check`. Its notes and contrast numbers are advice, so fix what matters and keep deliberate choices.
5. Call `theme_apply`. The user sees it at once. Ask what to change, then apply again with the same `id`. Files the user imported stay as long as the theme still mentions them.
6. To go back, call `theme_select` with the `previous` id.

Without write permission, give the user the JSON to save as a `.windroptheme` file.

## Start from a complete example

```json
{
  "schemaVersion": 3,
  "id": "my-pixel",
  "name": { "zh": "我的像素", "en": "My pixel" },
  "accent": { "light": "#2A3BE0", "dark": "#FF6BB5" },
  "light": { "colors": { "MicaSolid": "#FFE45E", "Card": "#FFFFFF", "RadarBg": "#FFBFE0", "Text": "#24103F", "Frame": "#24103F" } },
  "dark":  { "colors": { "MicaSolid": "#1B0F38", "Card": "#2A1A52", "RadarBg": "#14204F", "Text": "#FFF8E0", "Frame": "#28D9FF" } },
  "shape": {
    "all": { "corner": "step", "step": 2, "steps": 2 },
    "card": { "shadow": { "x": 4, "y": 4, "color": "@Frame" } }
  },
  "radar": { "shape": "octagon", "line": "pixel", "rings": 3 },
  "motion": { "style": "steps", "steps": 6 },
  "images": {
    "heart": {
      "rows": [".xx.xx.", "xxxxxxx", "xxxxxxx", ".xxxxx.", "..xxx..", "...x..."],
      "palette": { "x": "#FF3D94" }
    }
  },
  "icons": { "star": "heart" },
  "art": { "hub": { "idle": "heart" }, "windowBackground": { "src": "assets/bg.png", "opacity": 0.3 } }
}
```

An `id` and one `accent` already make a theme. To change an existing theme, start from its `theme.json`.

For a finished example, open [Pixel Pop](https://github.com/AybarsBarut/Archura-Windrop/tree/main/themes/pixel-pop) in the store: separate art for light and dark, 55 icons and a cat with four expressions, all in one JSON file.

## Colours

Four forms: `#RRGGBB`, `#AARRGGBB` (with opacity), `@Accent` (a colour of this theme) and `@Accent:0.4` (40% mixed into the background).

Common names: `MicaSolid` window, `Card`, `CardHover`, `DialogSurface`, `RadarBg` radar, `AccentSubtle` selection, `Text` / `Text2` / `Text3`, `Border` / `BorderStrong` / `Frame` outlines, `Success` / `SuccessBg` / `Error`. Put them in `light.colors` and `dark.colors`. `Text3` cannot be referenced with `@`.

`light` and `dark` may also hold their own `shape`, `radar`, `icons` and `art`. Write only what differs; the rest comes from the outer level. For example, change just `shape.card.borderColor` in `dark` to let cards step back while buttons stay bright.

The page colour cannot be set by itself. It is the window colour `MicaSolid` with some of `RadarBg` mixed in (46% in light, 36% in dark), so a yellow window with a pink radar gives a peach page. `Highlight` colours the connected Wi-Fi card and a device that is asking to send (versions after v3.7.0). Without it, the client mixes 11% of the accent into the window colour, which turns muddy when the two are opposites; set it in that case.

## Shapes: `shape`

Parts: `card`, `plate` (selected navigation item), `button`, `input`, `popup`, `toggle`, `thumb` (the knob of a toggle), `chip` (small labels), `progress`, `avatar` (device circles), `hub` (radar centre), `dot` (status dots). `all` sets every part at once.

| Field | Value |
| --- | --- |
| `radius` | 0–48 |
| `corner` | `"step"` |
| `step`, `steps` | 1–8, 1–5 |
| `border` | 0–8, `[l, t, r, b]` |
| `borderColor`, `fill` | colour |
| `shadow` | `{ "x", "y", "blur", "spread", "color", "opacity" }` |

`"corner": "step"` makes pixel stairs: `step` is the size of one stair, `steps` how many. A `blur` of 0 gives a hard shadow. A card corner the user set in Settings wins over the theme. Stairs look cleanest on opaque colours, because a translucent fill shows the layers under it.

Stairs are drawn outside the control and take up `step × steps` more pixels, so they already form an outline. Cards are about 13 pixels apart and buttons about 8: keep outline plus shadow below that or neighbours will touch. A good start for cards is `step` 2, `steps` 1, `border` 2.

The windrop wordmark in the title bar follows the weight of `shape.card` by itself: thin while border, stairs and hard shadow add up to 1 pixel or less, bold from 4 pixels on, and in proportion between. There is nothing to set.

`fill` covers the control's own background, including its hover and selected colours. Use it on parts whose background never changes, such as `card` and `input`.

## Radar: `radar`

`shape`: `circle` `square` `diamond` `hexagon` `octagon`. `line`: `solid` `dashed` `dotted` `pixel` `none`. Also `rings` (0–5), `width`, `opacity`, `color`, `fill`, `fillOpacity`, `pulse` (breathing on or off), `hubSize` (16–96) and `hubDisc` (a disc behind the centre picture).

## Pictures: `art`

| Slot | Where |
| --- | --- |
| `windowBackground` | Behind the whole window |
| `radarBackground` | Inside the radar card |
| `hub.idle` / `empty` / `transferring` / `done` | Radar centre: normal, no devices, during a transfer, finished. Missing states use `idle` |
| `avatarFrame` | Around device circles; leave the middle transparent. The canvas is 62 pixels square with the 50 pixel circle in the middle, so a 31×31 drawing is shown at exactly twice its size |
| `brandMark` | The app mark; the main window shows a picture in front of the wordmark |
| `devices.desktop` / `laptop` / `tablet` / `phone` | Device icons |

A picture is a file name such as `"assets/bg.png"`, a name in `images`, `data:image/png;base64,…`, or a drawing written in place. For more control use an object: `{ "src": "assets/bg.png", "fit": "cover", "opacity": 0.3 }`.

- `fit`: `cover`, `contain`, `fill` (stretch) or `tile`.
- `pixelated`: keep hard edges when enlarged. On by default up to 64 pixels.
- `tint`: `true` recolours the picture like the icon it replaces.

A busy background makes text harder to read. Lower its `opacity` or keep `Card` opaque.

For a tiled pattern, stay just a little lighter or darker than the ground, use a 64×64 or 96×96 canvas and scatter the shapes so the repeat does not show. Headings and navigation labels sit directly on `windowBackground`, device names on `radarBackground`.

## Drawing pixel art: `images`

Each character in `rows` is one pixel and `palette` gives its colour, up to 96×96. `.` and space are transparent. The colour `@icon` follows the state of the icon; so does any character missing from `palette`.

Drawings are enlarged by whole numbers. The result looks tidy when one drawn pixel has the same size everywhere: icons at 10×10, the device frame at 31×31 and the centre picture at 32×32 (with `hubSize` 64) all use 2 pixels, the same as corners with `step` 2.

For sticker-like icons, fill the space inside the outline with `@Card`:

```json
"home": {
  "rows": ["....xx....", "...xxxx...", "..xxffxx..", ".xxffffxx.", "xxffffffxx", ".xffffffx.", ".xffxxffx.", ".xffxxffx.", ".xffxxffx.", ".xxxxxxxx."],
  "palette": { "f": "@Card" }
}
```

## Icons: `icons`

Map a name to a picture: `"icons": { "settings": "gear" }`. `iconScale` (0.5–2) resizes them all. Names:

`home` `settings` `network` `account` `share` `plugins` `store` `info` `assistant` `desktop` `laptop` `tablet` `phone` `history` `wifi` `wifiGood` `wifiFair` `wifiWeak` `send` `close` `cancel` `check` `star` `starOutline` `warning` `down` `up` `menu` `moon` `sun` `folder` `note` `chart` `cloud` `tools` `speed` `file` `download` `link` `copy` `add` `radar` `list` `grid` `lock` `open` `package` `log` `library` `feedback` `document` `radioOn` `radioOff`

Draw icons on a 10×10 grid for an even size: they are shown at exactly twice that. Any other icon can be named by its four-digit code in Segoe Fluent Icons, such as `"e713"`. An icon you do not draw keeps the system font and stands out next to pixel art, so it is best to draw every name above, plus `"e72b"` (back) and `"e81e"` (third-party notices).

## Text and motion

- `text.font`: `"fonts/My.ttf#My Font"` for a bundled file, or the name of an installed font. `text.scale`: 0.85–1.2. A font the user chose in Settings wins. Bundle only fonts you may redistribute.
- `motion.style`: `off`, or `steps` for frame-by-frame movement (with `steps` 2–24). `speed` is 1–4 times, `pulse` 0.25–4 times.

## Layout

`layout` moves the navigation and sections and sets grid columns and density. See [THEMES.md](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/THEMES.md).

## Pack and check

With pictures or fonts, put `theme.json`, `assets/` and `fonts/` at the top level of a ZIP and rename it to `.windroptheme`. Limits: 16 MB for the pack, 4 MB for a picture, 12 MB for a font.

```powershell
windrop.exe --validate-theme my-pixel.windroptheme
windrop.exe --demo --theme=my-pixel.windroptheme
```

The first lists what would be skipped. The second opens demo data and leaves a running windrop alone. It also takes `--dark`, `--empty` (no devices), `--receiving`, `--list` / `--grid`, `--settings`, `--history`, `--wifi`, `--modules` and `--store`.

## Put it in the store

Send a pull request to [windrop-store](https://github.com/AybarsBarut/Archura-Windrop) that adds `themes/<id>/` with `<id>.windroptheme` and a `preview.png`. `theme.json` needs an `author` and a `version`. The store's README has the full requirements.

## What tends to work

- Pick three colours first: window, card and accent. Derive the rest.
- Body text is much easier to read from a contrast of 4.5.
- For a strong style, change `shape`, `radar` and the centre picture before fine-tuning colours.
- Look at light and dark, then at Settings and a dialog. Dark does not have to be light with the colours inverted; it can be a scene of its own.
- Give the four centre pictures (normal, no devices, transferring, finished) different expressions. It makes a theme feel alive.
- Leave out coloured strips under the title bar and bars down the side of cards and dialogs.
