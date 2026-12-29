# 主题系统设计

本文档描述 Rusk 的主题模型、外部主题加载方式、主题开发工具与迁移计划。

## 1. 目标

- 所有视觉决策收敛为一套语义 token，内置主题、第三方主题、用户覆盖共用一条解析链路。
- 用户可以只写少量差异项覆盖现有主题，也可以在项目内随仓库分发主题。
- 提供一个可视化的主题开发工具，支持热重载、token 浏览与诊断。
- 第一阶段不改变现有外观：内置 `builtin:dark` 必须与当前硬编码色板逐值一致。

不在 v1 范围：按语言/按文件的语法配色、主题市场、图片与阴影类装饰 token。

## 2. 概念与优先级

**主题选择**（决定加载哪个主题）：

1. `--theme-dev <path>`（同时打开 Inspector）；
2. `--theme <name|path>` 命令行参数；
3. `RUSK_THEME` 环境变量；
4. 默认主题 `builtin:dark`。

**名称解析**（同名主题出现在多处时）：

1. 项目目录 `<repo>/.rusk/themes/`；
2. 全局用户目录；
3. 内置主题。

**继承**：主题文件可用 `extends` 继承另一个主题，只覆盖差异项。继承链支持
`builtin:dark`、`builtin:light`、主题名、相对路径，循环或超过 16 层视为错误。

## 3. 目录与发现

| 平台 | 全局主题目录 |
| --- | --- |
| Windows | `%APPDATA%\rusk\themes` |
| macOS | `~/Library/Application Support/rusk/themes` |
| Linux | `$XDG_CONFIG_HOME/rusk/themes`（默认 `~/.config/rusk/themes`） |

- 支持 `.toml` 与 `.json`，同名时 `.toml` 优先。
- 项目目录只扫描仓库根下的 `.rusk/themes/`，不递归。
- `--theme` 传路径时直接加载该文件，不参与名称解析。

## 4. 文件格式

TOML 为主格式；JSON 使用完全相同的键名与结构（JSON 不支持注释）。

### 4.1 通用规则

- `schema = 1` 必填，用于后续兼容迁移。
- 颜色：`#RRGGBB` 或 `#RRGGBBAA`，大小写不敏感。
- 字体：字体族名称字符串；字号/行高/尺寸为数字（逻辑像素）。
- `meta.name` 必填；`meta.author`、`meta.version`、`meta.extends` 可选。
- 未识别的键默认警告并忽略；`rusk theme check --strict` 下视为错误。
- 缺失的键从 `extends` 链与内置默认值补齐。

### 4.2 字段参考

