# 01 · 消息派发与事件入口

> 适用范围：当前 egui/eframe 架构（`crates/app`、`crates/worker`、`crates/pdfium`）。旧 GPUI 版文档 `docs/SESSION_ARCHITECTURE_AND_SAVE_TIMING_ANALYSIS.md` 中的路径与行号已失效，请以本文为准。所有路径相对于仓库根目录。

## 1. 总览

Arc-Rust 的消息流是**「原生入口 → eframe 每帧逻辑 → UI 交互 → Actor 单向消息 + oneshot 回复 → 轮询回环」**，没有任何跨线程共享的可变 PDFium 状态：

```mermaid
flowchart LR
  subgraph Native["macOS 原生入口"]
    M["NSMenu item<br/>tag = group*1000+index"]
    D["WinitApplicationDelegate<br/>reopen"]
    CLI["argv → initial_pdf_paths"]
  end
  subgraph Frame["eframe 每帧（logic → ui）"]
    K["ActionRegistry::consume<br/>Cmd+Z / Cmd+S / ..."]
    Q["native_menu::take_actions<br/>dock_reopen::take_request"]
    UI["App::ui → ReaderState::draw<br/>NavigationState / OverlayState / Toolbars"]
    POLL["poll_* 系列 try_recv"]
  end
  subgraph Actor["arc-pdfium-actor 线程"]
    TX["mpsc::UnboundedSender&lt;Request&gt;"]
    W["worker::run FIFO<br/>handle match request"]
    GATE["PdfiumGate 优先级队列<br/>单 permit"]
  end
  subgraph Pdfium["PDFium 进程全局串行"]
    SER["serial::with_pdfium<br/>可重入 Mutex"]
    DOC["DocumentEditor / Document / Page"]
  end

  M -->|QUEUE + request_repaint| Q
  D -->|AtomicBool + request_repaint| Q
  CLI --> Frame
  Q --> K --> UI
  K --> POLL
  UI -->|PdfiumActor 方法 + oneshot::channel| TX
  TX --> W --> GATE --> SER --> DOC
  DOC -.->|oneshot::Sender&lt;Result&lt;T,ActorError&gt;&gt;| POLL
  POLL -->|request_repaint / 16ms| Frame
```

两层串行边界的必要性：

1. `PdfiumGate`（`crates/worker/src/pdfium_gate.rs:24-142`）：进程级 `OnceLock<Arc<PdfiumGate>>`，内含 `PriorityRenderQueue`（容量 64，按 `(priority, seq)` 排序、去重、满队列淘汰最低优先级）+ `Mutex<GateState>` + `Condvar`，`GateTicket::enter()` 阻塞直到成为队头，`GatePermit::drop` 释放下一个。
2. `arc_pdfium::serial::with_pdfium`（`crates/pdfium/src/serial.rs:16-58`）：进程级 `OnceLock<Mutex<()>>` + `thread_local! LOCK_DEPTH`，**可重入**（同线程嵌套只增深度），因为 PDFium 的字体映射等进程全局状态未同步，且 wrapper 方法会相互组合（如 `Document::render_page` → `Page::load` + `render_region`），普通 `Mutex` 会自死锁。

---

## 2. 事件入口

### 2.1 应用启动

`crates/app/src/main.rs:31-60`：

```rust
let initial_paths = initial_pdf_paths();                    // :33 读取 std::env::args_os()
let options = eframe::NativeOptions {
    viewport,                                               // 1280×860，透明无标题栏
    renderer: eframe::Renderer::Wgpu,
    persistence_path: eframe::storage_dir("com.arc.pdf"),
    ..Default::default()
};
eframe::run_native("Arc PDF", options,
    Box::new(move |cc| Ok(Box::new(ArcPdfApp::new(cc, initial_paths)))));
```

`ArcPdfApp::new`（`crates/app/src/app.rs:301-354`）安装三处原生接缝：

- `dock_reopen::install(&cc.egui_ctx)`（`:302`）
- `native_menu::install(&cc.egui_ctx)`（`:303`）
- `paint::install(cc)`（`:312`）：从 `cc.wgpu_render_state` 取出 `target_format`，把 `PaintResources` 写入 `callback_resources`。

