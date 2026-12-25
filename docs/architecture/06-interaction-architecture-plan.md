# 06 · 交互架构改造：评估、方案与计划

> 范围：UI 交互组织层（事件入口、命中仲裁、手势状态、写路径）。引擎可靠性与保存见 [04-save-mechanism-and-pdfcraft.md](04-save-mechanism-and-pdfcraft.md)，架构评估维度与对照见 [05-architecture-evaluation.md](05-architecture-evaluation.md)。本文路径相对于仓库根目录，行号对应当前工作树（`canvas.rs` 曾有漂移，以实际源码为准）。

## 1. 现状评估

### 1.1 现状画像

egui 每帧重跑 `ArcPdfApp::logic` / `ui`（`crates/app/src/app.rs:1955, 1991`），没有常驻视图对象与响应链。交互入口是 `ReaderState::draw`（`crates/app/src/canvas.rs:1882`）中十余个 `if` 分支，各自读 `ui.input()` 与 `Response`；业务状态平铺在 `ReaderState`（`canvas.rs:59-138`，61 个字段）与 `ObjectEditState`（`edit_objects.rs:30`）上；菜单、浮层、画布各自直接调用 `PdfiumActor::*`（`overlays.rs:635`、`canvas.rs:997, 2508`），且两处生产调用均为 `let _ = actor.create_markup(edit)` 忽略结果。

**命中来源并不统一**：链接与批注从缓存快照同步命中（`canvas.rs:1269-1322`）；文本经 `Request::HitTestText`（`canvas.rs:914, 1397`、`message.rs:72`）；表单经 `Request::FormFieldAt`（`edit_objects.rs:275-278`、`message.rs:140`）。`Request` 共 56 个变体（`message.rs:29-275`），由单线程串行循环处理，且与 `RenderPage`/`RenderRegion` 共用同一队列（`worker.rs:1229-1238`），因此异步命中可能排在渲染任务之后迟到。

引擎侧已是 PDFium 约束下的正确形态：`PdfiumActor` 单向消息边界（`worker/src/actor/mod.rs:18`）、`Box<dyn Command>::execute() -> Box<dyn Command>` 对称逆命令（`pdfium/src/undo.rs:3-9`）、`DirtyState` 三通道与 `ContentGeneration`、`PdfSession`/`CommitGate`、`PageTextureCache`。**本次改造保留引擎与 Actor 串行边界**；但 P0/P2 会在引擎与 worker 侧修复 undo 条目、脏标记与 `Scope` 回传，见 §3。

### 1.2 面向 egui + PDFium 的多维评估

以下为静态设计判断。现有能力指 Arc-Rust 当前状态，验收条件指 06 的目标。架构来源的适配判断不代表实测结果。

| 维度 | macOS 迁移适配 | pdfcraft 迁移适配 | Arc-Rust 现状 | 06 验收条件 |
|---|---|---|---|---|
| 框架契合 | 低 | 高 | 部分 | 页面统一经 PagePointer 读输入 |
| PDFium 适配 | 中 | 低 | 已具备 | 保持 Actor 串行访问 |
| 变更局部性 | 中 | 中 | 部分 | 单工具族输入可独立迁移 |
| 状态显式性 | 高 | 中 | 部分 | 取消不写入，结束仅提交一次 |
| 仲裁一致性 | 中 | 高 | 缺失 | 光标和按下共用排序规则 |
| 写路径收敛 | 中 | 高 | 部分 | 编辑结果可按编号对账 |
| 自动化测试 | 中 | 高 | 部分 | 帧输入与纯逻辑测试覆盖关键场景 |
| 异步处理 | 中 | 中 | 部分 | 迟到、过期与失败均有回归测试 |
| 复杂度控制 | 低 | 中 | 部分 | 每工具仅一条事件处理路径 |
| 跨端复用 | 低 | 高 | 已具备 | 核心仲裁不依赖原生响应链 |

优先考虑框架契合、仲裁、写路径与异步行为。评分不汇总为总分，方案完成度以各项验收结果判断。

### 1.3 问题清单（按影响排序）

