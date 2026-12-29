# Rusk 架构

Rusk 的目标不是“渲染 Markdown”，而是在不破坏源码唯一性的前提下得到尽可能直接的原位编辑体验。本文记录当前实现（Win32 + Direct2D 原生外壳，复用无 GUI 依赖的 `core` / `theme` / `view` / `workbench`）的不变量、数据流与关键算法。

## 1. 核心不变式

1. **Markdown 源码是唯一文档。**
2. **编辑直接作用于源码字节**：用户就在源码编辑器里打字，一组编辑作为一个事务原子应用，用于撤销与选区一致性；不存在“先改渲染结果、再回写源码”的步骤。
3. **视觉呈现是源码的实时投影**，只表达源码的意图，不产生可序列化的第二文档模型。
4. **光标、选区、撤销、文件保存全部以源码字节偏移为准。**
5. **平台壳不解析 Markdown；语义全部收敛在 `core`。**

由此推出的直接结果：没有往返序列化，没有“从渲染态回写”的路径，也没有视图状态与文档状态两套真相——屏幕上看到的每个字符就是源码里的那个字节。

## 2. 数据流

```text
文件 / 键盘 / 指针
       │
       ▼
Document ── TextBuffer(ropey) + Selection + ViewMode + 撤销历史
       │
       │ parse（按 revision 缓存）
       ▼
ParsedDocument：blocks / tokens / markers，全部带源码字节范围
       │
       │ nodes::segment
       ▼
NodeMap：源码行 → 归属节点，每节点带 EchoStrategy
       │
       │ projection::project + 编辑器逐行投影
       ▼
Projected / view::render：显示行、折行、块装饰、源码 ↔ 显示映射
       │
       ▼
view::paint：后端无关的 Shape 显示列表 + 任务框 / 链接 / 语言徽标命中框
       │
       ▼
native::paint / gfx：Direct2D 回放 + DirectWrite 文字绘制
       │
       └── 输入 → view::session / view::edit Intent → Transaction → Document
```

## 3. crate 划分

工作区有五个包：

- `crates/core`（包名 `core`）：无 UI 依赖的文档内核。
  - `buffer.rs`：`ropey` 封装；对外使用 UTF-8 字节偏移，提供行列、切片、字素移动与 `snap_byte`。
  - `transaction.rs`：在 before 坐标下互不重叠的 `Edit` 集合，应用与逆事务。
  - `selection.rs`：以字节偏移表示的 anchor / head。
  - `document.rs`：文本、选区、模式、撤销栈、按 revision 缓存的解析、文件 IO。
  - `markdown/blocks.rs`：块级 CST 与行内 token，全部保存源码范围。
  - `markdown/inline.rs`：行内构造与样式。
  - `markdown/literal.rs`：“声明键”与未闭合 fence 的字面量化。
  - `nodes.rs`：把叶子块切成节点，建立“源码行 → 节点”的归属表与回显策略。
  - `projection.rs`：把块投影成显示字符串 + 源码段映射；`reveals()` 是唯一的揭示判定。
  - `syntax.rs`：把解析结果组织成按源码字节范围嵌套的只读语法节点树，供节点级编辑与菜单命令定位。
  - `ops.rs`：面向节点的统一命令层（标题设置 / 升降级、解包、任务框等），全部生成事务写回源码。
  - `structure.rs`：Enter / Tab / Ctrl+Enter 等结构编辑事务，以及暂定围栏行的提交与空代码块插入规整。
  - `edit.rs`：纯单文档编辑事务（删词、任务框切换、行内标记包裹），只依赖源码与选区。
  - `text.rs`：纯字节文本算法（词边界、双击词范围、三击行范围），无主题与排版依赖。
  - `search.rs`：源码级查找（精确与 Unicode 折叠的大小写不敏感）、当前命中定位与前后步进；UI 只保留当前命中索引。
- `crates/theme`（包名 `theme`）：无 GUI 依赖的主题模型。
  - `model.rs`：语义 token（颜色 / 字体 / 尺寸）、区域覆盖与内置深/浅色默认值。
  - `color.rs`：颜色类型、`#RRGGBB[AA]` 解析与序列化。
  - `loader.rs`：TOML/JSON 解析、区域合并、语义校验与完整主题写回。
  - `metrics.rs`：WCAG 对比度诊断。