**注意**：当前没有显式 Apple Events（`NSAppleEventManager`）处理器，也没有覆写 `eframe::App::raw_input_hook`（eframe 0.38.1 默认空实现，`epi.rs:294`）；Finder「打开方式」通过命令行参数进入 `initial_pdf_paths()`（`app.rs:2080-2087`）。

### 2.2 macOS 原生菜单：`MenuAction` 整数 tag 队列

`crates/app/src/native_menu.rs`（仅 macOS，非 macOS stub 在 `:482-504`）：

- `MenuAction`（`:16-76`）：59 个变体；分组常量 `GROUP_APP=0 … GROUP_HELP=8`（`:94-102`）。
- 编码：`fn encode(group: isize, index: usize) -> isize { group * 1000 + index as isize }`（`:104-106`）；最近文件用 `encode(GROUP_FILE, 100 + i)`（`:346`），`decode` 中 `(100..200)` 还原为 `MenuAction::OpenRecent(i)`（`:130`）。
- 全局静态状态（`:90-92`）：`QUEUE: Mutex<Vec<MenuAction>>`、`CONTEXT: Mutex<Option<egui::Context>>`、`TARGET: AtomicUsize`。
- Objective-C 目标类 `ArcNativeMenuTarget`（`:218-245`）注册 `menuAction:`，回调（`:199-211`）：

```rust
unsafe extern "C" fn menu_action(_this: *mut AnyObject, _selector: Sel, sender: *mut AnyObject) {
    let tag: isize = msg_send![sender, tag];
    if let Some(action) = decode(tag) {
        if let Ok(mut queue) = QUEUE.lock() { queue.push(action); }
        if let Ok(guard) = CONTEXT.lock() {
            if let Some(ctx) = guard.as_ref() { ctx.request_repaint(); }
        }
    }
}
```

- `install(ctx)`（`:303-472`）组装 9 个菜单并 `setMainMenu:`；`keyEquivalent` 为空（`:268`），快捷键由 egui 侧处理。
- `take_actions()`（`:474-479`）用 `std::mem::take` 取出队列。

### 2.3 Dock 重开

`crates/app/src/dock_reopen.rs:16-65`：通过 `objc2` 给 winit 的 `WinitApplicationDelegate` 动态添加 `applicationShouldHandleReopen:hasVisibleWindows:`（`:33-61`），回调置 `REQUESTED: AtomicBool` 并 `ctx.request_repaint()`；`take_request()` 用 `swap(false)` 消费。

### 2.4 eframe 每帧：`logic` → `ui`

eframe 0.38.1 在 `run_ui` 中先调用 `app.logic` 再调用 `app.ui`（`epi_integration.rs:350-365`）；窗口最小化/遮挡时走 `update_logic_only`，仍执行 `logic`。因此原生菜单与 Dock 唤醒不依赖绘制即可被消费。

`ArcPdfApp::logic`（`app.rs:1677-1706`）：

```rust
if dock_reopen::take_request() { ctx.send_viewport_cmd(ViewportCommand::Visible(true)); }
if ctx.input(|i| i.viewport().close_requested()) { /* macOS 关窗取消并隐藏，保留 Dock 驻留 */ }
for action in self.actions.consume(ctx) { self.perform_action(action, ctx); }
for action in crate::native_menu::take_actions() { self.handle_menu_action(action, ctx); }
...
self.poll_tabs(ctx);
self.aux_windows(ctx);
```

`ActionRegistry`（`app.rs:137-203`）维护 17 条 `KeyboardShortcut → Action` 绑定（`Cmd+O/S/C/Z`、`Cmd+Shift+Z`、`Esc`、`Cmd+W`、`Cmd+Tab`、`Option+↑/↓`、`Home/End`、`Cmd+←/→`、`Cmd+,`、`Cmd+Q` 等），`consume(ctx)` 通过 `input.consume_shortcut` 返回本帧命中的 `Action` 列表。

### 2.5 动作分发矩阵