```toml
schema = 1

[meta]
name = "Ocean Night"
author = "you"
version = "0.1.0"
extends = "builtin:dark"

[fonts]
ui_family = "Microsoft YaHei UI"  # 菜单栏/侧栏/状态栏
mono_family = "Consolas"          # 编辑器正文；缺字自动回退
size = 16.0
line_height = 1.5

[metrics]
radius = 6.0
card_radius = 8.0                 # 卡片与浮层面板
sidebar_width = 240.0
content_padding_x = 34.0
content_padding_top = 22.0
content_padding_bottom = 22.0
scrollbar_width = 5.0
scrollbar_gutter = 14.0
scrollbar_min_thumb = 36.0

[colors.shell]
window_bg = "#0e1013"
sidebar_bg = "#14161a"
toolbar_bg = "#121419"
border = "#252830"
text = "#e6e8ed"
muted = "#858ca0"
subtle = "#616978"
accent = "#7aa2f7"
accent_soft = "#7aa2f724"
hover = "#1c1f25"
pressed = "#22262d"
current = "#1f2633"
ink = "#0e1116"                  # 强调色填充上的文字反色

[colors.editor]
background = "#121419"
text = "#dadde3"
bold = "#fbfbfe"
emphasis = "#ccb8fa"
caret = "#7aa2f7"
selection = "#5c8ff24d"
syntax = "#747d8f"
code = "#efb28f"
code_bg = "#efb28f1a"
code_comment = "#7d818c"         # 代码块注释
code_keyword = "#92b4ff"         # 代码块关键字
code_string = "#a8c98c"          # 代码块字符串
code_number = "#e0b083"          # 代码块数字
link = "#85bbfc"
card_bg = "#1b1d22"
card_border = "#2e3138"
rule = "#4a515f"
image = "#bda3f5"
bullet = "#8fb5fb"
quote_bar = "#7aa2f7"
quote_bg = "#668ce00d"
table_header_bg = "#272a31"
table_rule = "#404449"
strike = "#b3b8c2"
highlight = "#e3b34140"          # ==高亮== 文本的背景色
scroll_track = "#ffffff09"
scroll_thumb = "#ffffff21"
scroll_thumb_active = "#7aa2f7bf" # 其余透明度含义与 #RRGGBBAA 一致

# 区域覆盖：全部可选，省略即继承 colors.shell
[colors.sidebar]
background = "#14161a"
text = "#e6e8ed"
muted = "#858ca0"
hover_bg = "#1c1f25"
selected_bg = "#1f2633"
selected_text = "#ffffff"
border = "#252830"

[colors.toolbar]
background = "#121419"
text = "#e6e8ed"
muted = "#616978"
border = "#252830"

[colors.status_bar]
background = "#121419"
text = "#e6e8ed"
muted = "#616978"
accent = "#7aa2f7"
border = "#252830"

[colors.tabs]
background = "#14161a"
text = "#616978"
active_text = "#e6e8ed"
active_bg = "#1f2633"
hover_bg = "#1c1f25"
border = "#252830"

[colors.tree]
background = "#14161a"
text = "#858ca0"
muted = "#616978"
selected_text = "#ffffff"
selected_bg = "#1f2633"
hover_bg = "#1c1f25"

[colors.input]
background = "#1b1d22"
text = "#e6e8ed"
placeholder = "#616978"
border = "#252830"
focus_border = "#7aa2f7"
selection = "#5c8ff24d"

[colors.button]
background = "#1c1f25"
text = "#e6e8ed"
border = "#252830"
hover_bg = "#22262d"
pressed_bg = "#1f2633"
primary_bg = "#7aa2f7"
primary_text = "#0e1116"
primary_hover_bg = "#8fb5fb"
primary_pressed_bg = "#5c8ff2"

# 标题颜色：必须恰好 6 个 level，1..6
[[colors.heading]]
level = 1
color = "#ffe9b0"
```

合并后标题颜色必须覆盖 1..6；同一文件内 `level` 重复或超出 1..6 视为错误。

区域 token 全部是可选覆盖：`None` 时回退到 `colors.shell` 中语义最接近的值。
例如 `[colors.sidebar] background` 为空时使用 `colors.shell.sidebar_bg`，
`[colors.button] primary_bg` 为空时使用 `colors.shell.accent`。因此只改
`colors.shell.accent` 仍会同步影响主按钮、光标与强调色；只有需要让某个区域
独立配色时才写区域 token。

`fonts.ui_family` 与 `fonts.mono_family` 可以省略：省略时使用平台默认字体
（Windows 为 Microsoft YaHei UI / Consolas，其他平台为系统默认 / 等宽回退）。
主题里写的字体族若不存在，运行时静默回退，不视为错误。

### 4.3 与现有常量的对应

| 现有常量 | 主题 token |
| --- | --- |
| 旧版硬编码色板的 `WINDOW_BG`…`INK`（已迁移） | `colors.shell.*` |
| `editor.rs` 的 `BACKGROUND`、`TEXT`、`BOLD`、`EMPHASIS` | `colors.editor.*` |
| `CARET`、`SELECTION`、`SYNTAX`、`CODE`、`CODE_BG`、`LINK` | `colors.editor.*` |
| `CARD_BG`、`CARD_BORDER`、`RULE`、`IMAGE`、`BULLET` | `colors.editor.*` |
| `QUOTE_BAR`、`QUOTE_BG`、`TABLE_HEADER_BG`、`TABLE_RULE`、`STRIKE` | `colors.editor.*` |
| `SCROLL_TRACK`、`SCROLL_THUMB`、`SCROLL_THUMB_ACTIVE` | `colors.editor.scroll_*` |
| `HEADING[6]` | `colors.heading[]` |
| `FONT_SIZE`、行高 1.5 | `fonts.size`、`fonts.line_height` |
| `PAD_X`、`PAD_TOP`、`PAD_BOTTOM` | `metrics.content_padding_*` |
| `SCROLLBAR_WIDTH`、`SCROLLBAR_GUTTER`、`SCROLLBAR_MIN_THUMB` | `metrics.scrollbar_*` |
| 侧栏宽度 240 | `metrics.sidebar_width` |
| 控件圆角 6 / 卡片圆角 8 | `metrics.radius` / `metrics.card_radius` |
| 菜单栏、侧栏、状态栏、标签、文件树、输入框、按钮 | `colors.toolbar`（菜单栏）、`colors.sidebar`、`colors.status_bar`、`colors.tabs`、`colors.tree`、`colors.input`、`colors.button` |

