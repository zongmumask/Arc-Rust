# 02 · 撤销与 Command 架构

> Arc-Rust 的撤销体系移植自 `ArcPDF-macOS` 的 `UndoAction` + `UndoCoordinator` 命令模式，并以 Rust 的 `Box<dyn Command>` 对称逆命令与 actor 单线程边界重新落地。路径相对于仓库根目录。

## 1. 分层总览

```
egui UI (crates/app)
  ├─ Cmd+Z / Cmd+Shift+Z → Action::Undo/Redo（app.rs:157,163）
  ├─ 原生菜单 Edit ▸ Undo/Redo（native_menu.rs → app.rs:844-845）
  └─ TextEditSession::undo/redo（edit_session.rs:126-132）
                    │ oneshot::Receiver<UndoStatus>
                    ▼
PdfiumActor (mpsc::UnboundedSender<Request>)   crates/worker/src/actor/mod.rs:22
                    │ Request::Undo / Request::Redo（message.rs:272-273）
                    ▼
单线程 worker::run → handle（worker.rs:1114-1147）
                    ▼
DocumentEditor { history: UndoStack, dirty, generation, sessions }  crates/pdfium/src/editor.rs:56
                    │ with_current_document（commands.rs:20-46，thread_local *const Document）
                    ▼
Box<dyn Command>::execute() -> Box<dyn Command>（逆命令）
                    │ 实际 FPDF 调用在 crates/{edit,comment,organize,...}
                    ▼
mark_annotation_dirty / mark_content_dirty / mark_structure_dirty
```

核心设计原则（与 ArcPDF-macOS 一致）：

- **命令自持重放参数**：逆命令不依赖瞬时视图状态或临时 Session 对象（对应 Swift 的不变量 I1：`UndoAction` 强持领域数据、弱持 Document/Session/Tool）。
- **不捕获 PDFium 句柄**：`crates/pdfium/src/commands.rs:16-46` 用 `thread_local! DOCUMENT: RefCell<*const Document>` 在执行期注入文档，`Command` 实例本身保持 Send-safe。
- **引擎段不注册 Undo**：`perform_commit` 只写 PDFium；Undo 由 `DocumentEditor::commit_session` / `commit_sessions_then_save` 或 actor 的直写分支在引擎操作之后注册（对应 Swift 的不变量 I2：后台 `pdfiumQueue` 绝不触碰 `UndoManager`）。

---

## 2. `Command` / `Entry` / `UndoStack`

`crates/pdfium/src/undo.rs`：

```rust
pub trait Command: std::fmt::Debug {                               // :11-22
    fn label(&self) -> &'static str;
    /// Apply the command, returning its inverse. The inverse captures all
    /// replay parameters so undo never depends on ephemeral view state.
    fn execute(&self) -> super::Result<Box<dyn Command>>;
    /// Whether replaying this command rewrites page content (text objects).
    fn touches_content(&self) -> bool { false }
}

struct Entry { undo: Box<dyn Command>, redo: Box<dyn Command> }    // :26-30

#[derive(Debug, Default)]
pub struct UndoStack {                                             // :34-42
    undo: VecDeque<Entry>,
    redo: VecDeque<Entry>,
    limit: usize,
    last_content_touched: bool,
}
```

| 方法 | 行号 | 语义 |
|---|---|---|
| `register(undo, redo)` | `:61-67` | 若 `undo.len() >= limit` 则 `pop_front()`，再 `push_back(Entry{undo, redo})` 并 `redo.clear()` |
| `undo()` | `:88-101` | `pop_back()` → 记录 `entry.undo.touches_content()` → `entry.undo.execute()?` → 把 `Entry { undo: entry.redo, redo: new_redo }` 压入 `redo` |
| `redo()` | `:103-116` | 对称：执行 `entry.redo.execute()?`，压回 `undo` |
| `last_content_touched()` | `:55-57` | 供 `DocumentEditor::after_history_replay` 决定推进哪条脏通道 |
| `remove_session_actions(token)` / `CommandExt::session_token` | `:120-134` | 对应 Swift 不变量 I4（按 `undoToken` 定向清除临时碎片 undo）；**当前全仓无调用方与覆写** |

**对称重放**：优先使用 `execute()` 返回的新逆命令，使参数会变化的执行器（如 `UpdateAnnotationCommand`、`CreateMarkupCommand`）在反复 undo/redo 后仍保持正确。