| 分发函数 | 位置 | 输入来源 | 主要去向 |
|---|---|---|---|
| `perform_action(Action, ctx)` | `app.rs:583-727` | `ActionRegistry::consume`、`handle_menu_action`、工具栏 | 打开文件、Tab 切换、`reader.copy_selection`/`zoom`/`go_to_page`、`actor.save`/`undo`/`redo`/`toggle_user_bookmark`、`ViewportCommand::Close` |
| `handle_menu_action(MenuAction, ctx)` | `app.rs:785-999` | `native_menu::take_actions()` | 系统命令、最近文件、打印/导出，转调其他 handler |
| `handle_pdf_toolbar_action` | `app.rs:1362-1455` | `pdf_toolbar::toolbar` | `WorkMode`、Pages 面板、AI 侧栏、Save |
| `handle_work_toolbar_action` | `app.rs:1457-1606` | `workmode_toolbar::ui` | `reader.set_markup_style` / `set_fill_sign_tool`、页面结构操作、水印/导出 |
| `handle_library_action` | `app.rs:1608-1618` | `library.ui` | `open_document` / `open_file_dialog` |
| `handle_overlay_action` | `app.rs:729-783` | `reader.pending_overlay_action` | 词典/翻译/Google、复制、缩放模式 |

### 2.6 Tab 生命周期

- `TabLoadState`（`app.rs:205-209`）：`Loading(oneshot::Receiver<Result<DocumentInfo, ActorError>>) | Ready | Failed(String)`。
- `DocumentTab`（`app.rs:223-272`）：每 Tab 一个 `PdfiumActor`、`reader: Option<ReaderState>`、`nav`、`pages`、`text_session`、`inspector`、`work_toolbar`、`page_history`。
- `open_document`（`:356-373`）：规范化路径 → `arc_pdf_library::record` → 已打开则激活 → 否则 `PdfiumActor::spawn_thread()` + 新 Tab。
- `poll_tabs`（`:426-560`）：`Loading` 回复到达时 `tab.nav.set_document(...)` + `tab.reader = Some(ReaderState::new(info, &tab.actor, target_format))` + `load = Ready`；有在途请求时 `ctx.request_repaint()`（`:557-559`）。

---

## 3. UI → Actor 消息通道

### 3.1 `PdfiumActor` 与 oneshot 模式

`crates/worker/src/actor/mod.rs:19-39`：

```rust
#[derive(Clone)]
pub struct PdfiumActor { sender: mpsc::UnboundedSender<Request> }

pub fn spawn_thread() -> Self {
    let (sender, receiver) = mpsc::unbounded::<Request>();
    std::thread::Builder::new().name("arc-pdfium-actor".to_owned())
        .spawn(move || { futures::executor::block_on(worker::run(receiver, PathBuf::new())); })
        .expect("failed to spawn pdfium actor thread");
    Self { sender }
}
```

每个客户端方法遵循「创建 `oneshot::channel()` → `sender.unbounded_send(Request::... { reply })` → 返回 `oneshot::Receiver<Result<T, ActorError>>`」，例如 `open`（`:41-51`）、`render_page`（`:512-526`）、`render_region`（`:528-544`）、`select_text`（`:202-215`）、`save`（`:581-593`）。唯一无回复的 fire-and-forget 是 `reset_form_focus`（`:380-382`）。

`Document` 与 `DocumentEditor` 刻意 `!Send`（`crates/pdfium/src/model/document.rs:11-23`、`editor.rs:3-6,65`），原始 `FPDF_*` 句柄永不越过 actor 边界；跨边界只传 Send-safe 快照（`mod.rs:732-746` 有编译期 `assert_send` 证明）。

### 3.2 `Request` 枚举分组

`crates/worker/src/actor/message.rs:13,34-335`，`pub type Reply<T> = oneshot::Sender<Result<T, ActorError>>`，共 58 个变体：