## 5. 解析与校验

1. 读取文件，按扩展名选择 TOML/JSON 解析器；
2. 解析 `extends` 链并合并（子主题覆盖父主题，分组深合并，`colors.heading` 按 level 覆盖）；
3. 语义校验：
   - `schema` 与 `meta.name` 存在；
   - 颜色格式合法；
   - 标题 level 覆盖 1..6；
   - 数值为正且在上限内（字号 8–48，行高 1.0–3.0，侧栏宽 160–480）；
4. 诊断（`theme check --contrast` / Inspector 显示）：
   - 文本/背景、链接/背景、代码/代码底色的 WCAG 对比度不足。
   - 未使用 token、未知键暂不在诊断中报告，未知键按兼容策略忽略。

解析错误包含文件路径、行号（TOML span / JSON 行列）；语义错误包含键路径。
解析失败时保留上一份可用主题，只在状态栏提示。

## 6. 运行时行为

- 启动时解析一次，成功则替换整份 `Theme`，失败则回退 `builtin:dark` 并提示路径与原因。
- 主题切换/热重载只重建样式与文字排版缓存，不改变文档、选区、滚动位置。
- 字体族、字号、行高变化会重新测量文本；`Projected` 的源码映射不重建。
- 热重载：每 500ms 轮询当前主题文件的 mtime；保存方式为“写临时文件再重命名”时也能
  被发现。发现变化后整份重新解析并重建样式，失败则保留当前主题。
- 设置对话框可以关闭自动重载；打开期间暂停轮询，避免外部保存覆盖正在编辑的草稿。
- 开发模式的状态栏显示：`Theme: reloaded` 或 `Theme error: <key>: <message>`。

## 7. CLI

GUI 启动前分流，CLI 路径不会创建窗口。

```powershell
rusk theme list                    # 名称、来源（builtin/project/global）、格式、路径
rusk theme check <path> [--strict] [--contrast]
                                   # 校验文件；--contrast 查对比度，--strict 警告即失败
rusk theme new <name> [--format toml|json] [--extends builtin:dark] [--dir <path>]
                                   # 生成主题模板到全局目录（--dir 可改）
rusk theme schema [--format json]  # 输出 JSON Schema 到 stdout
rusk --theme <name|path>           # 启动并应用主题（名称或文件路径）
rusk --theme-dev <path>            # 启动、应用该主题并打开 Inspector
rusk --theme-studio [--theme ...]  # 独立主题工作台窗口（菜单入口会自动调用）
rusk --theme-lab [--theme ...]     # 浏览器主题实验室（本地 HTTP 服务 + 页面）
```

约定：退出码 `0` 成功，`1` 校验失败，`2` 用法错误或找不到主题/文件；诊断输出到 stderr，
Schema 输出到 stdout。

- `theme list` 会同时列出内置的 `Rusk Dark` 与 `Rusk Light`，以及项目/全局目录中的主题。
- `theme check --contrast` 输出 WCAG 对比度警告；`--strict` 会让警告以退出码 `1` 结束。
- `theme new` 默认写入全局主题目录，文件名为名称的 slug（如 `Ocean Night` → `ocean-night.toml`）；
  `--extends` 默认 `builtin:dark`，可用 `builtin:light` 或其他主题名。
  生成的 TOML 带注释与常用分组，但不强制写入颜色值，避免继承浅色主题时覆盖出低对比度。
  `--format json` 生成等价 JSON，并加 `"$schema": "theme.schema.json"`。
- `theme schema` 输出 crate 内嵌的 `crates/theme/theme.schema.json`，可保存到主题目录供编辑器补全。

## 8. 应用内面板

### 8.1 设置（Settings）

菜单栏「文件 → 设置…」打开。

设置是一个**居中的模态对话框**，左侧是分类（主题 / 字体 / 外观 / 行为），右侧是
当前分类的详情，底部是保存操作。对话框使用与主界面、主题工作台完全相同的主题
token（背景、文字、边框、圆角、字体），因此不会出现系统原生控件与深色界面割裂的
问题。打开期间文档和菜单输入被忽略，关闭后对话框消失。

对话框包含：

- **主题与字体**：内置深/浅色与磁盘主题列表、界面/编辑器字体、字号、行高；
  字体按钮调用操作系统原生字体对话框；
