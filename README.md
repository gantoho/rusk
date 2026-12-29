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
- **HTML 导出**：菜单「文件 → 导出 HTML…」生成带当前外观排版与配色的独立 HTML 文档，保留表格、任务列表、代码块、脚注、数学块与 `==高亮==`。
- **统一菜单栏**：文件 / 编辑 / 格式 / 视图 / 帮助五个应用内下拉菜单，自绘并与界面共用外观配色，不依赖系统菜单；标题栏与窗口按钮同样自绘。
- **Windows 原生集成**：Win32 窗口与菜单、高 DPI、IME 组合输入、文本与图片剪贴板、文件拖放。
- **明暗外观**：只提供内置的暗黑与明亮两套外观，通过「视图 → 切换暗黑 / 明亮主题」或 `Ctrl+Shift+L` 切换，选择随会话保存；不再有外部主题文件、主题编辑器或主题令牌定制。

## 快速开始

要求 **Windows** 与 **Rust 1.95+**（edition 2024）。当前原生外壳使用 Win32、Direct2D、DirectWrite、WIC 与 WinInet，不提供其他平台的界面实现。

```powershell
# 开发运行；不带文件参数时显示欢迎页
cargo run -p native --

# 打开一个 Markdown 文件
cargo run -p native -- samples/tour.md

# 启动时指定明亮 / 暗黑外观（也可在视图菜单或 Ctrl+Shift+L 切换）
cargo run -p native -- --light samples/tour.md
cargo run -p native -- --dark samples/tour.md

# 发布构建并运行
cargo build --release -p native
.\target\release\rusk.exe samples\tour.md
```

应用只支持内置暗黑与明亮两种外观：在「视图 → 切换暗黑 / 明亮主题」或 `Ctrl+Shift+L`
切换，退出后记住选择；`--light` / `--dark` 可覆盖本次启动的外观。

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
| 切换暗黑 / 明亮外观 | `Ctrl + Shift + L` |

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
│  ├─ view/                    # 无 GUI 依赖的编辑视图核心
│  │  └─ src/                  # render / geometry / edit / paint / find / layout / scroll / session / text_field / export / theme
│  ├─ workbench/               # 文件树与 Git 工作区模型
│  │  └─ src/                  # tree / git
│  └─ native/                  # Win32 + Direct2D 原生外壳（二进制 rusk）
│     ├─ assets/               # 应用图标
│     ├─ src/
│     │  ├─ main.rs            # 窗口、消息循环、IME、DPI、拖放、全局快捷键
│     │  ├─ app.rs             # 应用状态、菜单、侧栏、查找栏、状态栏与交互
│     │  ├─ gfx.rs             # Direct2D / DirectWrite 设备、画笔、文字格式与字体缓存
│     │  ├─ paint.rs           # 把 view 的显示列表回放成 Direct2D 绘制
│     │  ├─ platform.rs        # 文件对话框、剪贴板与系统集成
│     │  ├─ images.rs          # WIC 图片解码、尺寸缓存与 WinInet 远程图片下载
│     │  ├─ text_input.rs      # Win32 按键 / 剪贴板到共享 TextField 的适配
│     │  ├─ session.rs         # 会话恢复
│     └─ build.rs / rusk.rc    # 可执行文件图标资源
├─ docs/ARCHITECTURE.md
├─ samples/tour.md             # 功能巡览
├─ samples/full-markdown.md    # 全语法对照样例（标准 + Setext + 扩展）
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
3. **增量排版**：解析按 revision 缓存，投影有增量更新，但仍没有可视区域虚拟化；超大文档需要进一步优化。
4. **数学公式与脚注**：只做强调样式，不进行 LaTeX 排版。
5. **裸链接**：GFM 的裸链接自动识别（autolink extension）解析层不支持，链接需写成 `[文字](url)` 或 `<url>` 形式。
6. **平台**：界面仅支持 Windows；`core`、`view`、`workbench` 仍保持无平台依赖，可在其他平台复用与测试。

更细的设计与不变量见 [ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## License

MIT.