- `crates/view`（包名 `view`）：无 GUI 依赖的编辑区域核心，供任何外壳复用。
  - `render.rs`：把源码投影成显示行、视觉折行与块级装饰（卡片 / 引用带 / 表格 / 图片占位），并保留源码 ↔ 显示字节映射。
  - `geometry.rs`：经 `TextMeasure` 注入字形度量，决定光标坐标、命中测试、选区端点与滚动可见性。
  - `edit.rs`：`Intent`（移动 / 输入 / 删除 / 结构编辑 / 行内标记 / 任务框）→ `Outcome`，统一编辑操作方式；删词、任务框与行内标记复用 `core::edit`。
  - `paint.rs`：把行、折行、块级装饰、选区、查找命中、链接下划线、任务框与围栏徽标变成后端无关的 `Shape` 显示列表，并返回可点击命中框；任何 UI 只需按序回放。
  - `palette.rs`：把 `theme::Theme`（含区域覆盖）解析成编辑区语义颜色，保证换 UI 后颜色含义不变。
  - `highlight.rs`：fenced code 的轻量语法着色；图片仅通过 `ImageSizing` 询问尺寸，解码留在外壳。
  - `find.rs`、`layout.rs`、`scroll.rs`、`session.rs`：查找会话、阅读列布局、滚动限制与鼠标手势，全部只依赖源码 / 显示数据，不依赖平台。
  - `text_field.rs`：单行输入框的共享编辑模型（光标、选区、按词移动、剪贴板、撤销 / 重做），供查找、筛选、提交信息、重命名与主题工作台输入复用。
  - `export.rs`：把规范 Markdown 渲染成带当前主题配色与排版的自包含 HTML；导出前将编辑器专属的 `==高亮==` 转为 `<mark>`。
- `crates/workbench`（包名 `workbench`）：无 GUI 依赖的文件树与 Git 工作区模型。
  - `tree.rs`：目录读取、过滤、排序与文件树行数据。
  - `git.rs`：通过 `git status` 读取分支与变更并保留文件状态码，提供暂存与提交动作。
- `crates/native`（包名 `native`，二进制名 `rusk`）：Win32 + Direct2D 外壳，是当前唯一的产品界面。
  - `main.rs`：Win32 窗口类、消息循环、自绘标题栏命中、IME、高 DPI、拖放、快捷键与主题工作台独立进程。
  - `app.rs`：应用状态、菜单、设置、侧栏、查找 / 替换、重命名、Git 面板、状态栏与全部界面编排；绘制前按 revision / 选区 / 焦点 / 模式调用 `view::render::update_with_reveal`，再把 `view::paint::editor` 的 `Frame` 交给 `paint.rs` 回放。
  - `paint.rs`：把 `view::paint::Shape` 原样映射到 Direct2D 绘制调用。
  - `gfx.rs`：Direct2D / DirectWrite 设备、画笔、文字格式与字体回退缓存。
  - `text_input.rs`：把 Win32 虚拟键映射到共享 `TextField` 的编辑动作，并接入系统剪贴板；主界面与主题工作台共用。
  - `theme_ui.rs`、`theme_fields.rs`：主题 token → Direct2D 颜色、字体与尺寸。
  - `studio.rs`、`theme_lab/`：主题工作台与浏览器主题实验室；`theme_lab/` 内嵌同一份页面资源并通过 loopback 服务同步预览。
  - `inspector.rs`、`platform.rs`、`images.rs`、`session.rs`、`clipboard_image.rs`：主题检查器、系统对话框 / 剪贴板、WIC 图片与 WinInet 远程图片、会话恢复与剪贴板图片。
  - `cli.rs`：`theme list/check/new/schema` 无窗口子命令。

`core` 不含任何 GUI 类型；`theme` 与 `workbench` 也不依赖平台；`view` 不含任何 GUI 类型，也不自行判断 Markdown 语义（复用 `core` 的解析与投影）；`native` 只负责事件映射、字形度量，以及按 `view::paint` 的显示列表执行绘制。布局、命中测试、光标、编辑意图与显示列表只有 `view` 一份实现，外壳不再复制编辑算法。

## 4. 文本与事务

`TextBuffer` 封装 `ropey::Rope`：

- 对外全部使用 UTF-8 **字节偏移**，因为 `pulldown-cmark` 与投影都使用字节范围。
- 在 rope 边界转换为字符索引；`snap_byte` 把任意偏移夹到字符边界。
- `prev_grapheme` / `next_grapheme` 处理 Emoji 与组合字符。
- 修改只落在源码字节上，并且只从 `Document` 进入。

