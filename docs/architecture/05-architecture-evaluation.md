# 架构对比与评估：Arc-macOS vs pdfcraft

本文回答两个问题：pdfcraft 的「仲裁表 / 扁平工具 / 数据化 `PendingEdit` / `Scope`」具体是什么；以及用什么维度评估一个 PDF 应用的交互架构。结论面向当前 **egui + PDFium** 的 Arc-Rust。

以下四段代码均为简化示意，行号指向 pdfcraft 中的真实出处。

## 1. pdfcraft 的四个核心机制

### 1.1 扁平工具：工具是数据，不是对象

```rust
// pdfcraft/crates/ui-egui/src/state.rs:59
enum QuickTool {
    Select,
    ColumnSelect,
    Comment(CommentTool), // Highlight / Underline / Note / ...
    Fill(FillTool),
    Field(FieldTool),
    // ... 约 19 个扁平变体
}

// 每帧按工具值分派到各工具模块的无状态函数
fn page_tool_input(cx: &PageToolContext, tool: QuickTool, view: &mut DocView) { ... }
```

工具切换只是改一个 `PdfCraftApp.quick_tool` 字段，不需要 `activate()` / `deactivate()`、不需要创建或销毁 Tool 对象，也不存在一族 ToolController 子类。代价是工具知识分散在若干张需要同步的表里，新增工具要改多处。

### 1.2 仲裁表：一套层表同时决定光标与按下归属

```rust
// pdfcraft/crates/ui-egui/src/canvas/page_cursor.rs:20,53
enum Layer { ToolArea, Text, Link, Comment, Field, Placed, Handle, Editor, Drag }
fn reached_by(tool: QuickTool) -> u8 { /* 只有 Select/Link 触达 Link，只有 Select 触达 Comment */ }

// pdfcraft/crates/ui-egui/src/canvas/page_router.rs:19,86,105
struct Hit { owner: Owner, layer: Layer, icon: CursorIcon, declines_drag: bool }
fn top(hits: &[Hit], tool: QuickTool) -> Option<Owner> { /* tool 可达的最高 layer */ }

// pdfcraft/crates/ui-egui/src/canvas/page_router.rs:165
fn press(&mut self, hits: &[Hit], tool: QuickTool) -> PagePress; // Mine / Free / Elsewhere
```

每个页面模块只负责上报 `Hit`，不自己决定谁赢。按下归属（`PageRouter::press`）与光标结算（`PageCursor::winner`）调用同一张 `top(hits, tool)` 逻辑，因此不会出现「光标显示可拖动、实际拖不动」这类割裂；并有静态检查禁止页面模块绕过 `PagePointer::read` 直接读指针。

### 1.3 数据化 PendingEdit：交互只产出数据，不直接调引擎

```rust
// pdfcraft/crates/engine/src/edit.rs:20（104 个变体）
enum Edit {
    AddAnnotation(NewAnnotation), // Shape::TextMarkup { kind, quads }
    MoveAnnotation { page: usize, index: usize, dx: f32, dy: f32 },
    Batch { label: String, edits: Vec<Edit> },
    // ...
}

// pdfcraft/crates/ui-egui/src/canvas.rs:687
struct DocView { pending_edit: Option<Edit>, /* 手势状态平铺 */ }

// pdfcraft/crates/ui-egui/src/app.rs:692，同帧消费
fn process_pending_edits(&mut self) {
    for edit in self.views.iter_mut().filter_map(|v| v.pending_edit.take()) {
        self.apply_edit(edit); // -> Session::apply -> run_edit -> refresh
    }
}
```

浮动菜单点「高亮」、拖选文本后松手、拖动批注，入口代码各不相同，但全部写同一个 `view.pending_edit`。统一写路径负责权限检查、刷新范围、undo、dirty 与增量保存。注意命令注册表（`COMMANDS`，212 条）只管菜单/快捷键/工具切换，**交互结果不走命令层**。

### 1.4 Scope：每次写操作附带「该刷新什么」

```rust
// pdfcraft/crates/engine/src/history.rs:20,47,100
enum Scope { Full, Metadata, Comments, Form, Links, Content }
fn scope_of(&edit: &Edit) -> Scope { /* AddAnnotation -> Comments */ }

type Snapshot = (Label, CosDocument, Keys, Scope); // MAX_UNDO = 100
```

`Scope` 随快照一起存，undo/redo 时按范围精确重建缓存（如 `Scope::Comments` 只清外观缓存、刷新批注列表，不重渲染页面瓦片）。这使「细粒度刷新」与「撤销系统」共用同一份元数据。

## 2. 两种架构的本质差异

| | Arc-macOS（手搓） | pdfcraft |
|---|---|---|
| 范式 | **事件驱动 + 运行时多态**：Cocoa 把 `NSEvent` 推给 `NSView` 响应链，调用 `ToolController` 协议的子类方法 | **帧驱动 + 数据**：egui 每帧重建 UI，按当前工具值调用纯函数，产出 `Edit` 数据 |
| 三层结构 | WorkMode(6) → ToolController(13，模式级路由器) → Session(23，单次手势状态机) | QuickTool(扁平枚举) → 层表仲裁(`Hit`/`Owner`/`PageRouter`) → `Option<Edit>` |
| 手势状态 | 显式 Session 对象，带 `hitTest` / `commit` / `cancel` / `CommitGate` | 平铺在 `DocView` 字段与各工具局部 `Option<Gesture>` 中 |
| 收口 | `switchToTool` 固定顺序：commitAllActiveSessions → 结束空 session → deactivate → 装新工具 | `cancel_on_escape` → `cancel_pointer_gestures` 一次清所有手势 |
| 写与撤销 | Session 两阶段提交 + `NSUndoManager` + `UndoAction` 命令对象 | `Session::apply` + COW `CosDocument` 快照 + `Scope` 局部刷新 |
| 底层 | PDFium C++ 文档对象 | 自研 `pdfcraft_cos` 对象图 + `hayro` 渲染（**不用 PDFium**） |