| # | 问题 | 代码证据 |
|---|---|---|
| P0-1 | `UndoStack::default()` 的 `limit = 0`，生产环境有效撤销仅 1 步 | `pdfium/src/editor.rs:63`、`undo.rs:39-45`；见 `02-undo-and-command.md` §2 |
| P0-2 | `undo()`/`redo()` 先弹栈后执行，失败丢历史条目 | `pdfium/src/undo.rs:63-91` |
| P0-3 | Escape `Action::CancelTool` 只处理 Pages 模式，不取消画布手势与文本会话 | `app.rs:740-748` |
| P0-4 | `TextEditSession::end()` 只发 `EndSession` 不提交，切模式丢未保存改动 | `edit_session.rs:126-130` |
| P0-5 | 高亮创建与 ink 移动未置 `annotations_changed`，侧栏批注列表可能不同步 | `canvas.rs:2639-2642, 2504-2520`；对比 `:2643-2646` |
| P0-6 | 浮动菜单高亮色硬编码 `(0.98, 0.82, 0.25)`，与工具栏 `markup_color` 不统一 | `overlays.rs:620-638` |
| P1-1 | 无统一指针入口与命中仲裁，光标与按下归属可能不一致 | `canvas.rs:2071-2077, 2184-2504` |
| P1-2 | 手势状态平铺，按下/拖动/抬起存在跨字段手工清理 | `canvas.rs:120-137, 2205-2273, 2504-2520` |
| P1-3 | 异步命中不只 text：Form 也走 actor，且命中排在渲染后；缺少延迟手势重放与陈旧光标策略 | `edit_objects.rs:275`、`worker.rs:1229-1238`；对照 macOS `ReadToolController.swift:43,54,184` |
| P1-4 | 仅 Ink（subtype 15）可拖动，其余批注不可拖 | `comment/src/annotation_edit.rs:390-394` |
| P2-1 | `Scope` 若只在 UI 侧计算，无法进入 undo 条目；`after_history_replay` 只认二元 `last_content_touched` 且无条件 `advance_generation()` | `undo.rs:11-15`、`editor.rs:143-150`；对比 pdfcraft `history.rs:101`、`session/editing.rs:234-290` |
| P2-2 | `Scope::Form` 与 generation 语义未定案：`SetFormFieldValue` 调用 `mark_content_dirty` 会推进 generation | `worker.rs:557-585`（`:581`）；表单控件尚未进入页面栅格（`canvas.rs:272`、`page.rs:203-211`） |
| P2-3 | `Option<PendingEdit>` 单值且无 reply outcome；两处生产调用忽略 `create_markup` 结果，失败无回滚/提示 | `overlays.rs:635`、`canvas.rs:997`；对比 pdfcraft `editing.rs:115` 同步返回 `bool` |
| P2-4 | 验收依赖手工试手感，缺少帧级输入模拟与静态不变量检查 | `crates/app` 59 个测试；对比 pdfcraft `page_pointer/tests.rs:24-39, 428-466`（2237 个测试） |

### 1.4 方案选型

| 候选 | 结论 | 理由 |
|---|---|---|
| A. 照搬 Arc-macOS 的 ToolController + Session | 否决 | 依赖 Cocoa 响应链、first responder、`NSUndoManager`；在 egui 里须手工伪造对象生命周期与事件分发 |
| B. 维持现状、只逐点打补丁 | 否决 | 每加一种工具/可拖批注都要改多处 `if` 与清理分支，P1-1~P1-4 会持续放大 |
| C. 照搬 pdfcraft 全部（含 COW 快照 undo） | 否决 | `Document` 是 `!Send`、不可克隆的 PDFium C++ 句柄（`pdfium/src/model/document.rs:7-14`）；`FPDF_SaveAsCopy` + 重载是全量序列化，不是 COW |
| **D. pdfcraft 上层骨架 + macOS 两块语义 + 保留现有引擎** | **采纳** | 上层顺 egui，异步补偿顺 PDFium 的 actor 现实，底层顺 PDFium 引擎；每阶段可独立交付与回退 |

从 Arc-macOS 借的是**两块语义**而非实现：`Interaction` 的 `hit_test`/`cancel`/`commit` 生命周期，以及异步手势补偿（`mouseDownGeneration` 代次废弃、`pendingMarkupAnnot` 待定结果、`replayDeferredGesture` 延迟重放）。不搬 `document.perform` + MainActor 回跳，因为 `PdfiumActor` 的 oneshot 模型不同。

## 2. 改造方案

### 2.1 目标架构

