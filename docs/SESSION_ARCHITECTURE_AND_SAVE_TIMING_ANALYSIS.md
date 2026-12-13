# Session 架构必要性与保存时机综合分析

> 性质：只读静态源码分析 + 架构对比文档。未修改 Arc-macOS / ArcPDFKit / Arc-Rust 的运行时代码，未运行应用，未做帧时间 / IO / 内存 profiling。
>
> 标记约定：
>
> - **【源码】**：当前源码可直接验证，附路径与行号。
> - **【推断】**：基于调用链的架构判断。
> - **【文档】**：仓库内文档描述，已标注与源码的漂移。
>
> 分析对象：
>
> - Arc-macOS：`/Users/Daniel/Projects/ArcPDF-macOS`（`Quill/` 应用层 + `Pods/ArcPDFKit/` 内核层）
> - Arc-Rust：`/Users/Daniel/Projects/Arc-Rust`（`crates/arc-pdf-{ui,view,runtime,engine}/`）
>
> 文档目的：回答三个问题——(1) Rust 是否有必要照搬 macOS 的 Session 架构；(2) Session 与保存是什么关系、保存时机有哪些；(3) 能否把保存简化为"页面滚出、pdfium 资源销毁时再保存"这一个时机。

---

## 0. 结论先行

**【源码 + 推断】** 三个问题的答案分别是：

1. **不需要照搬完整的 UI Session 协议**。Rust 引擎层已经有 `PdfSession` 四阶段协议 + `CommitGate` 幂等栅栏 + actor 唯一写盘入口，保存边界事实上已经以 session 为单位。缺的是 UI 交互态的封装，推荐用**一个 `Interaction` enum + 单一事件分发**的轻量方案，而不是 22 个 Session 类 + 2 个 router。
2. **Session 是"提交单位"，不是"落盘单位"**。macOS 与 Rust 都是两级制：`performCommit` / `commit_erased` 只改 PDFium 内存并置脏；`saveAsCopy` / `commit_sessions_then_save` 才是唯一落盘口。二者不可混为一谈。
3. **不能简化为单一"滚出时保存"时机**。macOS 已经实现了"滚出 → 页销毁 → 提交 + 保存"这条链，但它只是**多条时机中的一条**。关闭窗口 / 退出应用、显式 Cmd+S / 另存为、文件外部改动冲突、无页面归属的文档级改动都覆盖不到。强行简化会造成确定性的数据丢失和语义破坏。

**【推断】** 对 Rust 而言，真正值得做的是**统一 commit boundary**（把 `switch_tool`、`save`、ESC 三处的提交动作打包为一个 `flush_boundary()`），而不是新增保存时机或照搬架构。

---

## 1. 先纠正一个前提：Rust 不是"没有 session"

调研中发现一个常见误解，需要先厘清。**Rust 在保存层已经有完整的 Session 抽象**，缺失的只是 UI 交互层。

| 层 | macOS | Rust | 结论 |
|---|---|---|---|
| 路由器协议 | `ToolController`（`Quill/Tools/ToolController.swift:11`，12 个成员，实现者 `ReadToolController` / `EditController`） | 无对应物；事件在 `PdfView` 4 个监听器里分支 | UI 层确实没有 |
| 手势/交互 Session 协议 | `Session`（`Quill/Edit/Session.swift:52`，约 15 个成员，22 个实现类） | 无对应物；状态平铺在 `PdfView` / `PdfWindow` 字段 | UI 层确实没有 |
| **保存 Session 协议** | `PDFSession`（`Pods/ArcPDFKit/Classes/Infrastructure/PDFSession.swift:11`） | **`PdfSession`**（`crates/arc-pdf-engine/src/session.rs:40`，四阶段：`capture_commit_data` → `perform_commit` → `register_commit_undo` → `cleanup`） | ✅ 已移植 |
| 幂等栅栏 | `SessionCommitGate`（NSMapTable weak，`Session.swift:226-246`） | `CommitGate`（`session.rs:60+`） | ✅ 已移植 |
| 保存归零钩子 | `registerCommitUndo` | `TextEditSession::mark_saved()`（`text_edit_session.rs`） | ✅ 已移植 |
| 工具切换顺序 | `switchToTool`（`UnifiedOverlayController.swift:63-83`） | `ToolState::switch_tool` + `SwitchReceipt`（`tool_state.rs:168`） | ✅ 已移植 |
| 唯一写盘口 | `Document.saveAsCopy()`（`Document.swift:1510`） | `commit_sessions_then_save`（`editor.rs:246`）+ actor `Save` | ✅ 已移植 |

