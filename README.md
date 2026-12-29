# Rusk

> 原生 Rust Markdown 编辑器。**Markdown 源码是唯一文档**，所见即所得只是源码的投影。

[![GitHub](https://img.shields.io/badge/GitHub-gantoho%2Frusk-181717?logo=github)](https://github.com/gantoho/rusk)
[![CI](https://github.com/gantoho/rusk/actions/workflows/ci.yml/badge.svg)](https://github.com/gantoho/rusk/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-b15832)](LICENSE)

Rusk 不维护“富文本模型 → 导出 Markdown”的第二套文档，也没有 WebView。它用 `ropey` 保存原始字节，用 `pulldown-cmark` 为每个事件标注源码范围，把语法标记隐藏成排版，并把每一次输入以事务写回同一份源码。界面是直接基于 Win32 + Direct2D / DirectWrite 的 Rust 原生外壳，不依赖 Electron、Tauri、WebView 或其他 GUI 框架。

## 设计原则

| 路线 | 问题 |
| --- | --- |
| 富文本模型 → 序列化 Markdown | 往返转换必然丢失信息，非标准语法回退复杂 |
| 源码 + 预览双栏 | 失去直接编辑体验 |
| **源码为唯一真相 + 投影装饰** | 无往返转换；需要精确的字节 ↔ 视觉映射 |

Rusk 采用第三条路线，核心不变式只有一条：

> 所有永久性编辑都通过事务写回同一份 Markdown 源码；视图层只读取源码，不产生第二份可编辑文档。

## 特性

- **原位排版**：标题、粗体、斜体、删除线、高亮（`==高亮==`）、行内代码、链接、引用、列表、任务列表、围栏代码卡片、表格卡片、本地与远程图片、分割线都在原位渲染。标题左侧有 H1-H6 分级色条，链接有下划线，勾选的任务自动划线，当前行有高亮、光标会闪烁。
- **语法按需揭示**：光标严格进入行内构造时，隐藏的 `**`、`` ` ``、`[链接](url)`、`==` 才出现；构造的两个外边缘不揭示，避免同一画面出现两种光标行为。
- **结构感知输入**：`Enter` 续写列表、引用、表格与代码围栏；在 fence 行末回车才补 closer 并进入卡片正文；未闭合的 fence 只会是字面文本，不会吞掉下方内容。
- **源码模式**：`Ctrl+M` 在投影与源码之间切换，光标字节位置原样保留。
- **面板式侧栏**：文件树（过滤、排序、右键新建 / 重命名 / 删除 / 在资源管理器中显示）、大纲（可折叠）与 Git（状态、暂存、提交）三个 tab。
- **文件工作流**：打开文件 / 文件夹、保存、另存为、重命名、未保存标记、拖放打开、外部修改检测。
- **撤销 / 重做**：事务式编辑，连续同类输入合并为一步。
- **HTML 导出**：菜单「文件 → 导出 HTML…」生成带当前主题排版与配色的独立 HTML 文档，保留表格、任务列表、代码块、脚注、数学块与 `==高亮==`。
- **统一菜单栏**：文件 / 编辑 / 格式 / 视图 / 主题 / 帮助六个应用内下拉菜单，自绘并与界面共用主题 token，不依赖系统菜单；标题栏与窗口按钮同样自绘。
- **Windows 原生集成**：Win32 窗口与菜单、高 DPI、IME 组合输入、文本与图片剪贴板、文件拖放、系统字体与颜色对话框。
- **主题编辑**：设置是与主界面、主题工作台共用同一套主题 token 的居中模态对话框；字体/颜色选择调用系统原生对话框。主题工作台在独立窗口中用只读的“全 Markdown 语法”示例和界面映射定位样式，右侧以 Figma 式检查器编辑颜色、圆角与尺寸并保存。另有浏览器主题实验室：本地 loopback 服务提供三栏页面（图层 / 实时应用外壳预览 / token 检查器与 CSS 抽屉），用 CSS 变量调主题并即时同步到应用。

## 快速开始

要求 **Windows** 与 **Rust 1.95+**（edition 2024）。当前原生外壳使用 Win32、Direct2D、DirectWrite、WIC 与 WinInet，不提供其他平台的界面实现。

```powershell
# 开发运行；不带文件参数时显示欢迎页
cargo run -p native --

# 打开一个 Markdown 文件
cargo run -p native -- samples/tour.md

# 启动时应用主题：可传主题名（在项目/全局主题目录中查找）或 .toml/.json 文件路径
# 也可以用 RUSK_THEME 环境变量指定默认主题
cargo run -p native -- --theme samples/themes/ocean-night.toml samples/tour.md

# 打开主题 Inspector：右侧显示 token 色块与当前取值，保存主题文件后自动重载
cargo run -p native -- --theme-dev samples/themes/ocean-night.toml

# 启动主题实验室：在 127.0.0.1 上开一个本地页面，用 CSS 变量实时调主题
cargo run -p native -- --theme-lab

# 以下命令只处理主题，不启动 GUI
# 列出内置、项目与全局主题，以及各自的来源、格式和文件路径
cargo run -p native -- theme list

# 校验主题文件；--contrast 同时检查 WCAG 对比度，--strict 让警告以非 0 退出
cargo run -p native -- theme check samples/themes/ocean-night.toml --contrast --strict

# 在全局主题目录生成 ocean-night.toml 模板；--dir 可指定其他输出目录
# --format json 生成 JSON，--extends builtin:light 可改为继承浅色主题
cargo run -p native -- theme new "Ocean Night" --format toml

# 输出主题文件的 JSON Schema（供编辑器补全与校验）
cargo run -p native -- theme schema

# 发布构建并运行
cargo build --release -p native
.\target\release\rusk.exe samples\tour.md
```

全局主题目录为 `%APPDATA%\rusk\themes`；项目内主题放在
`<repo>/.rusk/themes`，项目目录优先。同名时 `.toml` 优先于 `.json`，主题可用 `extends`
继承 `builtin:dark`、`builtin:light`、其他主题名或相对路径。

也可以在应用内编辑：菜单栏「文件 → 设置…」/「主题 → 主题工作台…」。「设置」是覆盖在
主界面上的居中模态对话框，
左侧分类、右侧详情，背景、文字、圆角和字体全部取自当前主题，因此与主界面和主题
工作台保持一致；字体/颜色选择仍使用系统原生对话框。主题工作台是独立窗口，左侧显示
覆盖全部 Markdown 语法的只读示例和 Markdown 节点映射，右侧是 Figma 式属性检查器
（选择组件后编辑填充、文字、描边、圆角与尺寸），不会在正式文档里直接预览。
保存会写出完整主题文件。

「主题 → 主题实验室（浏览器）…」会启动一个只监听 `127.0.0.1` 的小型 HTTP 服务并打开
浏览器页面：左侧是图层，中间是用当前主题绘制的应用外壳与设置弹窗模拟，右侧是 token
检查器与 CSS 样式表。页面把每个 token 暴露为 `--` 开头的 CSS 变量，修改后立即同步到
正在运行的应用窗口；「保存 TOML」写出完整主题文件。CLI 可用 `--theme-lab` 直接启动。

## 快捷键

| 操作 | 快捷键 |
| --- | --- |
| 投影 / 源码切换 | `Ctrl + M` |
| 打开 | `Ctrl + O` |
| 保存 / 另存为 | `Ctrl + S` / `Ctrl + Shift + S` |
| 撤销 / 重做 | `Ctrl + Z` / `Ctrl + Shift + Z`（或 `Ctrl + Y`） |
| 全选 / 复制 / 剪切 / 粘贴 | `Ctrl + A` / `C` / `X` / `V` |
| 续写列表、引用、表格、fence | `Enter` |
| 新增表格行 / 列表项 | `Ctrl + Enter` |
| 删除表格行 / 列表项 | `Ctrl + Shift + Enter` |
| 移动 / 扩选 / 行首行尾 | 方向键 / `Shift + 方向键` / `Home` `End` |
| 打开查找 / 替换 | `Ctrl + F` / `Ctrl + H` |
| 关闭查找栏 / 区分大小写 | `Esc` / `Alt + C` |
| 下一处 / 上一处匹配 | `F3` / `Shift + F3` |
| 查询框 ↔ 替换框 | `Tab` / `Shift + Tab` |
| 替换当前 / 下一处 | 替换框 `Enter` / `Shift + Enter` |

## 项目结构

```
rusk/
├─ crates/
│  ├─ core/                    # 无 UI 依赖的文档内核
│  │  └─ src/
│  │     ├─ buffer.rs          # ropey 封装、字节/行列/字素
│  │     ├─ document.rs        # 文档、缓存解析、撤销、文件 IO
│  │     ├─ transaction.rs     # 非重叠编辑集合与逆事务
│  │     ├─ selection.rs       # 字节选区
│  │     ├─ markdown/          # blocks / inline / literal 解析
│  │     ├─ nodes.rs           # 源码行 → 节点、回显策略
│  │     ├─ projection.rs      # 显示文本 + 源码映射
│  │     ├─ edit.rs            # 删词、任务框、行内标记事务
│  │     ├─ structure.rs       # Enter / Tab / Ctrl+Enter 结构编辑
│  │     ├─ search.rs          # 源码级查找与替换
│  │     ├─ syntax.rs          # 嵌套语法节点树
│  │     ├─ ops.rs             # 节点命令：标题层级、解包等
│  │     └─ text.rs            # 词 / 行边界等纯文本算法
│  ├─ theme/                   # 主题 token 模型：内置深/浅色、解析与校验（无 GUI 依赖）
│  │  ├─ src/                  # model / loader / color / metrics / schema
│  │  └─ theme.schema.json
│  ├─ view/                    # 无 GUI 依赖的编辑视图核心
│  │  └─ src/                  # render / geometry / edit / paint / find / layout / scroll / session / text_field / export
│  ├─ workbench/               # 文件树与 Git 工作区模型
│  │  └─ src/                  # tree / git
│  └─ native/                  # Win32 + Direct2D 原生外壳（二进制 rusk）
│     ├─ assets/               # 应用图标与主题实验室页面
│     ├─ src/
│     │  ├─ main.rs            # 窗口、消息循环、IME、DPI、拖放、全局快捷键
│     │  ├─ app.rs             # 应用状态、菜单、设置、侧栏、查找栏、状态栏与交互
│     │  ├─ gfx.rs             # Direct2D / DirectWrite 设备、画笔、文字格式与字体缓存
│     │  ├─ paint.rs           # 把 view 的显示列表回放成 Direct2D 绘制
│     │  ├─ platform.rs        # 文件 / 字体 / 颜色对话框、剪贴板与系统集成
│     │  ├─ images.rs          # WIC 图片解码、尺寸缓存与 WinInet 远程图片下载
│     │  ├─ studio.rs          # 主题工作台窗口
│     │  ├─ theme_lab/         # 浏览器主题实验室：CSS 变量映射与本地 loopback 服务
│     │  ├─ inspector.rs       # 主题检查器
│     │  ├─ session.rs         # 会话恢复
│     │  └─ cli.rs             # theme list/check/new/schema
│     └─ build.rs / rusk.rc    # 可执行文件图标资源
├─ docs/ARCHITECTURE.md
├─ docs/THEMES.md              # 主题系统设计
├─ samples/tour.md             # 功能巡览
├─ samples/full-markdown.md    # 全语法对照样例（标准 + Setext + 扩展）
├─ samples/themes/ocean-night.toml
├─ samples/assets/cover.png
└─ README.md
```

## 开发

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## 已知限制

1. **表格**：始终以卡片渲染（占满正文列，表头底色 + 表头下边框 + 数据行发丝线，无竖线网格，分隔行不占高度），点击单元格后直接在单元格内编辑文字；暂不支持单元格内换行与逐单元格富文本。
2. **图片**：支持本地相对/绝对路径图片和 `http(s)` 远程图片；远程图片需要下载完成后才显示，暂不支持 SVG。
3. **主题**：支持内置深色/浅色、外部 TOML/JSON 主题、热重载与 Inspector；暂不支持按语言/按文件分支配色。
4. **增量排版**：解析按 revision 缓存，投影有增量更新，但仍没有可视区域虚拟化；超大文档需要进一步优化。
5. **数学公式与脚注**：只做强调样式，不进行 LaTeX 排版。
6. **裸链接**：GFM 的裸链接自动识别（autolink extension）解析层不支持，链接需写成 `[文字](url)` 或 `<url>` 形式。
7. **平台**：界面仅支持 Windows；`core`、`theme`、`view`、`workbench` 仍保持无平台依赖，可在其他平台复用与测试。

更细的设计与不变量见 [ARCHITECTURE.md](docs/ARCHITECTURE.md)；主题格式、外部主题与开发工具见 [THEMES.md](docs/THEMES.md)。

## License

MIT.