```text
ArcPdfApp::logic / ui
  ├─ 收取 Actor 回复并按文档与提交编号更新 UI
  └─ ReaderState::draw
       ├─ PagePointer：统一读取 egui 页面输入与事件边沿
       ├─ 命中采集：缓存快照 + 必要的异步命中请求
       ├─ PageRouter / PageCursor：共享排序与命中规则
       ├─ Interaction：捕获、待定、预览、结束与取消
       └─ PendingEditQueue：产出有序编辑意图
  └─ 每文档提交协调
       ├─ 发送现有 Request，记录在途操作与 oneshot
       └─ PdfiumActor：串行修改、注册历史、返回结果
            └─ Scope / 影响页面随历史条目和结果传递
```

UI 持有手势与预览，Actor 持有文档及历史。提交队列保证同一文档内编辑、保存和历史操作的顺序。PDFium 仍由现有 Actor 线程串行访问。保留现有 Request 边界的值传递方式，必要时扩展回复及历史元数据契约。

### 2.2 机制与来源

| 机制 | 来源 | Arc-Rust 落点 |
|---|---|---|
| 工具值 | pdfcraft | 复用现有工具枚举，定义页面输入所需的工具语义 |
| 指针与仲裁 | pdfcraft | PagePointer、Layer、Hit、Owner、PageRouter、PageCursor |
| 手势生命周期 | Arc-macOS | 显式 Interaction 状态转移，按下捕获、拖动预览、结束产出编辑 |
| 异步补偿 | Arc-macOS | 手势编号、数据版本与请求编号共同校验；缓存必要的拖动和抬手信息 |
| 编辑意图 | pdfcraft | 每文档 PendingEditQueue 和在途提交记录，复用已有编辑数据 |
| 刷新范围 | pdfcraft | Actor 历史条目保存单一 Scope 与受影响页面，回复携带实际影响 |
| 历史 | Arc-Rust | 保留对称逆命令，修复失败保留与空历史行为 |

### 2.3 状态、提交与刷新契约

以下为建议形态，实际类型按现有模块边界调整。

```rust
struct HitToken {
    // Token 由所属 DocumentTab 持有；跨 Tab 共享时再增加文档实例标识。
    gesture_id: u64,
    request_id: u64,
    page: PageId,
    revision: HitRevision,
}

struct EditImpact {
    scope: Scope,
    pages: AffectedPages, // 已知页面或全部页面
}

struct PreviewToken(u64);

struct InFlightEdit {
    edit_id: u64,
    origin: PreviewToken, // Tab 内唯一的预览值标识
    kind: EditKind,
    rx: oneshot::Receiver<PendingEditOutcome>,
}

enum Interaction {
    Idle,
    PendingHit { token: HitToken, gesture: DeferredGesture },
    // 按工具族加入 Selection、Drag、Draft 等状态
}
// finish(&mut self) 取走当前手势状态，最多产出一次编辑。
// cancel(&mut self) 清理预览并废弃在途命中。

struct UndoEntry {
    undo: Box<dyn Command>,
    redo: Box<dyn Command>,
    impact: EditImpact,
}
```

**输入与捕获**

- PagePointer 保存 `pos: Option<Pos2>`、`origin: Option<Pos2>`、有序 edges、`released: Option<Pos2>`、primary_down 与 any_down。释放位置独立保留，避免边沿截断导致丢失收尾。区分页面持有的拖动、其他控件拖动与模态层。
- 按下命中使用按下坐标，光标使用当前悬停坐标。两者共用 `top(hits, tool) -> Option<Hit>`，保留命中的光标、归属和拖动策略。
- 同层按绘制顺序排序，最后绘制者优先。明确坐标转换中的缩放、旋转和裁切。拖动阈值以屏幕逻辑点定义，命中容差按对应坐标系转换。
- 三类数值分别定义单位与缩放行为，并在 50%、100%、200% 下测试。
  - 现有 3.0 是 egui 屏幕逻辑点中的待定批注拖动判定距离，保持视觉距离稳定。
  - 现有 5.0 是 PagePoint 中选区更新的采样距离，放大时屏幕间距变大。先保留页面点语义，依据手感测试决定是否改为屏幕采样。
  - 现有 6.0 是 PDFium 用户空间的字符命中容差。放大时视觉容差变小，按缩放调整与否单独验证。
- 捕获后保持手势归属，只有明确定义的待定点击可在超过阈值时转入文本选择。跨页和页面外释放必须结束手势。结束取走状态，取消清预览并废弃请求。