**【源码】** `crates/arc-pdf-engine/src/session.rs:1-10` 明确写着 "Mirrors `ArcPDFKit/Classes/Infrastructure/PDFSession.swift`"，并强调 "no raw PDFium handle crosses the actor boundary"。

**【推断】** 所以准确表述是：**Rust 有"保存 session"，没有"交互 session"**。上一轮讨论的 read 模式行为缺失，本质是 UI 交互层抽象未移植，而不是保存层 session 缺失。

---

## 2. 架构分析：要不要补 UI Session

### 2.1 macOS 的 Session 架构真正解决了什么

**【源码】** macOS 实际上是两层协议，22 个具体 Session 类。它解决的问题分两类：

**有语义价值、值得保留的设计：**

1. **两阶段提交的线程纪律**（`Session.swift:120-139`）：主线程 `captureCommitData()` 抓不可变快照 → `document.perform` 串行队列 `performCommit` 写 PDFium → 回主线程 `registerCommitUndo()`。不变量 I2「UndoManager 只允许主线程访问」靠协议固化。
2. **幂等栅栏**（`Session.swift:226-246`）：weak-key `NSMapTable` 保证同一 session 只真正提交一次，防止关窗时 `Document.save()` 与 `deinit → commitAllActiveSessions()` 双路径重复 `FPDFPage_InsertObject`。
3. **统一收口边界**（`UnifiedOverlayController.swift:63-83`）：`switchToTool` 固定顺序 = clear alignment → commitAllActiveSessions → **endEmptySessions** → dismissPanel / clearSelection → deactivate / activate。空 session 若不 cleanup，选区 / 虚线框会残留。
4. **就地编辑的命中判定**（`EditController.swift:173-246`、`ReadToolController.swift:230-240`）：`session.hitTest(at:)` 决定"点击落在活动会话内 → 转发；在外 → commit/cancel 后结束"。
5. **手势态封装**：`TextSelectionSession.swift:34-58` 有 13 个手势字段；`InkDrawingSession.swift:66-94` 有 strokes / layers / currentStroke / color / lineWidth 等。

**属于历史包袱、不该照搬的部分：**

1. **瞬态与持久会话共用一套协议**：`TextSelectionSession.swift:21` 的 `isEmpty` 恒为 `true`、无 commit，却仍要实现整套协议，导致 `Session.swift:145-223` 出现 13 个空默认实现。
2. **Swift 类型系统绕路**：`CommitData: PDFCommitData` 协变 witness、两个 `performCommit(with:)` 重载、`commit()` 与 `commitCore()` 双轨、weak-key 全局表——这些都是为 AppKit / Swift 协议共存服务的。
3. **幂等栅栏源于多提交路径历史**：Rust 已用单一 actor 串行 worker + `editor.rs:246` 唯一写盘入口收敛，无需再复制一层。
4. **router 里的异步补偿态才是真复杂源**：`ReadToolController.swift:43-65` 的 `mouseDownGeneration / pendingMarkupAnnot / latestDrag / pendingMouseUp / latestOutsideDrag / pendingOutsideMouseUp` 是为"后台元素检测晚于手势"和"点击 vs 拖拽歧义"打的补丁，与 Session 协议本身无关。

### 2.2 Rust 现状的够用点与复杂点

**【源码】够用的部分：**

- `SelectionState`（`pdf_view/selection.rs:39`）注释明确：*"deliberately not a `PdfSession`: selection has no document mutation and must not participate in save/undo"*。这个判断比 macOS 把 `TextSelectionSession` 塞进 Session 协议更干净。
- `ToolState::switch_tool`（`tool_state.rs:168`）返回 `SwitchReceipt`，`pdf_window.rs:1712` 按 receipt 执行，与 Swift 顺序逐条对齐。
- 保存事实上以 session 为边界：`pdf_window.rs:926 save()` → `commit_pending_annotations` → `commit_data()`（可见页 + 非空 session）→ actor `commit_sessions_then_save` → `mark_saved()` 归零。

**【源码】开始复杂的部分（量化）：**

