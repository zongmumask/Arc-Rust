# 04 · 保存机制与 pdfcraft 可借鉴待实现部分

> 本文先如实记录 Arc-Rust 当前保存实现，再对照 `/Users/Daniel/Projects/Github/pdfcraft` 与 PDFium 源码能力，列出可借鉴且尚未实现的清单与落地建议。路径相对于 Arc-Rust 仓库根目录。

## 1. 当前保存实现

### 1.1 唯一写盘入口

`DocumentEditor::commit_sessions_then_save`（`crates/pdfium/src/editor.rs:246-279`）→ `crates/pdfium/src/save.rs:87-135` `save_document`：

```rust
// save.rs:102-134，全部包裹在 serial::with_pdfium 内
let temp_path = destination.with_extension(format!(
    "{}.arcpdf-{}-{}.tmp", file_name, std::process::id(), save_nonce()));
File::create(&temp_path)?;
let ok = FPDF_SaveAsCopy(document.handle.as_ptr(), &mut file_write.header, 0); // :114 flags=0
if ok == 0 { remove_file(&temp_path); return Err(...); }
sync_temp_file(&mut state.file)?;     // file.sync_all()（fd fsync）
drop(state.file);
std::fs::rename(&temp_path, destination)?;
sync_parent(destination);             // best-effort 目录 sync_all
```

`write_block`（`save.rs:28-51`）是 `FPDF_FILEWRITE` 回调，把 PDFium 输出块写入临时文件并在每块后 `flush()`；失败写 `state.error` 并返回 0。`sync_parent`（`:61-67`）在 macOS 上仅为 `File::open(parent).sync_all()`（best-effort，未使用 `F_FULLFSYNC`）。

写盘前 `flush_dirty_content`（`editor.rs:318-328`）仅对 `dirty.content_streams` 为真的 `dirty_pages` 调 `save::generate_content`（`save.rs:72-84` → `FPDFPage_GenerateContent`），因为页面对象改动在 `FPDF_SaveAsCopy` 前不可见；成功后清脏并注册 pending session 的 undo（`:262-273`）。

### 1.2 触发链路

```
Cmd+S / Action::Save（app.rs:157,615-634）
  ├─ 有 text_session → TextEditSession::save（edit_session.rs:103-124）
  │    └─ actor.commit_session + actor.save(path, vec![(id, EditCommand::EditText(...))])
  └─ 无 text_session → actor.save(&path, Vec::new())（app.rs:626）
原生菜单 File ▸ Save… / Save As…（native_menu.rs:126-127,362-363；app.rs:806-829）
标题栏 Save（pdf_toolbar.rs:252-254 → app.rs:1446）
Tools ▸ Export（app.rs:1581-1602）
                    │ PdfiumActor::save（actor/mod.rs:581-593）
                    ▼ Request::Save { path, sessions, reply }（message.rs:267-271）
worker.rs:1082-1113 → PendingSession 组装 → DocumentEditor::commit_sessions_then_save
                    ▼ SaveReport { outcome, snapshot }（actor/types.rs:26-29）
```

集成测试覆盖见 `crates/pdfium/tests/engine_integration.rs:373-493,549,656`（`commit_session` → `commit_sessions_then_save` → 清脏 → 重开验证 → undo/redo 往返）。

### 1.3 能力清单（代码事实）