- **外观与编辑器**：侧栏宽度、控件/卡片圆角、内容与顶部边距；
- **自动重载与启动**：自动重载开关、立即重载；
- **主题目录与文件**：项目/全局目录、当前主题文件；
- **保存**：保存到当前文件（无文件时写入全局目录）、另存为、保存到项目目录或全局目录；
- **打开主题工作台**：启动独立工作台进程。

对话框内的修改即时应用到当前主题；关闭或「还原」会丢弃未保存的草稿。

### 8.2 主题工作台（Theme Studio）

菜单栏「主题 → 主题工作台…」打开。

主题工作台运行在**独立的窗口/进程**中，主窗口继续显示正式文档，不会把主题
开发预览混入正式文档。工作台包含：

- 左侧提供两个页签：
  - 「文档预览」：左侧是只读示例文档，内容覆盖全部支持的 Markdown 语法（标题 1–6、
    强调、删除线、代码、链接、图片、数学公式、脚注、表格、引用、列表、任务列表、
    HTML、分割线、Front Matter 等）；右侧是「Markdown 节点映射」列表，逐项展示
    标题 1–6、正文、粗体、强调、删除线、行内代码、链接、引用、列表、表格、图片、
    分隔线。点击某个节点，右侧 token 列表只显示控制该样式的颜色，再次点击取消；
  - 「界面映射」：用实时主题绘制一个微缩界面（菜单栏、侧栏、标签、文件树、
    正文、输入框、按钮、状态栏）。点击图中区域或下方区域标签，右侧 token
    列表只显示该界面对应的颜色，再次点击取消，解决「token 名与界面对不上」的问题；
- 右侧是 Figma 式的属性检查器，分两个页签：
  - 「样式」：点击组件名（带 `▾`）展开组件列表，也可直接点击左侧映射选中组件，
    映射会同步高亮当前组件。检查器只显示该组件真正拥有的属性：
    「填充 / 文字 / 描边 / 圆角」，以及侧栏的「宽度」、编辑器的「边距 / 滚动条 /
    字号 / 行高」。属性行右对齐，颜色为「色块 + 十六进制输入」，数值支持 `−` / `+`
    步进和直接输入；单项 `↺` 还原，组件级「还原颜色」清除该组件的颜色覆盖；
  - 「颜色 Token」：按分组编辑全部颜色 token，并随左侧页签自动收敛范围：
    「文档预览」只显示 `editor / heading`（选中 Markdown 节点时进一步收敛到具体
    token），「界面映射」只显示 `shell / sidebar / toolbar / status_bar / tabs /
    tree / input / button`；点击映射中的编辑器/标题区域会自动切到文档页签；
- 颜色行显示色块、用途说明和十六进制输入框；输入合法 `#RRGGBB[AA]` 后即时应用；
- Windows 下颜色行还提供「…」按钮，用系统原生颜色对话框选色；
- 区域 token 右侧的 `↺` 清除覆盖，回退到 `shell` 继承值；
- 支持搜索 token 名、分组名或中文说明，并显示对比度诊断；
- 保存时写出完整主题（`extends` 会被移除），主窗口通过热重载应用新主题。

关闭工作台窗口不会改动正式文档；未保存的修改只存在于该工作台进程内。
所有错误只显示在工作台/状态栏，不 panic、不覆盖当前可用主题。

### 8.3 主题实验室（Theme Lab，浏览器）

菜单栏「主题 → 主题实验室（浏览器）…」打开，也可用 `--theme-lab` 启动。

实验室不生成静态 HTML 文件，而是在进程内启动一个只监听 `127.0.0.1`（随机端口）的
HTTP 服务，再用系统浏览器打开页面：

- 页面地址带一次性 token，所有接口都校验该 token；存在 `Origin` 头时必须指向
  loopback，否则返回 `403`。请求体上限 256 KiB。
- `GET /api/theme` 返回当前主题名、文件路径、CSS 变量、完整声明式样式表与 token 清单；
  `POST /api/preview` 解析样式表并推送预览；`POST /api/save` 校验后写出完整 TOML；
  `POST /api/validate` 只诊断；`POST /api/reset` 回到实验室启动时的主题。
- 页面为三栏：左侧图层（窗口 / 菜单栏 / 侧栏 / 标签 / 文件树 / 编辑器 / 代码块 /
  设置弹窗 / 状态栏，点击高亮对应区域）；中间是用当前主题实时绘制的应用外壳、设置
  弹窗与 Markdown 样例；右侧是 token 检查器（颜色与数值）和可编辑的 CSS 样式表。