**命中缓存与异步补偿**

- 阶段 1 为 P1 默认行为。PageHitIndex 复用 TextModel.characters 的矩形与索引，缓存仅提供文本层候选与 hover 光标。press 与选区的精确字符索引由 Actor `HitTestText` 确认。
- 字形重叠、字符间隙、旋转或镜像文字、空字符及缓存缺失时回退 Actor。缓存和 PDFium 的命中算法不同。
- 阶段 2 为可选优化。先用 /Rotate、cropbox 偏移、缩放、重叠、连字、RTL 与空白语料做 parity 对照。仅在通过验证的适用范围内考虑缓存精确索引，未知或歧义情况仍回退 Actor。测试未通过则保持阶段 1。
- FormHitIndex 为待核实项。P1 先验证现有 PDFium 绑定能否按页获取字段身份、类型、只读属性与控件矩形。若无法完整获取，先用矩形作为 hover 候选，按下后由 FormFieldAt 确认。Widget 批注矩形无法完整表示字段身份和 radio 组。
- 按内容版本及批注、表单快照版本失效。手势编号区分按下，请求编号区分同手势内查询，数据版本识别文档变化。结果返回时核对页面、手势、请求和版本。
- 当前 DocumentTab 持有独立 Actor 和接收端，回复留在所属 Tab。共享 Actor 或跨视图路由时再增加文档实例标识。
- P1 实现最小 PendingHit 与 DeferredReplay，保存按下、最新拖动、是否越过阈值、释放位置及页外状态。迟到结果校验后只补发一次。P3 迁移其余手势。
- 命中优先级只能在 PDFium 任务边界生效。测量排队与执行耗时，按需评估交互优先调度、渲染去重和过期任务跳过。等待期间显示保守光标，失败时清理待定状态。

**提交与确认**

- 每 Tab 维护待发送队列和 `VecDeque<InFlightEdit>`，每帧非阻塞轮询回复。edit_id 在 Tab 内单调递增，origin 使用 Tab 内唯一的 PreviewToken，不持有 UI 对象。回复仅在 token 匹配时清理或回滚预览。未匹配时保留当前预览，仍处理缓存失效与状态提示。
- 现有 Actor 编辑、保存与历史请求进入同一 FIFO。已发送请求按序处理，UI 尚未发送的意图需先 flush。按操作区分等待规则。
  
| 操作 | UI 队列 | 在途结果 |
|---|---|---|
| 保存 | 先结束或取消未完成手势，flush 已形成编辑 | FIFO 保证顺序；处理前置失败，按需等待确认 |
| 撤销与重做 | 先 flush | 等待前置编辑结果，避免失败后撤销上一条历史 |
| 关闭 Tab | 处理待提交意图与未完成手势 | 等待必要结果和保存确认，按关闭策略处理失败 |
| 切换 Tab | 保留所属 Tab 的队列 | 无需强制等待，回复归原 Tab |

- 回复区分成功变更、无变更和失败，携带实际影响范围及必要索引。文件保存成功与所有预期编辑生效分别报告。UI 使用 InFlightEdit 关联失败编号与操作名，保存成功时仍报告未应用的修改。无需默认扩展 SaveReport。关闭时有未保存修改或失败待处理，按现有保存/放弃提示流程处理。
- Batch 初期按序执行并逐项记录结果，允许部分成功。按实际修改刷新并明确历史粒度。需要原子性时单独实现与验证。

**影响范围与历史**

- 先采用 `EditImpact { scope, pages }`，Scope 复用 Full、Content、Comments、Form、Links、Metadata 的单值模型。混合范围退化为 Full，页面集合未知时标记全部页面。
- 映射到现有 DirtyState、dirty_pages、ContentGeneration 与 UI 批注刷新标记。保存脏状态、栅格、文本索引和批注表单快照的失效分别处理。
- Actor 在实际修改成功后将影响范围写入历史，undo/redo 成功后返回对应范围。无法精确判断时保守全量刷新。
- 空历史为无操作，不推进版本。逆命令失败保留历史；若命令可能部分修改文档，需明确恢复或重新读取策略。

### 2.4 两个操作走查

**文本选择 → 弹出菜单 → 高亮**