| 能力 | 状态 | 证据 |
|---|---|---|
| 全量原子写盘（临时文件 + fsync + rename + parent sync） | **有** | `save.rs:87-135` |
| 写盘前脏页 `generate_content` | **有（仅 content_streams 通道）** | `editor.rs:318-328` |
| 三通道脏标记 + 保存成功清脏 | **有** | `editor.rs:16-31,122-142,271-272` |
| 显式 Save / Save As / Toolbar / Export | **有** | `app.rs:615-634,806-829,1446,1581-1602` |
| 关闭/退出未保存确认与兜底保存 | **无** | `close_tab`（`app.rs:384-402`）、`Quit`（`:722-725,793-796`）、`close_requested`（`:1682-1689`）均无保存提示 |
| **增量保存** | **无** | `save.rs:114` `FPDF_SaveAsCopy(..., 0)`，全仓无 `FPDF_INCREMENTAL` |
| **自动保存（文档内容）** | **无** | 无 autosave 定时器；`app.rs:1659` 的注释指 `eframe::Storage` 侧栏宽度持久化（`:1673-1675`）；`Request::IsDirty` 无生产调用方 |
| **恢复侧车 / 崩溃恢复** | **无** | `crates/` 内无 recovery 相关实现 |
| **磁盘备份 / 版本副本** | **无** | 仅内存 undo 备份（`organize/pages.rs:100-125,247-281`）；临时文件 rename 后消耗 |
| **`check_save` 写盘前重开校验** | **无** | 仅测试事后 `runtime.open_document(&saved)` |
| 外部文件变更监控 / 冲突提示 | **无** | 无 file observer |

---

## 2. PDFium 的增量保存能力（重要事实）

PDFium 开源库（`/Users/Daniel/Projects/ArcPDFium/.pdfium_build/pdfium`，HEAD `2b52a82a`）**本身支持真正的追加式增量保存**：

- `public/fpdf_save.h:44-54`：`FPDF_INCREMENTAL (1 << 0)`、`FPDF_NO_INCREMENTAL (1 << 1)`、`FPDF_REMOVE_SECURITY (1 << 2)`、`FPDF_SUBSET_NEW_FONTS (1 << 3)`；`FPDF_SaveAsCopy` / `FPDF_SaveWithVersion` 的 `flags` 传入 `FPDF_INCREMENTAL` 即启用。
- `fpdfsdk/fpdf_save.cpp:38-45` 把公共 flag 静态断言映射到 `CPDF_Creator::CreateFlags::kIncremental`。
- `core/fpdfapi/edit/cpdf_creator.cpp:244-604`：增量模式下不写 `%PDF` 头，先 `parser_->WriteToArchive(archive_, saved_offset_)` **原样复制原文件前缀**（`cpdf_parser.cpp:1397-1415`），再追加内存中已加载/新增的间接对象、追加新的 `xref` 表或 xref stream（跟随原文档形式），trailer 写 `/Prev <last_xref_offset>`（`:520-531`），最后 `startxref` + `%%EOF`。
- 官方测试 `fpdfsdk/fpdf_save_embeddertest.cpp:244-317` `IncrementalSaveWithModifications` 断言 `trailer` 出现 2 次、`/Prev` 1 次、`%%EOF` 2 次，重载后修改可见。
- **解锁条件与限制**：
  - 原样复制前缀使已有 `/ByteRange` 数字签名在字节层面仍可验签；
  - `FPDF_REMOVE_SECURITY`、`!parser_`（新建文档）、xref 重建（`GetLastXRefOffset() == 0`）会退回全量重写（`cpdf_creator.cpp:246-249,611-614`）；
  - `FPDF_INCREMENTAL | FPDF_NO_INCREMENTAL` 同时设置会清除冲突位、退化为全量（`:616-618`）；
  - 增量模式忽略 `FPDF_SaveWithVersion` 的 `file_version`（`:254-276`，测试 `:63-71` 注释）；
  - 输出目标必须是「原文件 + 追加段」的完整文件，不能当作另存为的独立新文档；
  - PDFium 无签名创建 API（`fpdfsdk/fpdf_signature.cpp` 仅只读 getter）。

因此：**Arc-Rust 当前不是「PDFium 不支持增量保存」，而是 `save.rs:114` 传了 `flags = 0` 主动选择全量重写**。启用 `FPDF_INCREMENTAL` 不需要更换引擎。

---

## 3. pdfcraft 对照：可借鉴待实现部分