| 行号 | 分组 | 代表变体 |
|---|---|---|
| `:35-53` | 文档与元数据 | `Open`、`Metadata`、`Outline`、`UserBookmarks`、`ToggleUserBookmark`、`Layers`、`SetLayerVisible`、`Annotations` |
| `:58-81` | 文本与搜索 | `Links`、`ExtractText`、`PreviewText`、`Search` |
| `:83-123` | 选区与批注 | `HitTestText`、`ParagraphAt`、`ExtractElements`、`SelectText`、`CreateMarkup`、`CreateAnnotation`、`CreateFillSign` |
| `:125-167` | 页面结构 | `RotatePage`、`DeletePage`、`MovePage`、`InsertBlankPage`、`AppendPages`、`ExportPages`、`InsertPagesFromBytes` |
| `:169-237` | 表单与编辑对象 | `FormFieldAt`、`SetFormFieldValue`、`RemoveAnnotation`、`UpdateAnnotation`、`MoveInkAnnotation`、`CreateImage`、`CreateText`、`SetObjectMatrix`、`RemoveObject`、`ReorderObject` |
| `:238-250` | 渲染 | `RenderPage`、`RenderRegion` |
| `:252-265` | 会话四阶段 | `BeginSession`、`CommitSession`、`EndSession` |
| `:267-276` | 持久化与历史 | `Save`、`Undo`、`Redo`、`EditSnapshot`、`IsDirty` |
| `:279-334` | 增量读取与几何 | `AnnotationSnapshotAt`、`AnnotationStateAt`、`AnnotationEditAt`、`RenderAnnotation`、`ExtractImage`、`DetachImage`、`ReattachImage`、`AnnotationGeometry` |

### 3.3 worker 分发与串行门

`crates/worker/src/actor/worker.rs:1223-1237`：

```rust
pub(super) async fn run(mut receiver: mpsc::UnboundedReceiver<Request>, _first_path: PathBuf) {
    let runtime = arc_pdfium::PdfiumRuntime::init();
    let mut editor: Option<DocumentEditor> = None;
    let mut detached: HashMap<(PageId, usize), usize> = HashMap::new();
    while let Some(request) = receiver.next().await {
        handle(request, &mut editor, &runtime, &mut detached);
    }
    drop(editor);
}
```

`handle`（`:99-1163`）是单一大 `match request`，FIFO 处理，每个分支完成后立即 `let _ = reply.send(result)`。渲染相关分支统一走 `with_pdfium_slot(guard, job)`（`:39-69`）：

```
guard.key() → 若 !guard.valid() 取消 → PdfiumGate::submit(key, priority)
            → ticket.enter() 等待队头 permit → 执行 job()
            → RAII GatePermit::drop 释放下一个
```

所有 FPDF 调用再经 `serial::with_pdfium` 包裹，保证进程级可重入串行。

---

## 4. 回复回环、代次与幂等

### 4.1 统一 poll 模式

UI 侧把回复保存在 `Option<oneshot::Receiver<Result<T, ActorError>>>`，每帧在 `logic` 或 `ui` 中 `try_recv()`：

- `Ok(Some(Ok(v)))`：更新本地状态并按需 `ctx.request_repaint()`；
- `Ok(None)`：放回 `Some(rx)`，常配 `ctx.request_repaint_after(Duration::from_millis(16))`；
- `Ok(Some(Err(e)))` / `Err(_)`：记录日志或状态文本。

主要 `poll_*`：`App::poll_tabs`（`app.rs:426-560`）、`TextEditSession::poll`（`edit_session.rs:141-191`）、`PagesViewState::poll_tasks`（`pages_view.rs:489-570`）、`ReaderState::poll_annotations` / `poll_selection` / `poll_hover_cursor`（`canvas.rs:803-849,666-782`）、`OverlayState::poll`（`overlays.rs:167-189`）、`NavigationState::poll`（`navigation.rs:588-750`）、`ObjectEditState::poll`（`edit_objects.rs:112+`）、`WatermarkState::poll`（`watermark.rs:220-274`）。

### 4.2 三层代次 / 令牌防过期