1. PagePointer 读取按下位置。已有高亮的点击与拖选文字由待定手势区分，超过屏幕阈值后转入文本选择。
2. 必要时发送带 HitToken 的文本命中请求。结果迟到时，先校验版本与手势编号，再使用缓存的拖动和释放位置恢复选择。取消或切换文档后丢弃结果。
3. 选区产生 quads，菜单或标记工具使用当前 markup_color 生成 CreateMarkup 意图。
4. 提交协调发送 CreateMarkup，Actor 成功后注册逆命令和 Comments 影响范围，返回索引与结果。UI 刷新对应批注快照与所需显示缓存。空操作不创建历史，失败时清理预览并提示。

**拖拽移动 Ink 批注**

1. PageRouter 捕获批注，Interaction 持有起点和预览。拖动期间仅更新本地矢量与选中框。
2. 释放时取走手势状态，按页面坐标变换计算 PDF 位移，生成一次 MoveInkAnnotation 意图。旋转和裁切必须纳入转换。
3. Actor 执行后注册逆命令与影响范围，回复成功后刷新受影响页面。一次拖动对应一条历史。
4. Escape 取消未提交预览。已发送的编辑按回复对账，不能仅清 UI 后假定文档未变。撤销根据历史影响范围刷新。

### 2.5 收益、成本与风险

| 收益 | 成本 | 风险与缓解 |
|---|---|---|
| 光标与按下共用仲裁 | 新增输入与路由模块 | 用穷举匹配和同层排序测试防止规则漂移 |
| 手势状态集中 | 迁移 ReaderState 字段 | 按工具族切换单一状态来源，避免新旧路径同时消费 |
| 提交结果可追踪 | 增加每文档在途记录与顺序屏障 | 测试保存、撤销、切文档与失败交错 |
| 局部刷新与历史关联 | 扩展历史元数据 | 影响范围不确定时全量刷新，验证缓存与文档一致 |
| 保留 PDFium 串行访问 | 高负载时仍有等待 | 测量队列延迟，按任务边界调度并保留迟到处理 |

## 3. 实施计划

### 3.1 阶段总览

| 阶段 | 目标 | 主要文件 | 验收标准 |
|---|---|---|---|
| P0 基础缺陷修复 | 修复撤销、取消与刷新 | `pdfium/src/undo.rs`、`editor.rs`、`app.rs`、`overlays.rs`、`canvas.rs` | 连续撤销至少两步，失败保留历史，空历史不推进版本，取消和批注列表刷新正确 |
| P1 指针与仲裁 | 统一输入、捕获与异步标识 | 新增 `canvas/input/`，修改 `canvas.rs` | 帧级输入、同层排序、跨页释放、迟到与过期命中测试通过 |
| P2 编辑提交与影响范围 | 收敛写入、确认及历史刷新 | 新增 `pending_edit.rs`，修改 app、worker、undo、editor | 每 Tab FIFO、UI flush 与失败及部分批次结果对账通过；历史保留影响范围 |
| P3 手势状态迁移 | 按工具族迁移 Interaction | `canvas.rs`、`app.rs`、`edit_session.rs` | 手势仅提交一次，取消不写文档，其余手势迁移与逐类批注移动回归通过 |
| P4 工具模块拆分 | 降低画布耦合 | `canvas/tools/*.rs` | 行为回归通过，画布负责调度 |

### 3.2 各阶段要点

**P0**

- 将生产历史容量设为 100。撤销和重做失败时保留历史，检查命令是否可能部分修改文档。空历史返回无变更。
- 补齐画布 Escape 处理。明确文本会话提交与取消的区别，等待在途会话操作结束，避免切模式丢失修改。
- 修复高亮与 Ink 移动后的批注刷新，统一高亮颜色。

**P1**

- 先定义 HitToken、最小 PendingHit 与 DeferredReplay，再接入 PagePointer、Layer、Hit、Owner 和 PageRouter。光标与按下共享排序规则。
- 接入 PageHitIndex 候选缓存，按下的精确字符索引由 Actor 确认。核实 FormHitIndex 所需 API，字段信息不足时由 FormFieldAt 确认。
- 先运行命中对照语料，验证通过后再评估扩大缓存使用范围。P1 验收最小待定手势与重放，P3 迁移其余手势。
- 参考 pdfcraft 的事件边沿、模态层与拖动归属语义。对页面输入做静态扫描，允许输入适配层集中读取原始指针。
- 测试同层排序、拖动阈值、选区采样与命中容差的单位和 50%/100%/200% 缩放行为。测量渲染阻塞后评估任务边界调度。