一句话：macOS 是**把事件交给对象**，靠对象自己的状态与生命周期维持秩序；pdfcraft 是**把状态摊开成数据**，靠每帧重新仲裁与统一写路径维持秩序。

## 3. 如何评估一个架构：十个维度

评估架构不要数抽象层数或代码行数，核心看两件事：**变更成本**（加一个工具要改几处）和**失效模式**（出 bug 时的表现是否可控、能否被测试挡住）。

| # | 维度 | 评估问题 | Arc-macOS | pdfcraft |
|---|---|---|---|---|
| 1 | **框架契合度** | 是否顺应 UI 框架的事件模型，而不是自建一套对抗它的机制 | 高（Cocoa 响应链原生） | 高（egui 每帧模型原生） |
| 2 | **变更局部性** | 新增一个 PDF 操作/工具，需要改几处、是否容易漏改 | 高（新增 Tool/Session 子类，改动集中） | 中（工具知识分散在多张表，需同步） |
| 3 | **状态显式性** | 手势状态是否可枚举、有明确开始/结束/取消 | 高（Session 对象 + 生命周期） | 低（平铺字段 + 局部 Gesture） |
| 4 | **仲裁一致性** | 光标、按下、拖动、提示是否同源，不会互相矛盾 | 中（光标优先级在 ToolController 内手工排） | 高（同一张 `Layer` 表 + 静态不变量检查） |
| 5 | **写路径收敛** | 权限、undo、刷新、持久化是否共享一条管道 | 中（Session 两阶段提交，但部分操作直写） | 高（所有交互收敛到 `Edit` + `Session::apply`） |
| 6 | **可测试性** | 能否脱离 UI 和底层引擎做单元测试与不变量检查 | 低（依赖 NSView/响应链） | 高（纯 Rust 分层、`#[forbid(unsafe_code)]`、穷举测试） |
| 7 | **异步与竞态** | 慢操作如何不阻塞 UI、如何废弃过期结果 | 中（`document.perform` 串行队列 + `mouseDownGeneration`） | 高（引擎纯函数 + 帧内消费 `pending_edit`） |
| 8 | **复杂度预算** | 类型数量与当前代码规模/团队是否匹配 | 低（13 + 23 个类，偏重） | 中（类型少但中心文件大：`canvas.rs` 3556 行） |
| 9 | **跨端与自动化复用** | 引擎与命令能否被 CLI/Web/MCP 复用 | 低（macOS 专属） | 高（桌面/Web/CLI/MCP 共用引擎） |
| 10 | **演进成本** | 换引擎、换 UI 框架、加新交互模式的代价 | 中（交互层与 Cocoa 强绑定） | 高（分层强制，引擎可替换） |

这套维度也可以反过来用：**当你在两个架构间犹豫时，先确定项目最受限的 2~3 个维度**。例如 PDF 阅读器最受限的是「框架契合度」「仲裁一致性」「写路径收敛」，其次是「状态显式性」。

## 4. 对 Arc-Rust 的结论与落地映射

**选 pdfcraft 作主骨架，借 Arc-macOS 的一个概念（显式交互 Session 生命周期）。** 理由是框架契合度（同为 egui）+ 仲裁一致性 + 写路径收敛 + 可测试性，且它的大部分机制与 PDFium 无关；而 macOS 的 ToolController 协议建立在 Cocoa 响应链上，搬到 egui 等于手工模拟一条假响应链。

| pdfcraft 概念 | Arc-Rust 落点 | PDFium 约束下的调整 |
|---|---|---|
| 扁平工具 | 现有 `WorkMode` / `MarkupTool` / `EditTool` 已具备 | 把 `ReaderState::draw` 里的 `if` 链按工具族拆成模块 |
| 仲裁表 | 新建 `PagePointer` + `Layer`/`Hit`/`PageRouter` | 命中检测经 `PdfiumActor` 异步返回，需保留现有 `request_id` 令牌废弃过期结果 |
| `PendingEdit` | 用 `PendingEdit` 枚举收口 `overlays.rs:635`、`canvas.rs:997` 等 `actor.*` 直连调用 | 消费后仍映射到现有 `Request`（Send-safe 值），**不引入 COW** |
| `Scope` | 扩展现有 `DirtyState` 三通道 + `Command::touches_content()` | `mark_annotation_dirty` 不推进 `generation` 的语义已有，补上 `annotations_changed` 置位 |
| `Session::apply` 的 COW 快照 | **不借** | 保留 `Box<dyn Command>::execute()` 对称逆命令 + `UndoStack` + `PdfSession`/`CommitGate` |
| 显式 Interaction（借自 macOS） | 用轻量 `enum Interaction { SelectAnnotation, DragAnnotation, TextSelection }` 替代 `ink_drag` + `pending_markup_click` + `overlays.annotation` 的分散状态 | 拖动期间仍只做本地矢量预览，抬起一次提交，避免每次 mousemove 跨 actor 重建 `/AP` |

落地顺序建议：先修 `UndoStack::default()` 的 `limit = 0`（当前生产环境实际只有 1 步撤销）→ 建 `PagePointer`/`Layer`/`PageRouter` → 统一 `PendingEdit` 出口与 `Scope` → 最后用轻量 `Interaction` 收拢手势瞬态。`docs/architecture/02-undo-and-command.md` 与 `04-save-mechanism-and-pdfcraft.md` 记录了现有的引擎不变量与待办清单，落地时应以源码为准。