### ⚠️ 生产环境的栈深度缺陷

`UndoStack` 使用 `#[derive(Default)]`（`undo.rs:34`），`limit` 默认值为 **0**；`DocumentEditor::new` 使用 `UndoStack::default()`（`editor.rs:75`）。按 `register` 的判断，第一次注册后 `undo.len() = 1`，第二次注册立刻 `pop_front` → **当前生产环境有效撤销深度只有 1 步**，且 `UndoStack::new(limit)` 仅在单元测试中调用（`undo.rs:169`），没有配置入口。这是优先应修复的问题。

另一个风险：`undo()` / `redo()` 在 `pop_back()` 之后才调用 `execute()?`（`undo.rs:90-94,105-109`），命令执行失败时该 `Entry` 已被弹出且未压回另一侧栈，历史条目丢失。

---

## 3. `DocumentEditor`：脏状态、代次与历史

`crates/pdfium/src/editor.rs:16-66`：

```rust
pub struct DirtyState {
    pub annotations: bool,         // 注解通道
    pub content_streams: bool,     // 页面内容流通道
    pub document_structure: bool,  // 文档结构通道
}
struct ActiveSession { gate: CommitGate, dirty: bool }
pub struct DocumentEditor {
    document: Document,
    generation: u64,
    dirty: DirtyState,
    dirty_pages: Vec<u32>,
    history: UndoStack,            // 每文档独立，无跨文档 undo
    sessions: HashMap<u64, ActiveSession>,
    next_session_id: u64,
    save_path: Option<PathBuf>,
    _not_send: PhantomData<*const ()>,
}
```

| 操作 | 行号 | 是否推进 `generation` | 说明 |
|---|---|---|---|
| `mark_annotation_dirty(page)` | `:122-127` | **否** | 加高亮/改批注不触发页面瓦片重渲染 |
| `mark_content_dirty(page)` | `:131-137` | **是** | 文本/图片/矢量对象改动；需 `FPDFPage_GenerateContent` |
| `mark_structure_dirty()` | `:139-142` | **是** | 页面增删改/旋转、书签 |
| `register_undo(undo, redo)` | `:145-147` | 否 | 仅 UI/model 侧在引擎操作后调用 |
| `undo()` / `redo()` | `:152-166` | 见下 | `with_current_document` 包裹 `history.undo/redo()`，成功后 `after_history_replay()` |
| `after_history_replay()` | `:171-178` | 条件推进 | `last_content_touched` → `content_streams=true` + 推进；否则 `mark_annotation_dirty(0)` |

两条持久化通道与 ArcPDF-macOS 的 `hasAnnotationModifications` / `hasContentStreamModifications` 一致；`content_generation()`（`editor.rs:102`）返回 `ContentGeneration(self.generation)`，供 `RenderGuard` 作废过期渲染。

---

## 4. 四阶段 `PdfSession` 契约与 `CommitGate`

`crates/pdfium/src/session.rs`（与 `ArcPDF-macOS/Pods/ArcPDFKit/Classes/Infrastructure/PDFSession.swift:11-26` 对应）：

| Arc-Rust | Swift 对应 | 阶段 |
|---|---|---|
| `CommitData: Any + Debug + Send + Sync`（`:16-18`）、`CommitPayload(Arc<dyn CommitData>)`（`:22-35`） | `PDFCommitData` | 载荷 |
| `is_empty()`（`:43`） | `PDFSession.isEmpty` | 空手势短路 |
| `capture_commit_data() -> Option<Self::Data>`（`:45`） | `captureCommitData()` | 阶段 1：主线程捕获 UI 状态 |
| `perform_commit(data) -> Result<()>`（`:48`） | `performCommit(with:)` | 阶段 2：仅写引擎，禁止注册 undo |
| `register_commit_undo(&mut UndoStack)`（`:52`） | `registerCommitUndo()` | 阶段 3：注册 undo |
| `cleanup(&mut self)`（`:54`） | `cleanup()` | 阶段 4：释放瞬态资源 |
| `CommitGate { committed: bool }`（`:60-85`） | `SessionCommitGate`（`NSMapTable` weak key） | 幂等门禁 |