- `PdfView` 约 50 个字段（`pdf_view.rs:116-209`），其中约 20 个是交互 / 手势态：`active_sessions`、`tool_state`、`pages_view_active`、`fillsign_points`、`selected_annotation`、`selection`、`hover_text / hover_token / last_hover_point`、`mark_style`、`draw_color / opacity / line_width`、`drawing`、`edit_hover`、`edit_frame`、`draft_edits` …
- `PdfWindow` 57 个字段（`pdf_window.rs:390-481`），约 17 个交互态。
- **同一套 5 路分支写在四个监听器里**：`pdf_view.rs:1937 / 2007 / 2066 / 2105` 的 down / move / up / up-out 都是 `pages_view_active → FillSign → Edit(Text|Image|Link) → drawing → selection`，约 15 处 `WorkMode::` 判定 + early return。
- `PdfWindow` 有 15 处 `cx.subscribe`、9 个 `commit_*` 方法——复杂度总量与 macOS 的 22 Session + 2 router 同构，只是从"类"搬到了"字段 + 方法 + 订阅"。
- **耦合点**：一次文本编辑跨 3 个 owner（`PdfView.edit_frame` + `PdfWindow.text_session/text_caret/marked_text` + actor `text_session_id/command`）；新增一个工具要同时改 4 处。

### 2.3 三种方案对比

| 方案 | 改动面 | 解决 | 不解决 | 对保存的影响 |
|---|---|---|---|---|
| **A. 完整照搬 Session 协议** | 最大：trait object / 大 enum + 2 个 router + 22 实现类 + 重构 50/57 字段 | 状态封装、统一 hitTest、生命周期收口 | GPUI 无继承；`Entity<T>` / `FocusHandle` / 闭包不能跨 actor 边界；异步检测补偿；**与已有 `PdfSession` 形成双 session 概念冲突** | 反而复杂：UI session 要快照化才能过 actor 边界，等于在 `PdfSession` 上再叠一层翻译 |
| **B. 轻量 `Interaction` enum + 单一分发**（推荐） | 中等：主要动 `pdf_view.rs` 字段 + 4 个监听器；actor 与 `engine/session.rs` 不动 | 互斥状态不可能同时非空；路由分支只写一处；新增工具只加一个 enum 分支；hitTest / 光标可集中 | `PdfWindow` 面板 / 草稿态收敛；actor session id 同步（本就该 actor 管） | `Interaction` 只需暴露与现有 `active_sessions` 同形态的 `commit_data()`，保存路径几乎零改动 |
| **C. 维持现状 + 局部改进** | 最小：抽 `route_pointer(phase, pos)`；互斥字段加 `debug_assert!`；`commit_*` 收拢为 `flush_boundary()` | 消除重复分支、降低遗漏提交风险 | 互斥状态无编译期保证；新增工具仍需多点修改 | `flush_boundary()` 正是保存时机简化的直接抓手 |

**方案 B 的形态建议：**

```rust
enum Interaction {
    None,
    TextSelect(SelectionState),
    Draw(DrawingDraft),
    TextEdit(TextEditSession),
    ImageEdit(/* ... */),
    LinkEdit(/* ... */),
    FillSign(/* ... */),
}
```

`PdfView` 用 1 个字段替换约 20 个平铺交互字段；4 个鼠标监听器收敛为 1 个 `dispatch(phase, point)`。

### 2.4 推荐与理由

**【推断】推荐方案 B，保留现有 actor 四阶段提交协议。**

1. **Rust / GPUI 约束**：无继承、Entity 组件式、actor 要求 Send-safe 快照。多态 Session 对象持有 `Entity` / `FocusHandle` / 闭包，天然过不了边界。
2. **避免双 session 概念**：引擎层已有 `PdfSession` + `CommitGate` + `DeferredSession` 且已在保存路径工作；再加 UI Session 协议会让团队分不清"哪个 session 才是提交单位"。
3. **痛点对症**：真问题是"互斥字段可同时非空 + 5 路分支重复四次 + 新增工具改四处"，enum + 单一 dispatch 正好解决，不需要多态和继承。
4. **read 模式保持现状**：`SelectionState`（瞬态）与 markup command（持久）分离的设计比 macOS 统一 Session 更合理。
5. **macOS 的复杂大部分是 AppKit 包袱**：22 个 Session 中大量只是不同 commit 数据形状。

---

## 3. 保存时机全景

### 3.1 概念分层：提交 ≠ 落盘

**【源码】这是理解全部保存时机的关键。**