对照仓库：`/Users/Daniel/Projects/Github/pdfcraft`（`crates/engine`、`crates/ui-egui`）。pdfcraft 使用 `craft_pdf::cos` 的 COW 对象图 + `write_incremental` / `write_full`，核心模型是「每次编辑即在内存生成增量修订字节（working file），所见即所存」。

### 3.1 优先级 P0：数据安全与可靠性

| 待实现 | pdfcraft 参考实现 | 在 Arc-Rust 的落地建议 |
|---|---|---|
| **增量保存 + 全量重写双路径** | `Session::save_bytes`（`crates/engine/src/session/save.rs:15-41`）：默认 `write_incremental`；`full_save_required() \|\| encryption_changed() \|\| revisions().is_empty()` 时全量；`save_full_bytes`（`:44-53`）供紧凑重写且拒绝签名文档 | `save.rs:114` 区分「原地保存」与「另存为/导出」：原地保存传 `FPDF_INCREMENTAL`，另存为新路径传 `0`；检测签名/加密变更/新建文档自动退回全量；增量写入前仍执行 `flush_dirty_content` |
| **写盘前重开校验 `check_save`** | `Session::check_save`（`session/save.rs:58-62` → `check_reopens`）：在替换文件前确认新字节能重开、页数一致，避免坏文件覆盖原文件 | 在 `save_document` 的 `rename` 之前，用 `FPDF_LoadMemDocument` 或临时文件重开校验页数/可解析性，失败则保留原文件与脏标记 |
| **`mark_saved` rebase 与保存后历史保留** | `Session::mark_saved`（`session/save.rs:66-120`）：重开保存后的字节设为 `editor.cos`，保留 undo 历史，`dirty=false`、`generation += 1`；按 `preserves_objects` 检测全量重编号 | 当前 `commit_sessions_then_save` 成功后只清脏（`editor.rs:271-272`）；若启用增量保存，pdfium 句柄天然连续，但需在保存后同步 `save_path` 与代次语义 |
| **关闭/退出保存守卫** | `CloseGuard`（`crates/ui-egui/src/editing/close.rs:150-157,227-257,289-302`）→ `save_for_guard` → `save_then`；`SaveTarget::{InPlace, As, Copy}` 与 `PendingSave` 延续（`:19-31,76-96`）把「保存成功后关闭 tab / 退出」编排为回调 | 利用已存在的 `Request::IsDirty`（`message.rs:276`）在 `close_tab` / `Quit` / `close_requested` 前询问 Save / Don't Save / Cancel；保存成功后再关闭，取消则恢复窗口 |
| **自动保存 + 恢复侧车** | `AUTOSAVE_SECS = 60.0`（`crates/ui-egui/src/persist/recovery.rs:26`）、`autosave_pass`（`:96-120`）通过 `RecoveryStore` 写侧车（加密文档保持加密），保存/关闭时 `forget_recovery`（`:138`）；帧 panic 紧急快照（`frame_guard.rs:45-54`）；启动恢复对话框，恢复后首次 Save 强制询问路径 | 60s 定时写「原文件 + 增量段」或独立恢复副本到应用支持目录；成功后清除；启动时检测并提示恢复，恢复文档标记 unsaved，避免侧车投毒 |

### 3.2 优先级 P1：撤销与事务一致性