Rust 侧的差异：多了 `cleanup` 与 `Result<()>` 返回值；Swift 的 `PDFVisiblePage`（`PDFSession.swift:23-26`）在 Rust **无对应类型**，Rust 由 `Request::Save { sessions: Vec<(u64, EditCommand)> }`（`message.rs:267-271`）+ `DocumentEditor.sessions` 显式传入待提交会话，而非从可见页反查 `activeSession`。

`WatermarkSession`（`crates/worker/src/actor/session.rs:26-118`）是生产侧唯一实现，`register_commit_undo` 故意 no-op（`:110-113`），实际 undo 由 `commit_session` / `commit_sessions_then_save` 注册；`DeferredSession`（`session.rs:89-165`）目前仅用于测试。

---

## 5. `EditCommand`、逆命令与具体 Command 族

### 5.1 `EditCommand` 与 `inverse()`

`crates/worker/src/actor/edit.rs:52-98`：

```rust
pub enum EditCommand {
    AddWatermark(Box<WatermarkEdit>),
    RemoveWatermark(PageId, String),
    AddWatermarkGroup(Vec<WatermarkEdit>),
    RemoveWatermarkGroup(Vec<WatermarkEdit>),
    EditText(Box<TextEdit>),
}
impl EditCommand {
    pub fn is_empty(&self) -> bool { ... }   // 对齐 PDFSession.isEmpty
    pub fn inverse(&self) -> Self { ... }    // 命令对可由数据直接推导
}
```

`commands_for(&EditCommand) -> (Box<dyn Command>, Box<dyn Command>)`（`session.rs:789-804`）把 `EditCommand` 转换为命令对：`EditText` 走 `TextEditSnapshot::commands()`，其他走 `(ReplayCommand(command.inverse()), ReplayCommand(command.clone()))`。

⚠️ `ReplayCommand::execute`（`session.rs:809-862`）对 `AddWatermarkGroup` / `RemoveWatermarkGroup` 分支是 `unreachable!()`（`:830-832, :850-857`），而 `commands_for` 对 group 同样构造 `ReplayCommand`，重放会 panic。

### 5.2 具体 Command 清单（`crates/worker/src/actor/session.rs`）

| 命令族 | 行号 | 逆命令策略 | `touches_content` |
|---|---|---|---|
| `CreateMarkupCommand` / `RemoveMarkupCommand` | `:134-183` | 捕获 `index`，按 index 删除/恢复 | 默认 false |
| `CreateAnnotationCommand` / `RemoveAnnotationCommand` | `:191-242,383-396` | 按 index | false |
| `UpdateAnnotationCommand` | `:249-282` | `execute` 先快照当前态再写入，返回写入旧态的自身 | false |
| `MoveInkCommand` | `:287-321` | `dx, dy` 取反 | false |
| `CreateFillSignCommand` / `RemoveFillSignCommand` | `:328-379` | 按 index | false |
| `CreateImageCommand` / `RemoveImageCommand` | `:403-451` | 按对象 index | false |
| `SetObjectMatrixCommand` | `:461-499` | `before`/`after` 交换 | false |
| `ReorderObjectCommand` | `:508-538` | `from`/`to` 交换 | false |
| `RotatePageCommand` | `:547-565` | `from`/`to` 交换 | **true** |
| `DeletePageCommand` / `InsertPageCommand` | `:572-611,638-658` | 单页 PDF 备份 `Vec<u8>` | **true** |
| `MovePageCommand` | `:619-636,660-674` | `order`/`inverse` 页序数组 | **true** |
| `DeletePagesCommand` / `InsertPagesCommand` / `InsertBlankPageCommand` | `:684-786` | `export_pages` 备份多页字节 | **true** |
| `TextModelCommand`（`crates/edit/src/text_edit.rs:935-998`） | — | `before`/`after` 交换；`apply_text_model_and_generate_content` | **true** |
| `ReplayCommand(EditCommand)` | `:809-862` | `command.inverse()` | 默认 false（未覆写） |

`touches_content()` 全仓仅 10 处覆写，是「内容命令推进代次、批注命令走廉价路径」的关键分流。

### 5.3 actor 中的会话与直写路径

