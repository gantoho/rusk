# Rusk

> 原生 Rust Markdown 编辑器。**Markdown 源码是唯一文档**，所见即所得只是源码的投影。

[![GitHub](https://img.shields.io/badge/GitHub-gantoho%2Frusk-181717?logo=github)](https://github.com/gantoho/rusk)
[![CI](https://github.com/gantoho/rusk/actions/workflows/ci.yml/badge.svg)](https://github.com/gantoho/rusk/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-b15832)](LICENSE)

Rusk 不维护“富文本模型 → 导出 Markdown”的第二套文档，也没有 WebView。它用 `ropey` 保存原始字节，用 `pulldown-cmark` 为每个事件标注源码范围，把语法标记隐藏成排版，并把每一次输入以事务写回同一份源码。界面基于 `iced` 自绘，无 Electron / Tauri。

## 设计原则

| 路线 | 问题 |
| --- | --- |
| 富文本模型 → 序列化 Markdown | 往返转换必然丢失信息，非标准语法回退复杂 |
| 源码 + 预览双栏 | 失去直接编辑体验 |
| **源码为唯一真相 + 投影装饰** | 无往返转换；需要精确的字节 ↔ 视觉映射 |

Rusk 采用第三条路线，核心不变式只有一条：

> 所有永久性编辑都通过事务写回同一份 Markdown 源码；视图层只读取源码，不产生第二份可编辑文档。

## 特性

- **原位排版**：标题、粗体、斜体、删除线、行内代码、链接、引用、列表、任务列表、围栏代码卡片、表格网格、本地图片、分割线都在原位渲染。
- **语法按需揭示**：光标严格进入行内构造时，隐藏的 `**`、`` ` ``、`[链接](url)` 才出现；构造的两个外边缘不揭示，避免同一画面出现两种光标行为。
- **结构感知输入**：`Enter` 续写列表、引用、表格与代码围栏；在 fence 行末回车才补 closer 并进入卡片正文；未闭合的 fence 只会是字面文本，不会吞掉下方内容。
- **源码模式**：`Ctrl+M` 在投影与源码之间切换，光标字节位置原样保留。
- **面板式侧栏**：`Files`（文件树）与 `Outline`（标题大纲）两个 tab；`Open ▾` 展开一个小面板选择打开文件夹或文件。
- **文件工作流**：打开文件 / 文件夹、保存、另存为、未保存标记。
- **撤销 / 重做**：事务式编辑，连续同类输入合并为一步。
- **原生外壳**：Windows 使用系统菜单栏，其他平台显示应用内工具栏。

## 快速开始

要求 **Rust 1.95+**（edition 2024）。

```powershell
# 开发运行（欢迎页）
cargo run -p app

# 打开一个文件
cargo run -p app -- samples/tour.md

# 发布构建
cargo build --release -p app
.\target\release\rusk.exe samples\tour.md
```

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

## 项目结构

```
rusk/
├─ crates/
│  ├─ core/                    # 无 UI 的文档内核（包名 core）
│  │  └─ src/
│  │     ├─ buffer.rs          # ropey 封装、字节/行列/字素
│  │     ├─ document.rs        # 文档、缓存解析、撤销、文件 IO
│  │     ├─ transaction.rs     # 非重叠编辑集合与逆事务
│  │     ├─ selection.rs
│  │     ├─ markdown/          # blocks / inline / literal 解析
│  │     ├─ nodes.rs           # 源码行 → 节点、回显策略
│  │     └─ projection.rs      # 显示文本 + 源码映射
│  └─ app/                     # iced 应用（二进制 rusk）
│     └─ src/
│        ├─ main.rs
│        ├─ app.rs             # 应用状态、消息、状态栏、工具栏
│        ├─ editor.rs          # 自绘编辑器：排版、绘制、输入
│        ├─ sidebar.rs         # Files / Outline tabs 与文件树
│        ├─ theme.rs           # 外壳配色
│        └─ menu.rs            # Windows 原生菜单
├─ docs/ARCHITECTURE.md
├─ samples/tour.md             # 功能巡览
├─ samples/assets/cover.png
├─ tools/make_assets.py        # 生成示例封面
└─ README.md
```

## 开发

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## 已知限制

1. **表格**：始终以网格渲染，点击单元格后直接在网格内编辑文字；暂不支持单元格内换行与逐单元格富文本。
2. **图片**：只加载本地相对/绝对路径图片；远程 URL 显示占位符。
3. **主题**：当前为固定深色主题，未提供切换与持久化。
4. **查找 / 替换**：内核已提供 `find_all` / `replace_all`，尚未接入界面。
5. **HTML 导出**：内核提供 `to_html`，尚未接入界面。
6. **增量排版**：解析按 revision 缓存，但每次输入仍会重建投影与排版；超大文档需要虚拟化。
7. **数学公式与脚注**：只做强调样式，不进行 LaTeX 排版。
8. **斜体强调**：中文字体普遍没有真正的斜体，强制倾斜会触发小字号字体回退，因此用颜色标识强调，保证中西文字号一致。

更细的设计与不变量见 [ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## License

MIT.