| 层 | 载体 | 作用 |
|---|---|---|
| Worker 内容代次 | `ContentGeneration`（`crates/model/src/lib.rs:116-124`），`DocumentEditor::generation` | 仅 `mark_content_dirty` / `mark_structure_dirty` 推进（`editor.rs:131-142`）；批注改动**不**递增，避免重渲染全部瓦片。`RenderGuard::can_render_in_region(editor.content_generation())` 在排队前、进 slot 前、FPDF 调用前多次校验 |
| UI 纹理缓存 epoch | `ReaderState::generation: u64`（`canvas.rs:43`） | 缩放/编辑代次/重载变化时 `invalidate_generation()`（`:381-384`）→ `PageTextureCache::invalidate_generation`（`:1817-1829`）把在途 `guard.set(false)` 并更新 entry.generation |
| 手势/请求令牌 | `SelectionState::request_id`（`canvas.rs:119`）、`hover_token`（`:63`） | 每次新手势自增并丢弃旧 `selection_pending`；`apply_selection` 校验 `token != request_id \|\| committed`（`:636-648`）；`committed` 防止鼠标抬起后晚到回复重复创建批注 |

### 4.3 `CommitGate` 幂等门禁

`crates/pdfium/src/session.rs:37-85`：

```rust
pub struct CommitGate { committed: bool }
impl CommitGate {
    pub fn commit_with<S: PdfSession + ?Sized>(&mut self, session: &S, history: &mut UndoStack) -> Result<bool> {
        if self.committed || session.is_empty() { return Ok(false); }
        self.committed = true;
        let data = session.capture_commit_data();       // 阶段1（主线程）
        session.perform_commit(data)?;                  // 阶段2（仅写引擎，不注册 undo）
        session.register_commit_undo(history);          // 阶段3（注册 undo）
        Ok(true)
    }
}
```

接入 `DocumentEditor::ActiveSession { gate, dirty }`（`editor.rs:34-37`），由 `commit_session`（`:211-241`）与 `commit_erased` / `commit_sessions_then_save`（`:246-299`）使用，防止关窗/保存多条路径重复提交产生重复 PDF 对象。对应 ArcPDF-macOS 的 `SessionCommitGate`（`Quill/Edit/Session.swift:191-245`）。

---

## 5. 端到端示例：菜单 Find → 搜索 → 点击结果 → 重绘

1. `NSMenuItem` 点击 → `menu_action`（`native_menu.rs:199`）`decode(1*1000+9) = MenuAction::Find` → `QUEUE.push` + `ctx.request_repaint()`。
2. `App::logic`（`app.rs:1693`）`take_actions()` → `handle_menu_action(MenuAction::Find)`（`:837-843`）打开侧栏并选中搜索面板。
3. `App::ui` → `NavigationState::ui` / `poll`（`navigation.rs:451,588`）：500ms 防抖 → `actor.search(query)`（`:598`）。
4. `PdfiumActor::search`（`actor/mod.rs:153-160`）创建 oneshot 并发送 `Request::Search` → `worker::handle`（`worker.rs:235-251`）逐页 `arc_pdf_search::search_page` → `reply.send(hits)`。
5. `NavigationState::poll` 的 `search_rx.try_recv()`（`navigation.rs:713-723`）保存 `self.hits` 并 `request_repaint()`；点击结果调用 `reader.focus_search_hit(hit.page, hit.rect)`（`:1670-1673`）。
6. 下一帧 `ReaderState::draw`（`canvas.rs:1149`）滚动至目标页、`draw_page` 绘制纹理、`draw_annotations` 提交 `PaintBatch`（含搜索/选区/批注矩形），`BatchCallback::paint`（`paint.rs:396-440`）在 wgpu 完成叠加绘制。

---

## 6. 已知接线落差（以当前源码为准）

- `crates/render` 的 `RenderKey` / `ScaleBucket` / `PriorityRenderQueue` 与 `RenderGuard::for_preview/for_tile/publish_viewport` 已实现，但当前 `canvas.rs` 与 `navigation.rs` 全部使用 `RenderGuard::with_generation(true, ContentGeneration(...))`（`canvas.rs:1889,1964`；`navigation.rs:759`），经 `PdfiumGate` 时 key 为占位值、priority 恒为 `Thumbnail`、区域可见性取消未生效；实际生效的取消是 `guard.set(false)` + `ContentGeneration` 比对。
- `ReaderState::search_hits` 有声明与绘制（`canvas.rs:56,1623`），但全仓无赋值点；点击搜索结果只设置 `focused_search_hit`。
- 渲染完成没有统一的 `request_repaint()`，依赖 `poll_*` 的 16ms 轮询与其他输入唤醒。
