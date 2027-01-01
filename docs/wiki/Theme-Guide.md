# 主题制作指南

简体中文 · [English](Theme-Guide-en)

主题只改外观，不会改变功能。**所有字段都可以不写**，没写的地方用默认样子；写错一项只会跳过那一项，其余照常生效。这里的建议都只是建议，喜欢什么就做什么。

## 三种做法

1. **在设置里点**：加装「主题管理器」，打开 **设置 → 常规 → 自定义素材**。点一项，选一张图片，马上生效。第一次修改会另存为“我的主题”，原主题不变。
2. **让 AI 做**：按 [AI 助手 · MCP](MCP) 连接，打开 **允许写入**，然后说“帮我做一个像素风主题”。AI 会直接应用给你看，不满意可以换回原来的。
3. **自己写**：一个 JSON 文件，改名为 `.windroptheme` 就能拖进 **设置 → 常规**。

图片会复制进主题包，删掉原图不影响主题。点 **导出主题包…** 得到一个 `.windroptheme` 文件，可以发给别人，也可以[投稿到商店](Plugins-Store-and-Themes)。照片里的拍摄地点和时间在导入时会去掉。

## 从一个完整例子开始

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

只写 `id` 和一个 `accent` 也是一个主题。想在原有主题上改，就从它的 `theme.json` 开始。