`Transaction` 是一组**在 before 坐标下互不重叠**的 `Edit { range, replacement }`，加上编辑后的选择与类型标签。应用步骤：

1. 校验范围与重叠；
2. 按起始位置升序计算每个 edit 应用后的位置；
3. 生成逆 edit（在 after 坐标下删除插入内容、恢复原文）；
4. 从后向前应用编辑，保证前面的坐标不受影响。

`Document` 用“编辑前后快照 + 选择”的历史条目实现撤销，上限 200 条；类型相同（Insert/Delete）、选择连续、间隔不超过 700ms 的连续输入合并为一步。

## 5. Markdown 解析

### 5.1 事件驱动

`pulldown-cmark` 的 `into_offset_iter()` 为每个事件提供源码字节范围。Rusk 不构造 HTML/AST，而是把事件流重建成“块 + 行内段”：

- 容器状态：`BlockQuote` 深度、`List` 栈、`Item` 栈。
- 叶块：heading、paragraph、fenced/indented code、HTML block、table、rule、image。
- 行内：Strong / Emphasis / Strikethrough / Link / Image / Code / Math / Footnote / HTML / SoftBreak / HardBreak。

每个 `Block` 保存：

- `range`：完整叶块源码范围；
- `content`：可编辑内容范围（去掉 `# `、列表标记、围栏等）；
- `prefix`：可隐藏的块级标记；
- `quote_depth` / `list_depth` / `list_marker`；
- `tokens`：显示文本及其源码范围；
- `markers`：应被隐藏、但在光标进入时揭示的标记范围。

块引用续行带有 `> `。段落事件范围覆盖 `first **bold**\n> second`，Rusk 直接收集主事件流中的 `Text`/`Strong` 范围，`> ` 自然成为源码间隙，投影时跳过，而不是对 content 子串重新解析。

### 5.2 声明键：未完成的构造就是字面量

渲染器是源码的纯函数，不能问“用户打完了没有”。Rusk 从语法本身判断：

- 块级标记必须有**声明键**（标记后的空格 / tab：`# `、`- `、`> `、`1. `）；
- 围栏代码必须有**闭合 fence**。

没有声明键的 `#`、`-`、`+`、`*`、`1.`、`1)` 一律按段落显示；没有 closer 的 fence 行也按段落显示，且不会吞掉下面的内容。规则实现在 `markdown/literal.rs`：`parse` 先按“已提交”解析，再把没有声明键的块降级为字面段落。未闭合 fence 采用逐轮处理：把 opener 的反引号 run 等长遮罩成 `x` 后重新解析，直到没有未闭合 fence，被遮住的 token 文本再从原始源码读回。

代价是这些退化源码与 CommonMark 的读法不同（编辑器里是文本）：只有 `#` 的行、只有 `-`/`1.` 的空列表项、未闭合的 fence。完整、合法的文档没有任何差异。

### 5.3 暂定行

在两张卡片之间刚打下 ` ``` ` 时，这一行既可能是新块 opener，也可能被 `pulldown` 当成下方块的 closer。`Document` 因此记录一个 `typing_line`（正在输入的 fence 行行首）。`parsed()` 在它存在时调用 `parse_provisional`：该行被等长遮罩后参与解析，显示文本再从真实源码回填。

提交时机只有两个：

- `Enter`：插入 closer 并把光标放进正文；
- 光标离开该行：清除暂定行；如果提交后这一行会与下方块的 closer 配对，立刻补一个 closer，把它变成一张空卡片。

渲染器仍是纯函数，只是输入从 `source` 变成 `(source, typing_line)`。

## 6. 节点切分与回显策略

`nodes::segment(source, parsed)` 把源码切成节点：

```text
line_starts = 每个 \n 之后的位置（首行为 0）
for each leaf block:
    node = Node { block, source, start_line, end_line, strategy }
    for line in start_line..=end_line:
        line_nodes[line] = node