| 概念 | macOS | Rust | 作用 |
|---|---|---|---|
| 内存提交 | `Session.performCommit(with:)`（`Session.swift`，在 `document.perform` 串行队列） | `commit_erased`（`editor.rs:281`） | 把草稿写进 PDFium 内存对象，注册 undo 材料 |
| 落盘 | `Document.saveAsCopy()`（`Document.swift:1510-1518`）→ `writeWithContentGeneration()` → `FPDF_SaveAsCopy` → 原子 `replaceItemAt` | `commit_sessions_then_save`（`editor.rs:246`）→ `save::save_document` | 为脏页 `GenerateContent`，写文件，成功后清脏标记 |
| 完整保存 | `Document.save()`（`Document.swift:1450`）= capture + commit 可见页 session + saveAsCopy + 主线程 registerCommitUndo | `PdfWindow::save()`（`pdf_window.rs:926`）= commit_pending_annotations + commit_data + actor.save + mark_saved | 用户语义上的"保存" |

**【源码】Rust 的 `commit_sessions_then_save` 顺序**（`editor.rs:246-279`）：

```
commit_erased（逐个 pending session）
  → flush_dirty_content（脏页 GenerateContent）
  → save_document（写盘）
  → register undo（仅写盘成功）
  → clear dirty flags
```

**【源码】但有一个必须知道的实现现状：session 提交循环在运行中几乎是空转。**

- 绝大多数编辑在 worker 上**立即写入内存中的 PDFium 文档**。文本逐键走 `Request::PreviewText`（`actor/worker.rs:190-224`）→ `apply_text_model_and_generate_content`（`text_edit.rs:496-511`）→ `register_undo` → `mark_content_dirty`；其余 markup / annotation / fillsign / 页面操作走 `worker.rs:300-630`，都是"写 PDFium + register_undo + mark_*_dirty"。
- 唯一调用 `actor.begin_session` 的 UI 路径是 `pdf_window.rs:1203-1213`（文本会话），但它只把 id 存进 `window.text_session_id`，**没有调用 `set_active_session` / `begin_tool_session` 把 command 注入 `PdfView.active_sessions`**。全仓检索确认 `begin_tool_session` / `set_active_session` 除定义外无任何调用方。
- 因此 `PdfView::commit_data()`（`pdf_view.rs:940-950`）实际恒返回空 vec → `Save` 的 `sessions` 恒为空 → `commit_sessions_then_save` 的 session 循环空转。真正让编辑落盘的是 `flush_dirty_content()` + `save_document()`。
- `end_text_session`（`:1690-1707`）调 `actor.end_session(id)` 是**取消槽位**而非提交，因为工作已逐键写内存；`TextEditSession::mark_saved()` 只修正 UI 的 Save 按钮状态。

**【推断】** 这意味着"Session 是提交单位"在 Rust 当前实现里**名义上成立、实际不成立**：真正的落盘单位是 `dirty_pages` + 内存文档快照。这是分析保存时机简化时必须考虑的现实——四阶段协议是完整且经过测试的基础设施，但尚未接入主运行链路。上面的顺序保证"写失败保留脏标记、undo 不为未发生的写入注册"，是正确的两阶段语义，只是当前没有 session 数据经过它。

### 3.2 macOS 的全部保存 / 提交触发时机

**【源码】按类别列出（完整清单）：**

**A. 显式落盘（用户意图明确）**
1. Cmd+S：`AppDelegate+Menu.swift:163-168` → `document.save()`
2. 另存为：`AppDelegate+Menu.swift:170-195` → 更新路径 + `document.save()`
3. 标题菜单 Save / Save As：`PDFWindowController.swift:427-484`
4. 外部文件改动冲突 "Save Anyway"：`PDFWindowController.swift:279-291`

**B. 关闭路径（兜底落盘）**
5. 关窗口：`PDFWindowController.swift:533-552` → `commitPendingPageChangesSync()` → 逐 tab `isModified` → `DocumentSaveManager` 弹窗
6. 退出应用：`AppDelegate.swift:251-296` → 逐 tab `handleDocumentSave`
7. 关 tab：**【源码】当前无保存**——全仓无 `onTabClose =` 赋值；菜单 "closeTabPage" 实际调 `window.close()`，走整窗路径

**C. 页资源回收时落盘（用户设想的机制，macOS 已有）**
8. `PageView.deinit`（`PageView.swift:122-185`）：
   - `guard !document.isWillClose`（`:126`）——**文档关闭时跳过**
   - 主线程 capture + cleanup（`:134-144`）
   - `document.perform` 中 `performCommit`（`:157`）
   - 若 `hasChanges`（有 session / `hasContentStreamModifications` / `hasAnnotationModifications`，`:160-172`）→ `saveAsCopy()`（`:176`）
   - 主线程 registerCommitUndo（`:182`）