- `Request::BeginSession`（`worker.rs:1055-1061`）→ `editor.add_session(!command.is_empty())`。
- `Request::CommitSession`（`:1062-1074`）→ `WatermarkSession` + `commands_for` → `editor.commit_session(...)`（门控 + undo 注册 + `mark_annotation_dirty(0)`）。
- `Request::Save`（`:1082-1113`）→ `Vec<PendingSession>` → `editor.commit_sessions_then_save(...)`。
- 直写模板（绝大多数编辑）：`FPDF 操作 → editor.register_undo(undo, redo) → editor.mark_*_dirty`。例如 `PreviewText`（`:252-286`，注释「One reversible action per keystroke」）、`CreateMarkup`（`:366-388`）、`RotatePage`（`:429-442`）、`CreateImage`（`:703-722`）。

---

## 6. UI 侧 Undo/Redo 入口

`crates/app/src/edit_session.rs:16-26,126-191`：`TextEditSession` 持有 `before`/`current: TextModel`、`session_id` 与四个 oneshot；`undo`/`redo` 直接发 `Request::Undo/Redo`，`poll` 把 `UndoStatus` 格式化为状态文本返回（**不回写 UI 侧模型**）。

`crates/app/src/app.rs:635-658` 的 `Action::Undo/Redo`：有 `text_session` 时走 `session.undo/redo`，否则 `actor.undo/redo()` 并 `let _ = rx.try_recv();` 丢弃结果；原生菜单 `:844-845` 转发至 `perform_action`。

---

## 7. 与 ArcPDF-macOS / pdfcraft 的对比

| 维度 | Arc-Rust（当前） | ArcPDF-macOS | pdfcraft |
|---|---|---|---|
| 撤销范式 | **Command 模式**：`Box<dyn Command>::execute() -> Box<dyn Command>` 对称逆命令 | **Command 模式**：`UndoAction::undo()/redo()` + `NSUndoManager` + I1–I4 不变量 | **Memento**：COW `pdfcraft_cos::Document` 快照 + `Edit` ADT 命令 + 两阶段事务 |
| 栈上限 | `limit=0` → 实际 1 步（缺陷） | 无上限（风险） | `MAX_UNDO = 100` |
| 历史元数据 | `label: &'static str`、`touches_content` | `targetDescription` | `Label`（可国际化）+ `Scope`（Full/Metadata/Comments/Form/Links/Content）+ `Keys` + redaction lineage |
| 临时会话碎片 | `remove_session_actions` / `session_token` 已定义未接线 | `undoToken` 定向清除 | UI 层 `EditSession<T,C>` 草稿，独立文档历史 |
| 失败回滚 | `undo()` 先 pop 后 execute，失败丢条目 | 主线程断言 + 幂等门禁 | `begin/run_checked/finish` + 刷新失败回滚 + `show_released` 保底 |

---

## 8. 待实现 / 风险清单

1. **修复 `UndoStack` 默认上限**：`DocumentEditor::new` 显式使用 `UndoStack::new(N)`（建议 100），或为 `UndoStack` 实现带默认容量的 `Default`。
2. **undo/redo 失败原子性**：先 `execute()` 再弹栈/压栈，避免失败丢条目。
3. **手势合并 / coalescing**：`PreviewText` 逐键注册命令，可借鉴 pdfcraft 的 `Edit::Batch` 或 ArcPDF-macOS 规划中的 `AnnotationSyncCoordinator` debounce 合并；`remove_session_actions` / `session_token` 接线后可清除临时碎片。
4. **命令覆盖完整性**：`ToggleUserBookmark`、`SetLayerVisible`、`CreateText`、`DetachImage` / `ReattachImage`、`SetFormFieldValue` 目前未注册 undo；`ReplayCommand` 的 group 分支 panic 需修复。
5. **UI 启用态与标签**：把 `Command::label()` 与 `EditSnapshot.can_undo/can_redo` 接入原生菜单启用态、菜单文案与状态栏；目前 `Action::Undo` 丢弃 `UndoStatus`。
6. **持久化与重开**：`Request::Open` 每次构造全新 `DocumentEditor`，无跨文档 undo、无重开后历史恢复；`save_path` 仅写不读（`editor.rs:64,95-97,273`）。
7. **写盘失败回滚**：`commit_sessions_then_save` 的 `commit_erased` 已改 PDFium 内存后再写盘；写盘失败时内存已变但 undo 未注册（`editor.rs:254-266`），需借鉴 pdfcraft 的 `check_save` + 事务回滚。