```

不变量：

1. 节点与叶子块一一对应，互不重叠、按源码顺序排列；
2. 每个非空行最多属于一个节点；
3. **显示行数恒等于源码行数**：节点只改变“怎么显示”，不改变“有几行”。

回显策略不是全局开关，而是每个节点自带：

| 节点类型 | 策略 | 激活（光标在节点上） | 非激活 |
| --- | --- | --- | --- |
| Paragraph / ATX Heading | `Content` | 保留标题字重、颜色与色条，只展开光标所在的 `#`/行内构造 | 渲染，标记隐藏 |
| Setext Heading | `Source` | 整行回显源码（下划线独占一行，必须可编辑） | 渲染，并画下划线 |
| HTML / Rule / Image | `Source` | 整行回显源码 | 渲染 |
| Blockquote / List item | `Content` | 保留引用色带/左竖条、`•`、序号、复选框，只展开行内标记 | 同上 |
| Fenced / Indented Code / Front Matter | `Rendered` | 代码卡片；围栏行不显示，但光标落在围栏行时该行回显语言名（无语言则回显裸围栏）供编辑，其余行仍渲染 | 同左（围栏行作为卡片内边距） |
| Table | `Rendered` | 表格卡片（无竖线、占满正文列、两侧两单元格内边距，分隔行不占高度），`|` 与分隔行不回显 | 同左 |

当节点以 `Source` 回显时，该节点的块装饰必须跳过，避免“源码 + 装饰”叠加（例如 `---` 与横线同时出现）。

同理，只要一个行内构造的分隔符（`**`、`*` 等）在屏幕上可见，它的正文就不再叠加加粗字重：源码本来就写着 `**`，再画一层粗体等于把强调算两遍，也不符合“看到的就是源码”的直觉。标记隐藏、恢复渲染时才重新加粗。标题是例外：整行本来就因“是标题”而加粗，展开 `**` 不应让标题突然变成正文。

## 7. 投影

`project(block, source, reveal)` 输出显示文本与映射段：

```rust
MapSeg {
    display: Range<usize>,  // 投影文本内的字节范围
    source:  Range<usize>,  // 文档字节范围
    atomic:  bool,          // 显示与源码不完全一致（实体、软换行、裁剪的 code span）
    prefix:  bool,          // 块级结构前缀（#、-、>、围栏）
}
```

构建步骤：

1. 把每个 token 作为 piece（文本 + 源码 + 样式）；
2. 若选区**严格**进入某个行内构造（含标记内部），把 marker 加入 piece 并标记为语法样式；构造的两个外边界（`outer.start` / `outer.end`）不揭示——隐藏标记没有宽度，那里本来就是“构造外”的规范停靠点；
3. 按源码起点排序，拼成显示字符串，同时记录显示范围；
4. 对显示与源码不一致的段标记 `atomic`。

映射：

- `display_to_source(byte)`：找包含该字节的段；普通段按字节差线性映射，atomic 段吸附边界。
- `source_to_display(byte, prefer_next)`：找包含该字节的段；gap 中选择前一段末尾或后一段开头。
- `prefix` 段用于把光标挡在结构前缀之外：在投影模式下，光标不会停在 `# `、`- ` 之前，否则在行首输入会静默改变块结构。
- 选区两端分别用 `prefer_next=true/false` 映射为显示范围，绘制时按行切分。

## 8. 排版与绘制

界面由 `native` 的 Win32 + Direct2D 外壳绘制，但文档投影、折行、几何与显示列表都在无平台的 `view` 中完成：

- `view::render` 把源码行投影成 `Line`，按 `unicode-linebreak` 规则折成 `Rows`，并为卡片、引用带、表格、标题、列表、任务、图片、分隔线与数学块生成 `Visual`。连续输入通过增量更新复用未变化的行，显示行仍与源码行保持归属关系。
- `view::geometry` 只通过 `TextMeasure` 询问字形宽度与字符命中，计算光标、选区、折行和滚动可见性；外壳的 `Gfx` 用 DirectWrite 实现这个接口，因此光标与命中不依赖具体渲染后端。
- `view::paint::editor` 输出 `Frame { shapes, hits }`：矩形 / 圆角填充、描边、直线、文字与图片，以及任务框、语言徽标、链接下划线的命中框。`native/src/paint.rs` 只把这个列表按顺序回放到 Direct2D；`gfx.rs` 负责 Direct2D / DirectWrite 设备、画笔、文字格式、字体回退与 WIC 图片缓存。
- 结构装饰：
  - 围栏代码：卡片背景 + 左上角语言 badge（描边小圆角块，位于围栏行）；
  - 表格：卡片铺满正文列，表头底色、表头下边框与数据行发丝线，不画竖线网格；分隔行折叠为零高度，表头直接压在首行数据之上，两侧各留两单元格内边距；
  - 引用：左侧竖条与浅底；
  - 标题：按 H1-H6 比例缩放字号（超宽时安全回退到正文字号），同时保留粗体与左侧 3px 分级色条；
  - 列表 / 任务：项目符号、序号、`☐`/`☑`，已勾选的任务项内容整体加删除线（前缀与复选框除外）；
  - 图片：本地文件按文档目录解析，远程 `http(s)` 图片经 WinInet 后台下载；加载失败或未完成显示占位符；
  - 分割线：一条真实横线。