9. 触发链：滚动 → `DocumentView.removeInvisiblePages`（`:304-329`，延迟 0.15s）→ `removeFromSuperview` → `visiblePageViews[index] = nil` → deinit。判定基于 `preloadVerticalMargin` 扩展区，**不是严格可视区**。
10. **关键反例**：`PDFViewController.deinit:84` 先置 `document.isWillClose = true`，使页回收保存全部跳过——关窗 / 退出完全依赖 B 类路径。

**D. 只提交到内存、不落盘**
11. `commitAllActiveSessions`（`UnifiedOverlayController.swift:96-131`）：在 `switchToTool`（`:69`）、`deactivateAllTools`（`:151`）、`deinit`（`:60`）调用
12. `switchToWorkMode(.edit)`（`:169`）会触发 `switchToTool` → commit；`.markup/.fillSign/.prepareForm` 只换 toolbar、不走 commit
13. 工具自身 mouseUp 提交：`PenTool.swift:127`、`HighlighterTool.swift:127`、`ShapeTool.swift:145/172`、`StickyNoteTool.swift:62`、`EditController.swift:481`、`EraserTool.swift:124` 等
14. undo / redo：`PDFViewController.swift:320-350`，无 save
15. 页组织 commit（`PageOrganizerModel.swift:556-603`）：内存改 PDFium + `markDocumentLevelChanged()`，注释明确"落盘推迟到关闭 / Cmd+S / 退出"
16. 缩放变化（`UnifiedOverlayController.swift:262-265`）：只 clearSelection + dismissPanel
17. 应用失焦 / 进后台（`UnifiedOverlayController.swift:266-271`）：只 endTemporaryPan，**无保存**

**E. 派生文件写入（非主文档保存语义）**
18. OCR / 水印批处理：`OCRBatchJob.swift:66`、`WatermarkBatchJob.swift:63`、`OCROptionsViewController.swift:295` → `saveAsCopy()`
19. 加密另存：`Document+Encryption.swift:65-118` → 直接 `FPDF_SetEncryption` 写新文件，**不经过 session 提交**

**【文档漂移提示】** `docs/performance/save-flow.md:46-70` 描述的 `saveSilently` 静默保存与当前代码不符，现为弹窗确认式；以源码为准。该文档 `:139-140` 明确"不引入周期自动保存，接受内存态崩溃丢失"。

### 3.3 Rust 的保存 / 提交触发时机

**【源码】完整清单：**

**A. 落盘**
1. **唯一入口**：Cmd+S / Save action → `pdf_window.rs:4856 .on_action(Save)` → `PdfWindow::save()`（`:926`）
   - `commit_pending_annotations` → `commit_data()`（严格可视页 + 非空 session）→ `actor.save()` → `commit_sessions_then_save`
   - 成功后 `mark_saved()` + generation 回传
2. **无其他落盘路径**：关闭窗口（`platform/native.rs` / `menu.rs:254 remove_window`）**不触发保存**；无自动保存；无 periodic save。

**B. 内存提交 / session 生命周期**
3. `begin_text_edit`（`pdf_window.rs:1204`）→ `actor.begin_session(EditText)` → `reader.begin_tool_session`
4. `end_text_session`（`:1633`）→ `actor.end_session(id)` → `inspector_open = false`
5. 每个 edit 操作（如 `set_text_font_size`）→ actor EditText → `mark_content_dirty` + `GenerateContent`（`text_edit.rs:490-506`）→ 内存已一致，落盘推迟
6. `switch_tool`（`:1712`）→ `commit_pending_annotations` + actor session commit/end
7. ESC → `ToolState::escape()` + `EndSession`
8. `save()` 前也调用 `commit_pending_annotations`（`:935`）
9. `active_sessions` 按页存储（`pdf_view.rs:920-936`），`commit_data()`（`:940`）按**严格可视页**过滤

**C. 页面资源销毁**
10. `PdfView::schedule_removal`（`pdf_view.rs:1550-1575`）：`REMOVE_DELAY = 150ms`（`:77`，与 macOS 的 `asyncAfter(0.15)` 完全一致）→ `pages.retain` → `page.drop_guards()`
11. `PageView::drop_guards`（`page_view.rs:375-382`）：只清 `preview_guard` / `tile_guards` / generations——**【源码】不提交 session、不保存**
12. 预览 / 瓦片缓存按字节预算 LRU 淘汰（`runtime/cache.rs:95/108/178`），与编辑数据解耦