**P2**

- 用队列承接一帧多项编辑，关联每 Tab 的 InFlightEdit 与回复。验证 origin 对账，明确 FIFO 与 UI flush 边界，处理成功、无变更、失败及部分成功。
- 按屏障表处理保存、撤销、重做和关闭。撤销与重做等待前置结果，关闭等待必要确认。切 Tab 后将回复交给原 Tab。
- Actor 历史条目记录单 Scope 与页面集合，混合范围使用 Full。映射现有脏通道并测试局部刷新。
- 表单当前推进 ContentGeneration 的行为先保留，依据渲染与缓存依赖补测试。按需扩展回复类型与历史元数据。

**P3**

- 按工具族用 Interaction 替换平铺状态，finish 取走状态，cancel 清预览并废弃命中请求。P1 已接入的待定手势保持唯一实现。
- 批注移动按类型定义能力，逐类通过几何、外观与撤销测试后启用。

| 类型 | 能力与几何 | 外观验收 |
|---|---|---|
| Ink | 平移笔画及边界 | 笔画位置与外观一致 |
| Text / Stamp | 平移边界与相关变换 | 图标或印章外观保持对齐 |
| Square / Circle | 平移形状边界 | 边框和填充保持一致 |
| Line / Polygon | 平移端点或顶点及边界 | 线条与顶点对齐 |
| TextMarkup | 单独定义 QuadPoints 与文字关联语义 | 高亮等标记与目标文字一致 |
- TextEditSession 暂保持独立，提交和取消行为稳定后再评估合并。

**P4**

- 仅拆分布局和工具输入模块，保持行为不变。每个阶段按独立变更回退，迁移期间按工具族保证唯一事件处理路径。

### 3.3 验证方式

运行 `cargo build -p arc-pdf-app`、`cargo test -p arc-pdf-app -p arc-pdf-worker -p arc-pdfium`，并启动应用验证交互手感。按仓库现有方式运行分层检查与 `scripts/check.sh`。

自动化覆盖以下场景。

| 场景 | 预期 |
|---|---|
| 快速双击，第一次结果后到 | 旧命中不覆盖新选区 |
| 命中前已抬手 | 点击或拖选正确完成一次 |
| 切文档、撤销或修改后命中返回 | 过期结果丢弃 |
| 同帧多次按下与释放 | 按事件顺序处理，明确边沿上限策略 |
| 拖出页面或切换工具 | 按结束或取消策略收尾 |
| 编辑后立即保存或撤销 | 操作按文档顺序执行 |
| 编辑失败或批次部分成功 | UI 与实际文档及历史对账 |
| 批注移动后撤销 | 页面显示与批注快照一致 |
| 空历史或逆命令失败 | 版本与历史符合结果，必要时重新读取文档 |
| 大页渲染期间选择 | UI 不阻塞，命中迟到后正确恢复 |
| 旋转、重叠、RTL、连字与裁切文字 | 对照记录缓存与 Actor 差异，歧义回退 |
| 50%/100%/200% 缩放 | 分别验证拖动判定、选区采样与字符容差 |
| 前一编辑失败后新预览已出现 | 仅清理所属预览，保留后续预览 |
| 保存成功但前置编辑失败 | 明确报告未应用的修改 |
| 关闭期间存在在途编辑 | 按关闭策略等待必要结果并处理失败 |
| 各批注类型移动与撤销 | 分别验证几何、外观和历史 |
| Form 字段信息无法完整获取 | hover 可用矩形候选，按下由 Actor 确认 |
| parity 未通过或遇到未知文字 | 保持候选缓存，精确命中回退 Actor |
| 保存成功但前置编辑失败 | UI 报告保存结果及失败操作，关闭时提示处理 |

用 `egui::RawInput` 驱动帧级测试，另用纯 Rust 测试仲裁、状态转移与提交顺序。性能验证记录命中排队和执行耗时、交互延迟及重绘范围。保留人工手感验证。

## 4. 决策摘要

**采用 pdfcraft 的交互骨架，吸收 Arc-macOS 的手势生命周期与迟到补偿，保留 Arc-Rust 的 PDFium Actor、逆命令历史和纹理缓存。** 以 P0→P1→P2→P3→P4 分阶段实施。P1 前确定状态与版本契约，P2 补齐提交确认和单 Scope 页面影响范围。暂不引入 COW 文档快照或更换引擎。