想看一个做完整的例子，可以打开商店里的[像素多巴胺](https://github.com/AybarsBarut/Archura-Windrop/tree/main/themes/pixel-pop)：深浅两套画面、55 个图标、四种表情的小猫，全部写在一个 JSON 里。

## 颜色

写法有四种：`#RRGGBB`、`#AARRGGBB`（带透明度）、`@Accent`（引用本主题的颜色）、`@Accent:0.4`（与背景混合 40%）。

常用名字：`MicaSolid` 窗口、`Card` 卡片、`CardHover` 悬停、`DialogSurface` 对话框、`RadarBg` 雷达、`AccentSubtle` 选中底色、`Text` / `Text2` / `Text3` 三级文字、`Border` / `BorderStrong` / `Frame` 边框、`Success` / `SuccessBg` / `Error`、`Highlight` 正在连接的 Wi-Fi 卡片和请求发送的设备（v3.7.0 之后的版本）。放在 `light.colors` 和 `dark.colors` 里。`Text3` 不能用 `@` 引用。

内容区的底色不能单独写：它是窗口色 `MicaSolid` 混入一部分雷达色 `RadarBg`（浅色 46%，深色 36%）。黄色窗口配粉色雷达，内容区就是桃色。没写 `Highlight` 时，它由窗口色混入 11% 的强调色，两者是对比色时会发灰，这时单独写一个。

`light` 和 `dark` 里也可以写 `shape`、`radar`、`icons`、`art`，让深浅色长得不一样。只写不同的那几项，其余沿用外层。例如深色里只改 `shape.card.borderColor`，让卡片退后、按钮更亮。

## 形状 `shape`

可以分别设置：`card` 卡片、`plate` 导航选中块、`button` 按钮、`input` 输入框、`popup` 弹窗、`toggle` 开关、`thumb` 开关滑块、`chip` 小标签、`progress` 进度条、`avatar` 设备圆、`hub` 雷达中心、`dot` 状态点。`all` 一次设置全部。

| 字段 | 值 |
| --- | --- |
| `radius` | 0–48 |
| `corner` | `"step"` |
| `step`, `steps` | 1–8, 1–5 |
| `border` | 0–8, `[l, t, r, b]` |
| `borderColor`, `fill` | colour |
| `shadow` | `{ "x", "y", "blur", "spread", "color", "opacity" }` |

`"corner": "step"` 是像素阶梯角，`step` 是每一级的大小，`steps` 是级数。`blur` 为 0 就是硬阴影。用户在设置里调过卡片圆角时，以用户的为准。阶梯角配半透明底色会透出底下的层，用不透明的颜色更干净。

阶梯画在控件外面，会往外多占 `step × steps` 像素，它本身就是描边。卡片之间约 13 像素，按钮之间约 8 像素，描边和阴影加起来别超过这个间距，否则会连成一片。卡片建议 `step` 2、`steps` 1、`border` 2。

标题栏的 windrop 字标会自动跟着 `shape.card` 的粗细走：边框、阶梯和硬阴影加起来 1 像素以内用细字标，4 像素起用粗字标，中间按比例过渡，不用另外设置。

`fill` 会盖住控件原来的底色，包括悬停和选中的颜色，一般只用在 `card`、`input` 这类底色不变的部件上。

## 雷达 `radar`

`shape`：`circle` `square` `diamond` `hexagon` `octagon`。`line`：`solid` `dashed` `dotted` `pixel` `none`。另有 `rings`（0–5 圈）、`width`、`opacity`、`color`、`fill`、`fillOpacity`、`pulse`（是否呼吸）、`hubSize`（16–96）、`hubDisc`（中心是否有底盘）。

## 图片 `art`

| 位置 | 用在哪里 |
| --- | --- |
| `windowBackground` | 整个窗口的背景 |
| `radarBackground` | 雷达卡片的背景 |
| `hub.idle` / `empty` / `transferring` / `done` | 雷达中心：平时、没有设备、传输中、完成。没写的状态用 `idle` |
| `avatarFrame` | 套在设备圆外面的框，中间留透明。画布是 62 像素见方，设备圆占中间 50 像素，画成 31×31 正好放大两倍 |
| `brandMark` | 程序标志；换成图片时，主窗口把它放在字标前面 |
| `devices.desktop` / `laptop` / `tablet` / `phone` | 设备图标 |

一张图可以写成文件名 `"assets/bg.png"`、`images` 里的名字、`data:image/png;base64,…`，或者直接画。需要更多控制时写成对象：`{ "src": "assets/bg.png", "fit": "cover", "opacity": 0.3 }`。

- `fit`：`cover` 铺满、`contain` 完整显示、`fill` 拉伸、`tile` 平铺。
- `pixelated`：放大后保持硬边。64 像素以内的图默认开启。
- `tint`：`true` 时染成图标本来的颜色。

背景太花会影响看字，把 `opacity` 调低，或者让 `Card` 保持不透明。

平铺的小图案：颜色只比底色亮或暗一点，画布用 64×64 或 96×96，图案错开放，重复就不明显。标题和导航文字直接压在 `windowBackground` 上，雷达里的设备名压在 `radarBackground` 上。

## 直接画像素图 `images`

`rows` 每个字符是一个像素，`palette` 说明每个字符的颜色，最大 96×96。`.` 和空格是透明的。颜色写 `@icon` 会跟着图标的状态变色；`palette` 里没有的字符也是这样。

像素图会放大整数倍显示。让各处的“一个像素”一样大，画面才整齐：图标 10×10、设备框 31×31、中心图 32×32（`hubSize` 设 64）时，一个像素都是 2，和 `step` 2 的阶梯角一致。

图标想要贴纸效果，就把线条围住的空白填成 `@Card`：

```json
"home": {
  "rows": ["....xx....", "...xxxx...", "..xxffxx..", ".xxffffxx.", "xxffffffxx", ".xffffffx.", ".xffxxffx.", ".xffxxffx.", ".xffxxffx.", ".xxxxxxxx."],
  "palette": { "f": "@Card" }
}
```

## 图标 `icons`

名字对应一张图：`"icons": { "settings": "gear" }`。`iconScale`（0.5–2）统一调大小。可用的名字：

`home` `settings` `network` `account` `share` `plugins` `store` `info` `assistant` `desktop` `laptop` `tablet` `phone` `history` `wifi` `wifiGood` `wifiFair` `wifiWeak` `send` `close` `cancel` `check` `star` `starOutline` `warning` `down` `up` `menu` `moon` `sun` `folder` `note` `chart` `cloud` `tools` `speed` `file` `download` `link` `copy` `add` `radar` `list` `grid` `lock` `open` `package` `log` `library` `feedback` `document` `radioOn` `radioOff`

图标画成 10×10 时大小最统一，正好放大两倍。其他图标可以用它在 Segoe Fluent Icons 里的四位编码，例如 `"e713"`。没有画的图标会继续用系统字体，和像素图标混在一起很显眼，最好把上面的名字都画上，再加 `"e72b"`（返回）和 `"e81e"`（第三方声明）。

## 文字和动画

- `text.font`：`"fonts/My.ttf#My Font"`（放进包里）或已安装的字体名。`text.scale`：0.85–1.2。用户在设置里选过字体时，以用户的为准。只打包你有权分发的字体。
- `motion.style`：`off` 关闭，`steps` 一格一格地动（配 `steps` 2–24）。`speed` 1–4 倍速，`pulse` 0.25–4 倍呼吸速度。

## 布局

`layout` 可以换导航栏位置、区块顺序、网格列数和疏密，见 [THEMES.md](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/THEMES.md)。

## 打包和检查

有图片或字体时，把 `theme.json`、`assets/`、`fonts/` 直接放在 ZIP 最外层，改名为 `.windroptheme`。整包 16 MB 以内，单张图 4 MB，单个字体 12 MB。

```powershell
windrop.exe --validate-theme my-pixel.windroptheme
windrop.exe --demo --theme=my-pixel.windroptheme
```

第一条列出会被跳过的内容，第二条用演示数据打开，不影响正在运行的 windrop。第二条后面还可以加：`--dark` 深色、`--empty` 没有设备、`--receiving` 接收中、`--list` / `--grid` 列表和网格、`--settings`、`--history`、`--wifi`、`--modules` 插件页、`--store` 商店页。

## 上架到商店

在 [windrop-store](https://github.com/AybarsBarut/Archura-Windrop) 提 PR，新增 `themes/<id>/`，里面放 `<id>.windroptheme` 和一张 `preview.png`。`theme.json` 要写 `author` 和 `version`。完整要求见商店的 README。

## 几条经验

- 先定三种颜色：底色、卡片、强调色。其余从它们调出来。
- 正文和底色的对比度到 4.5 会好读很多。
- 想要风格明显，先改 `shape`、`radar` 和中心图，它们比颜色更抓眼。
- 深色和浅色都看一眼，再看看设置页和对话框。深色不必只是浅色的反色，可以换一套画面。
- 中心图的四种状态（平时、没有设备、传输中、完成）画出区别，主题会生动很多。
- 不要在标题栏下面加彩条，也不要在卡片和对话框左边加竖条。
