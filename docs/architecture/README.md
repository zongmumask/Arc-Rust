# Arc-Rust 架构文档

本目录记录当前 **egui/eframe + `arc-pdf-worker` + PDFium** 架构的实际实现（区别于已移除的 GPUI 版本）。文档中的路径与行号均对应当前工作树源码。

| 文档 | 内容 |
|---|---|
| [01-message-dispatch.md](01-message-dispatch.md) | macOS 原生菜单/Dock 入口、eframe `logic → ui`、`ActionRegistry`、Tab 生命周期、`Request`/oneshot/actor 线程、两层串行、poll 回环、generation 令牌与 `CommitGate` |
| [02-undo-and-command.md](02-undo-and-command.md) | `Command::execute() -> Box<dyn Command>` 对称逆命令、`UndoStack`、`DocumentEditor` 三通道脏状态与代次、四阶段 `PdfSession`、`EditCommand`/`inverse()`、具体命令族、当前限制与待修复项 |
| [03-page-rendering.md](03-page-rendering.md) | PDFium `render_region` 与瓦片矩阵、`RenderKey`/`RenderGuard`/`PdfiumGate`、`PageTextureCache`、坐标变换（左下/左上原点）、`PaintBatch` 与 `BatchCallback` viewport 契约 |
| [04-save-mechanism-and-pdfcraft.md](04-save-mechanism-and-pdfcraft.md) | 唯一写盘入口与原子写、触发链路、能力有无清单、PDFium `FPDF_INCREMENTAL` 事实、对照 pdfcraft 的待实现清单与落地顺序 |
| [05-architecture-evaluation.md](05-architecture-evaluation.md) | pdfcraft 四机制（扁平工具/仲裁表/`PendingEdit`/`Scope`）最小代码解释、Arc-macOS 与 pdfcraft 架构对照、十维度评估框架与 Arc-Rust 落地映射 |
| [06-interaction-architecture-plan.md](06-interaction-architecture-plan.md) | 交互架构改造的评估、方案与分阶段计划：现状评分与问题清单、方案选型、目标架构与 API 形态、异步手势补偿、actor 侧 `Scope` 与 `PendingEdit` outcome、P0~P4 实施与回退 |

## 快速结论

- **消息边界**：UI 与 PDFium 之间隔着 `PdfiumActor`（`mpsc::UnboundedSender<Request>` + `oneshot` 回复），`Document`/`DocumentEditor` 为 `!Send`，原始 `FPDF_*` 句柄永不越过 actor 边界。
- **撤销**：Command 模式（对称逆命令），每文档独立 `UndoStack`；⚠️ 当前 `UndoStack::default()` 的 `limit=0` 使生产环境有效撤销深度仅为 1 步，需优先修复。
- **渲染**：`serial::with_pdfium` 可重入串行锁保证 PDFium 线程安全；优先级调度基础设施已就绪但当前 egui 画布使用占位 `RenderGuard`，实际取消靠 `guard.set(false)` + `ContentGeneration`。
- **保存**：`FPDF_SaveAsCopy(..., 0)` 全量原子写；PDFium 本身支持 `FPDF_INCREMENTAL` 增量保存，自动保存、恢复侧车、关闭保存守卫、`check_save` 与磁盘备份尚未实现，可对照 pdfcraft 补齐。