- 行内细节同样由显示列表绘制：下划线、删除线、高亮底色、行内代码 / 数学 chip 以及语言 badge；“＋ 语言”可点击进入围栏语言编辑。围栏代码卡片同时覆盖首尾围栏行作为上下内边距，链接下划线在 hover 时加粗，当前查找命中额外描边。
- 光标与选区由同一份显示行与 `Rows` 计算，与命中测试共用坐标。应用用 530 ms 定时器（完整周期 1.06 s）切换光标闪烁并触发重绘；当前行用半透明 `selection` 色铺满整行。
- 滚动条由外壳自绘，thumb 响应 hover；只有光标移出可视区域时才跟随滚动。

### 字体与中文

- 编辑器默认使用 `Consolas` 等宽字体，界面（菜单栏、侧栏、状态栏）默认使用 `Microsoft YaHei UI`；主题可覆盖字体家族、字号与行高。
- `Gfx` 显式配置 DirectWrite 的字体回退：CJK 标点固定到 `DengXian`，表意文字固定到 `Microsoft YaHei UI`，其余脚本继续走系统回退链，避免同一段中西混排因字体回退不同而改变宽度与行高。
- 粗体、斜体按文字风格请求对应字形；没有粗体 / 斜体 glyph 的 CJK 字体仍通过同一回退链保持字号一致。

图片固有尺寸按路径缓存，WIC 解码首帧后复用位图，避免输入和重绘时反复读盘。

## 9. 输入与光标

- 命中测试：指针坐标经 `view::geometry` 的 `TextMeasure` 度量 → 显示字节 → `display_to_source` → `snap_byte`。点击、拖选、双击 / 三击、Ctrl+点击链接、滚轮与滚动条拖拽由 `view::session` 和 `native::app` 共同处理。
- 键盘：
  - `Enter`：解析当前行前缀，续写列表 / 任务 / 引用 / 表格；空列表项退出；fence 行末补 closer 并进入卡片；
  - `Ctrl+Enter` / `Ctrl+Shift+Enter`：新增 / 删除结构化行（表格行或列表项）；
  - 方向键、`Home` / `End`、`Shift` 扩选；
  - `Ctrl+M` 切换模式；`Ctrl+Z` / `Ctrl+Shift+Z` / `Ctrl+Y` 撤销重做；`Ctrl+S` / `Ctrl+Shift+S` 保存 / 另存为；`Ctrl+O` 打开；`Ctrl+C/X/V/A` 剪贴板与全选。
  - 查找栏（`Ctrl+F` / `Ctrl+H` 打开）：`F3` / `Shift+F3` 跳转、`Esc` 关闭、`Alt+C` 区分大小写；`Tab` / `Shift+Tab` 在查询框与替换框间移动；替换框 `Enter` 替换当前、`Shift+Enter` 下一处。栏持有键盘期间编辑器让出按键，点栏外即归还。
- 编辑意图：按键、鼠标和菜单统一映射为 `view::edit::Intent`，由 `view::edit::apply` 转为 `Outcome` / `Transaction`。
- IME：Win32 消息循环处理组合输入，`ImmGetCompositionStringW` 读取预编辑与结果串；预编辑只在界面中预览，结果提交后才经编辑事务写入源码。
- 删除按**可见字素**执行；隐藏标记没有宽度，不会成为删除目标。

## 10. 模式

`ViewMode::Projection | Source` 共用同一个 `Document`：

- Projection：按节点投影 + 结构装饰。
- Source：`Projected::from_source`，原始文本与恒等映射；不应用投影和投影装饰。
- 切换只改 mode，不复制文本；光标 byte offset 直接保留。

## 11. 外壳