**D. 关键差异**

| 维度 | macOS | Rust |
|---|---|---|
| 页销毁时提交 + 保存 | ✅ `PageView.deinit` | ❌ `drop_guards` 只放渲染 guard |
| 落盘路径数量 | 多（Cmd+S / 另存 / 关窗 / 退出 / 冲突 / 页销毁 / 批处理） | 1（Cmd+S） |
| 关闭窗口保存 | ✅ 逐 tab 弹窗 | ❌ 直接 remove_window |
| 脏标记 | `isModified` 聚合 document/page 级 | `editor.dirty / dirty_pages` |
| generation 推进 | 内容流修改时 | `mark_content_dirty` → `advance_generation` |

---

## 4. "简化为滚出时保存"可行性分析

### 4.1 macOS 的现实：这个时机已经存在，但不是唯一

**【源码】** 用户设想的机制在 macOS 中已经实现（`PageView.deinit` → commit + `saveAsCopy`），但它只是 19 条时机中的一条。macOS 的设计意图是**分层兜底**：

- 显式保存（用户意图）→ 立刻落盘
- 页回收（资源生命周期）→ 顺带落盘，避免滚远后丢失
- 关闭 / 退出（进程生命周期）→ 最后兜底
- 工具 mouseUp / 切模式 → 只提交到内存，批量在下次 save 落盘

### 4.2 为什么不能简化为单一时机

**【源码 + 推断】十条风险点：**

1. **滚出判定 ≠ 可视区**：macOS 用 `preloadVerticalMargin` 扩展区 + 0.15/0.3s 延迟。长时间停留单页编辑将永不落盘。
2. **关闭路径被掐断**：`isWillClose` 使 `PageView.deinit` 在关闭时跳过保存。若同时去掉关窗保存，所有未滚出页改动必丢。Rust 当前关窗本来就不保存，更早丢失。
3. **显式语义不可取代**：Cmd+S / 另存为 / 冲突时 "Save Anyway" 是用户对"此刻写盘"的明确预期，跨应用 / 跨 tab 一致性依赖它。
4. **无页面归属的改动**：文档级改动（OCG 图层、书签 / 大纲 / 标签）和页结构改动（插入 / 删除 / 重排）没有 PageView 可挂靠，滚出时机覆盖不到。
5. **跨 tab / 多窗口同文件**：未落盘改动对其他 tab 和外部应用不可见，且会触发外部文件修改监控弹窗。
6. **编辑期间页面一直可见**：表单填写、便签内容、文本编辑过程中页面不滚出，滚出时机救不了崩溃 / 退出。
7. **崩溃恢复**：当前已接受"内存态在落盘前丢失"的产品取舍；进一步收敛会扩大丢失面到全部未滚出页。
8. **性能反效果**：`saveAsCopy` 是全量重写整文件（flag 0），滚出频率远高于关窗，简化反而增加 IO；原子写架构下无法靠增量省 IO；还会丢数字签名。
9. **导出 / 加密读内存 handle**：若后续基于磁盘重载（Load from Disk），会看到旧内容。
10. **幂等栅栏只防重复 commit**：若只剩滚出一条路径，需重新验证 undo 注册时机（I2 主线程约束）与 cleanup 顺序不回退。

### 4.3 但可以做"有序收敛"

**【推断】** 虽然不能简化为**一个**时机，但可以简化为**三类、各有明确职责**：

| 类别 | 时机 | 动作 | 理由 |
|---|---|---|---|
| **显式** | Cmd+S / 另存为 | 全量 commit + 落盘 | 用户意图，必须即时 |
| **生命周期兜底** | 关窗 / 退出 / 页销毁 | commit + 落盘（有脏才写） | 防止丢失；页销毁与 macOS 对齐 |
| **内存提交** | 工具 mouseUp / 切模式 / ESC | 只 commit 到内存 + 注册 undo | 批量，等下一次落盘 |

**【推断】对 Rust 的具体建议（按优先级）：**