| 待实现 | pdfcraft 参考实现 | 在 Arc-Rust 的落地建议 |
|---|---|---|
| **撤销栈上限与失败回滚** | `MAX_UNDO = 100`（`history.rs:8`）；`begin/run_checked/finish` 三段事务，刷新失败弹出刚压入的 undo 快照回滚（`editing.rs:521-536,581-595,621-635`），并有注入 panic 的测试 | 先修 `UndoStack::default()` 的 `limit=0` 缺陷（见 `02-undo-and-command.md` §2）；`undo()`/`redo()` 改为先 `execute()` 再改栈 |
| **分层刷新 Scope** | `Scope::{Full, Metadata, Comments, Form, Links, Content}` + `scope_of(&Edit)`（`history.rs:20-36,51-126`）按编辑类型最小化视图重建 | 当前已有 `DirtyState` 三通道与 `Command::touches_content()` 二值判断，可扩展为更细的 `Scope` 减少大文件表单/批注编辑的刷新成本 |
| **可国际化撤销标签** | `Label { wording, value, text }`（`history.rs:228-273`）分离静态模板与动态值，供 Edit 菜单、toast、自动化返回 | 当前 `Command::label() -> &'static str` 未接入原生菜单；可沿用 `Label` 思路动态生成「Undo <动作>」 |
| **编辑事务与合并** | `BegunEdit`（`editing.rs:203-215`）+ `EditCtx` 副作用收集 + `Edit::Batch`（单 undo 步）+ `EditSession<T,C>` 乐观草稿 | 为 `PreviewText`、`WatermarkSession` 与文本拖拽加入 coalescing / `Batch`，减少逐键 undo 步；启用 `remove_session_actions` / `session_token` 清碎片 |
| **保存失败的事务回滚** | `finish_edit` 失败回滚 `cos` 与栈；`check_save` 在替换前验证 | `commit_sessions_then_save` 的 `commit_erased` 在写盘前已改 PDFium 内存，写盘失败时内存已变而 undo 未注册（`editor.rs:254-266`），需增加失败回滚或先生成产物再提交 |

### 3.3 优先级 P2：产品形态与工程化

| 待实现 | pdfcraft 参考实现 | 说明 |
|---|---|---|
| 命令注册表与声明式元数据 | `CommandSpec` / `Needs` / `COMMANDS`（`commands.rs:16-490`），菜单、快捷键、⌘K 面板、自动化工具共用一张表 | 当前 `ActionRegistry` 与 `native_menu.rs` 的 tag 表彼此独立，易漂移；统一后可自动保证菜单快捷键与启用态一致 |
| 外部文件变更监控 | `app/reload.rs:35-105`、`AskChangedOnDisk`（`editing/save.rs:389-409`） | 避免外部修改后被旧内存覆盖 |
| 保存状态机与延续 | `SaveTarget` / `PendingSave` / `save_then` | 支撑 Save As、导出、关闭联动与失败重试 |
| 回归测试密度 | `crates/engine/src/tests.rs`（18k 行，约 40 个 undo 测试）、`crates/ui-egui/tests/it/editing.rs`（61 处断言） | 当前集成测试集中于 `crates/pdfium/tests/engine_integration.rs`；建议补 undo/redo、保存失败、重开校验、恢复侧车测试 |

---

## 4. 落地顺序建议

1. **修 `UndoStack` 上限**（1 行级修复，立刻释放现有命令体系的撤销能力）与 `undo/redo` 失败原子性。
2. **启用 `FPDF_INCREMENTAL`**：在 `save.rs` 增加 `save_document(..., incremental: bool)`，原地保存用 `FPDF_INCREMENTAL`，另存/导出用 `0`；补「增量保存后重开、删页、加批注、签名文件」集成测试。
3. **关闭/退出保存守卫** + `check_save` 重开校验，消除静默丢改动与坏文件覆盖风险。
4. **60s 自动保存 + 恢复侧车**，最后再逐步统一命令注册表与分层刷新 Scope。

> 另注：ArcPDF-macOS 的 `Document.saveAsCopy()`（`Pods/ArcPDFKit/Classes/PDFium/Document.swift:1619`）同样传 `flags = 0` 全量重写，且其 `AnnotationSyncCoordinator.swift:23-46` 仍是空壳；因此「增量保存 + 恢复侧车」在两条现有产品线上都是尚未兑现的改进点，Arc-Rust 借助 PDFium 原生 `FPDF_INCREMENTAL` 可以更低代价补齐。