- `native/src/main.rs` 创建 Win32 窗口、Direct2D / DirectWrite 设备和消息循环；窗口使用自绘标题栏与窗口按钮，并处理高 DPI、拖放、IME 与全局快捷键。`app.rs` 持有文档、主题、视图缓存、侧栏、查找、Git、设置、确认卡片与主题工作台等状态。
- 状态栏显示文件名、未保存标记、行列位置、模式胶囊与 Git 分支；侧栏提供 `文件` / `大纲` / `Git` 三个 tab，文件树支持过滤、排序、右键新建 / 重命名 / 删除 / 定位与在资源管理器中显示，大纲支持折叠。
- 菜单栏完全自绘（文件 / 编辑 / 格式 / 视图 / 主题 / 帮助），菜单命令与快捷键统一由 `native/src/menu.rs` 定义；格式菜单根据当前语法节点提供标题设置 / 升降级、加粗、斜体、链接与解包等操作。查找 / 替换栏、确认对话框、重命名框与右键菜单都使用同一套主题和焦点管理。
- 命令行第一个非选项参数会在启动时作为文件打开，并自动在侧栏中定位；上次打开的文件、文件夹、主题与侧栏宽度保存在会话中。
- 主题设置是主窗口内的模态面板；主题工作台优先在独立进程窗口中打开（失败时退回内嵌覆盖层）；浏览器主题实验室只监听 `127.0.0.1` 并通过一次性 token 与主进程通信。`--theme-dev` 打开只读主题检查器并自动重载主题文件。

## 12. 渲染时机（规范）

| 输入 | 渲染时机 |
| --- | --- |
| 行内语法（`**b**`、`*i*`、`` `c` ``、`[t](u)`、`~~s~~`） | 闭合分隔符敲下的那一帧就渲染；光标停在构造外 |
| 块级声明键（`#␣`、`-␣`、`>␣`、`1.␣`、`[ ]␣`） | 空格作为声明键敲下的那一帧生效（裸标记仍是字面量） |
| 围栏代码块 | 在裸围栏行行尾回车的那一帧：补 closer 并进入卡片正文 |
| 表格 | 分隔行输入完的那一帧立即成表；显示行数等于源码行数 |
| 分隔线 `---`、setext 下划线 | 整行构造：光标在该行时显示源码，离开后渲染 |
| 空行 | 永远是一行，不折叠 |

推论：渲染不得发明源码没有的结构；已经完整、且不可能再长出别的含义的语法必须当帧渲染。

## 13. 性能

当前策略：

- 解析结果缓存到 `revision`（以及 `typing_line`）；
- `view::render` 按修订版本增量更新投影、折行与装饰，只重建受影响的显示行；每次绘制仍构建一次显示列表；
- 图片固有尺寸、WIC 位图与 DirectWrite 文字格式 / 字宽按需缓存；
- 没有可视区域虚拟化或增量解析。

因此适合普通笔记与中等文档；数 MB 文档需要块级虚拟化与增量解析，属于后续工作。

## 14. 测试

```powershell
cargo test --workspace
```

覆盖重点：

- `core`：UTF-8 安全编辑、字素移动、行列换算、事务逆操作与重叠拒绝、块解析、声明键、未闭合 fence 的字面量化、节点切分与回显策略、投影映射、撤销合并、解析缓存、结构编辑事务、删词 / 任务框 / 行内包裹、源码级查找。
- `view`：渲染与回显、视觉折行、源码 ↔ 显示 ↔ 屏幕几何映射、`Intent` 应用与显示列表。
- `theme`：内置主题、TOML / JSON 解析、继承合并、校验与对比度。
- `workbench`：文件树读取、过滤、排序与 Git 状态解析。
- `native`：外壳接线（菜单与命令、输入法、布局、侧栏、剪贴板图片、远程图片、主题实验室与主题工作台）。

`crates/view/tests/frame_golden.rs` 对投影帧与揭示帧做文本化黄金帧比对（`UPDATE_GOLDEN=1` 可重建）；没有像素级截图测试，视觉验证仍通过实际运行完成。

## 15. 非目标

- 不设计富文本影子模型；
- 不设计“渲染态可编辑、再回写源码”的路径：渲染只是表达，输入永远直接落到源码字节；
- 不执行 HTML；
- 不做协作 / CRDT；
- 不做 LaTeX 排版引擎（公式只做样式）。