1. **P0：补关闭窗口保存**。当前 Rust 关窗直接 `remove_window`，未保存编辑必丢。这是比"简化时机"更紧迫的问题。做法：`on_close` 回调中检查 editor dirty / `active_sessions`，调用 `save()` 或弹确认。
2. **P1：把三个 commit boundary 收拢为 `flush_boundary()`**。`switch_tool`、`save`、ESC 三处目前各自显式调用 `commit_pending_annotations` / `commit_active_sessions` / `clear_selection`，打包后避免遗漏。
3. **P2：在 `schedule_removal` 的 `drop_guards` 前，对"有脏的页"做一次内存提交 + 条件落盘**，与 macOS `PageView.deinit` 对齐。注意：必须保留显式保存与关窗保存，不能删。
4. **P3：接通 session 提交循环，并把 `commit_data()` 的可视页过滤与 `dirty_pages` 对齐**。当前 `commit_data` 按严格可视页过滤 session，而 `dirty_pages` 可能包含已滚出的页。因为 session 循环实际空转、编辑已即时写内存，暂时无害；但一旦按 P2 把提交移到页销毁点，这个过滤会直接变成丢数据的原因。二者必须同步处理。

---

## 5. 最终建议汇总

| 问题 | 结论 |
|---|---|
| 要不要照搬 macOS Session 架构？ | **不要**。保留引擎层 `PdfSession`，UI 层用 `Interaction` enum + 单一 dispatch（方案 B） |
| 现在 Rust 如何处理？ | 保存层有完整 session 基础设施但主链路空转；编辑逐键即时写内存 + dirty 标记；交互层是平铺字段 + 4 处重复分支；落盘只有 Cmd+S 一条路 |
| Session 与保存的关系？ | **设计上** session 是提交单位、dirty 是物理重写范围；**实际** Rust 落盘只依赖 dirty_pages + 内存文档，session 循环空转。二者需先对齐再谈简化 |
| 能否简化为"滚出时保存"？ | **不能**。macOS 已实现该时机但保留 18 条其他路径；Rust 更缺关窗兜底，简化会造成确定性数据丢失 |
| 真正该做什么？ | 补关窗保存（P0）→ 统一 `flush_boundary()`（P1）→ 页销毁时条件保存（P2）→ 接通 session 提交循环 / 对齐可视页过滤与 dirty_pages（P3） |

**【推断】补充一个优先级更高的现实问题**：Rust 关窗时 `PdfWindow` 没有 `on_close` 注册（全仓仅 `platform/native.rs` 注释提及），`CloseTab` 直接 `window.remove_window()`（`menu.rs:250-258`）；actor 在所有 sender 释放后退出并 `drop(editor)`（`worker.rs:872-886`），**内存中的未保存编辑直接丢弃**。macOS 用 `DocumentSaveManager` 弹窗兜底（关窗 `PDFWindowController.swift:533-552`、退 App `AppDelegate.swift:251-296`）。在做任何"保存时机简化"之前，这个 P0 缺口必须先补上。

---

## 附录：关键文件索引

**macOS**
- `Quill/Edit/Session.swift:52-246`：Session 协议、两阶段提交、幂等栅栏
- `Quill/Tools/ToolController.swift:11-65`：路由器协议
- `Quill/Tools/ReadToolController.swift:43-65,354-416,669-755`：异步补偿态、hover、光标
- `Quill/Controllers/UnifiedOverlayController.swift:63-131,155-208`：switchToTool / 模式切换
- `Quill/PDFKit/View/PageView.swift:122-185,615-756`：页销毁保存、hover 虚线框
- `Quill/PDFKit/View/DocumentView.swift:304-329`：滚出页回收
- `Pods/ArcPDFKit/Classes/PDFium/Document.swift:1450-1604`：save / captureSaveData / saveAsCopy
- `docs/performance/save-flow.md`：保存设计文档（部分描述已与源码漂移）

**Rust**
- `crates/arc-pdf-engine/src/session.rs:1-60`：PdfSession 四阶段协议 + CommitGate
- `crates/arc-pdf-engine/src/editor.rs:115-142,246-279`：脏标记、唯一写盘入口
- `crates/arc-pdf-runtime/src/actor/worker.rs:759-790`：actor Save handler
- `crates/arc-pdf-view/src/tool_state.rs:108-199`：ActiveSession / SwitchReceipt / switch_tool
- `crates/arc-pdf-view/src/pdf_view.rs:116-209,920-984,1328-1347,1550-1575,1937-2116`：字段、session 管理、页创建 / 销毁、鼠标分发
- `crates/arc-pdf-view/src/pdf_view/selection.rs:39`：SelectionState（瞬态，不参与保存）
- `crates/arc-pdf-view/src/text_edit_session.rs:1-50`：TextEditSession + mark_saved
- `crates/arc-pdf-ui/src/pdf_window.rs:390-481,926-967,1712-1764,4856`：字段、save、switch_tool、Save action
- `docs/PDF_WINDOW_MIGRATION.md:25,53-55`：原始设计意图（"纯状态机 + 完整 Tool/Session 属后续范围"）