- token 以 `--` 开头的 CSS 变量暴露：`shell.window_bg` → `--shell-window-bg`，
  点号与下划线统一换成连字符；颜色为 `#RRGGBB[AA]`，度量与字号/行高为数值（可带
  `px`）。未知变量只警告不静默丢弃；非法颜色或越界数值报错并保留上一个值。
- 预览通过通道回到应用主线程，用与设置面板相同的主题应用路径即时生效，
  **不写文件**；只有「保存 TOML」才落盘。实验室打开时若没有当前主题文件，会写入
  项目主题目录（无项目时写入全局目录），并移除 `extends` 以保证文件自包含。
- 第一阶段只映射全部颜色 token 与现有度量/字体（圆角、卡片圆角、侧栏宽度、内容
  边距、滚动条尺寸、字号、行高）。按组件的边框/内边距/阴影等任意 CSS 布局映射留待
  主题 schema v2。
- 关闭实验室仍以原生工作台为准；两者可以并存，错误只写入状态栏，不会 panic 或覆盖
  当前可用主题。

### 8.4 Inspector

`--theme-dev <path>` 仍会打开只读 Inspector：分组显示当前 token、点击复制
token 名，并显示对比度警告；保存主题文件后自动热重载。

## 9. 代码结构

```
crates/theme/            # 不依赖 GUI
  src/lib.rs             # 对外 API：Theme、load、list、validate、schema
  src/model.rs           # token 结构体与默认值（内置 dark / light）
  src/loader.rs          # TOML/JSON 解析、extends 合并、错误类型
  src/metrics.rs         # 对比度诊断
  src/schema.rs          # 内嵌 theme.schema.json

crates/native/
  src/theme_ui.rs        # Theme -> Direct2D 颜色 / 字体与尺寸的转换与缓存
  src/theme_fields.rs    # 可编辑颜色 token 的读写与区域回退
  src/inspector.rs       # 只读 Theme Inspector
  src/app.rs             # 设置对话框（主题 token 渲染）与主界面主题应用
  src/studio.rs          # 独立主题工作台窗口（只读示例 + token 编辑）
  src/theme_lab/         # 浏览器主题实验室：CSS 变量映射、loopback 服务、内嵌页面
  src/platform.rs        # 系统原生颜色/字体对话框
  src/cli.rs             # theme 子命令与启动参数解析
  assets/theme-lab.html  # 内嵌主题实验室页面
```

- `crates/theme` 只依赖 `serde`、`toml`、`serde_json`，可在无 GUI 环境下测试与发布。
- 原生外壳不含硬编码色板，绘制从当前 `Theme` 解析语义颜色；主题变化时重建样式与排版缓存。
- `view` 只通过 `Palette` 读取颜色，不直接依赖具体绘制后端。

## 10. 迁移阶段与验收

1. **模型落地**：新增 `crates/theme`，`builtin:dark` 按现有常量逐值写入；界面全量改读；
   验收：截图与改造前一致，现有测试全绿，新增解析/合并/默认值测试。
2. **加载链路**：双格式、目录发现、名称解析、`--theme`/`RUSK_THEME`、错误兜底；
   验收：临时目录测试覆盖优先级、同名覆盖、继承链与循环检测、坏文件回退。
3. **热重载**：文件监听/轮询、去抖、状态栏错误；
   验收：手工保存主题即时生效，坏文件不破坏当前界面。
4. **开发工具**：CLI 子命令 + JSON Schema + Inspector；
   验收：`theme check/new/schema` 可在无 GUI 下运行；Inspector 能定位错误与对比度问题。
5. **收尾**：`builtin:light`、`samples/themes/ocean-night.toml` 示例、README/ARCHITECTURE 更新；
   验收：`cargo fmt/clippy/test` 通过，示例主题可直接被 `--theme` 加载。
6. **应用内编辑**：区域 token、TOML/JSON 写回、设置面板与主题工作台；
   验收：面板中修改即时生效，保存后文件可被 `theme check` 与 `--theme` 重新加载。

## 11. 版本与兼容

- `schema` 采用整数版本；新增可选 token 不升版本，删除/改名/语义变化升版本并提供迁移说明。
- 未知键默认忽略，保证旧主题在新版本仍可使用；`--strict` 用于主题作者自检。
- 主题文件中的字体族若不存在，运行时静默回退，不视为错误。