---

## 附录二：实施记录（2026-12-13）

按 P0→P3 优先级完成实施。以下记录实际落地的改动与一处主动调整的决策。

### P0 关窗保存兜底 ✅

- `crates/arc-pdf-runtime/src/actor/message.rs`：新增 `IsDirty(Reply<bool>)` 消息。
- `crates/arc-pdf-runtime/src/actor/worker.rs`：处理 `IsDirty`，返回 `editor.dirty().any()`。
- `crates/arc-pdf-runtime/src/actor/mod.rs`：新增 `PdfiumActor::is_dirty()`。
- `crates/arc-pdf-ui/src/pdf_window.rs`：
  - 新增 `close_after_save` 字段。
  - `observe_window_bounds` 注册 `on_window_should_close`：同步回调里 spawn 异步 dirty 查询；干净则关闭，脏则设置 `close_after_save` 并调用 `save()`，由 save 完成回调关闭窗口；保存失败保持窗口打开以便重试。
  - `save()` 完成回调在成功且 `close_after_save` 时调用 `remove_window()`。

**为什么不用 `on_window_closed`**：GPUI 的该回调触发时窗口已不可访问，无法再发起保存。

### P1 统一提交边界 ✅

- `crates/arc-pdf-ui/src/pdf_window.rs`：新增 `flush_boundary(cx)`，封装 `commit_pending_annotations`（笔迹草稿 → actor）。
- `save()` 与 `switch_tool()` 改为调用 `flush_boundary()`，消除两个路径的重复代码。
- ESC（`cancel_tool`）**刻意不调用**——取消语义必须丢弃草稿而非提交。

### P2 页资源销毁点条件落盘 ✅

- `crates/arc-pdf-view/src/pdf_view.rs`：
  - 新增 `PageResourcesReleased(Vec<usize>)` 事件与 `EventEmitter` 实现。
  - `schedule_removal` 在移除 PageView / `drop_guards()` 后 emit 该事件。
- `crates/arc-pdf-view/src/lib.rs`：导出事件。
- `crates/arc-pdf-ui/src/pdf_window.rs`：
  - 订阅事件设置 `pending_page_release_save` 标志（async dirty 检查不能在同步订阅回调里发起需要 Window 的 save）。
  - `render()` 消费标志：spawn 异步 `is_dirty()` 查询，脏且无在途 save 时调用 `save()`。

**注意**：显式保存与关窗保存**全部保留**，P2 只是增加一条兜底路径，符合文档"不能简化为单一时机"的结论。

### P3 session 提交循环：部分实施（有意的保守决策）

**已做**：`crates/arc-pdf-view/src/pdf_view.rs` 的 `commit_data()` 与 `active_sessions_for_commit()` 移除"严格可视页"过滤，改为返回所有非空 session。原因：P2 启用后，页面可能在编辑后被滚出再保存，原过滤会直接丢弃这些 session 的数据。

**未做（有意）**：没有把文本编辑接入 `commit_session` 循环。原因：

1. 当前文本编辑走 `Request::PreviewText` 已经**逐键写内存 + `register_undo`**（`worker.rs:190-224`）。
2. `commit_session`（`worker.rs:739-751`）会再次 `perform_commit`（重复写 PDFium）+ 再次 register undo。
3. 接通会造成重复写入与 undo 栈污染，属于**破坏性改动**，不是简单接线。
4. 引擎注释明确这是有意设计：四阶段协议是完整基础设施，但主链路采用"即时写内存 + dirty 标记"路径。

**结论**：在现有架构下，session 循环空转是**可接受现状**；P0/P1/P2 已经在更高层保证了数据不丢失。要真正接通 session，需要先重构文本编辑写入路径（改为草稿态 + 提交时一次性写），属于另一个量级的工作，建议单独立项评估。

### 验证

- `cargo check -p arc-pdf-ui` / `cargo test -p arc-pdf-ui -p arc-pdf-view -p arc-pdf-runtime`：全部通过（17 + 4 项测试）。
- `cargo build -p arc-pdf-app` 成功；应用已重启，渲染日志无报错。
- 未做交互式验证（关闭窗口触发保存、滚动触发保存）— 需要人工点击确认。
