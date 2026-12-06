# ArcPDF-macOS / Arc-Rust 线程模型分析

> 分析日期：2026-12-05  
> 范围：`/Users/Daniel/Projects/ArcPDF-macOS`（App 源码）及其 PDF 内核 Pod `/Users/Daniel/Projects/ArcPDFKit`，以及 `/Users/Daniel/Projects/Arc-Rust`（Rust 重写侧）。  
> 结论均附文件与行号，便于复核。

---

## 摘要

1. **ArcPDF-macOS 不是“UI 线程直接画 PDF”模型。** 它把线程分成四层：主线程（AppKit/交互/轻量失效）、**进程唯一全局 Pdfium 串行队列**（所有 FPDF 调用）、每文档 WebP 解码队列、`CATiledLayer` 自有后台渲染线程。
2. **关键不是“pdfium 异步绘制再回主线程上屏”这么简单**：整页 preview 确实回到主线程写 `CALayer.contents`；但**高清瓦片是在 `CATiledLayer` 的后台渲染线程里 `ctx.draw(image, in:)` 直接 blit 上屏**，主线程只收到 `setNeedsDisplay` 这类轻量失效。这正是快速滚动不卡主线程的核心。
3. **Rust 语言层没有“UI 线程”概念**，只有 OS 线程和 `Send/Sync` 契约；UI 主线程亲和性来自平台框架（AppKit/GPUI）。Arc-Rust 中 `app.run` 在主线程，PDFium 跑在 GPUI `spawn_dedicated` 的专用后台线程，外加一层**进程级可重入全局锁**；ABI 句柄是线程本地的。
4. 两个实现都选择了“全局串行 PDFium”，根因相同：PDFium 有进程级无锁共享状态（典型是全局字体映射表 `CFX_FontMapper`），不是简单加锁就能并行。

---

## 1. ArcPDF-macOS 线程全景

| 线程/队列 | 定义位置 | 是否串行 | 职责 | 与主线程的关系 |
|---|---|---|---|---|
| **主线程** | AppKit `NSApplication` 主线程；`PageView`/`DocumentView` 等 `NSView` | — | 布局、滚动回调、创建/回收 `PageView`、写 `previewLayer.contents`、`NSView.setNeedsDisplay`、模型态收编 | 自身 |
| **全局 Pdfium 队列** | `ArcPDFKit/Classes/PDFium/Document.swift:149-151` | 是（无 `.concurrent`） | **全部** PDFium 调用：渲染、文本、注解、保存、合并、表单 | 通过 `document.perform` 异步投递；`await MainActor.run` 回主线程 |
| **WebP 解码队列** | `Document.swift:183-185` | 是（每文档一条） | preview/thumbnail 缓存的 WebP 解码 | 通过 `document.decompress` 异步投递，与 pdfium 队列并行 |
| **`CATiledLayer` 后台渲染线程** | AppKit/Core Animation 提供；`PDFTiledLayer.swift:10-24` 配置参数 | 多线程 | tile 的 `draw(_:in:)`、缓存命中时 `ctx.draw` blit | 不回主线程 blit；只 `setNeedsDisplay` |
| **辅助队列/锁** | `SearchViewController.swift:103-107`（OperationQueue 并发 1）、`RecentDocumentsStore.swift:27`、`DocumentFileObserver.swift:25-30`、`PDFiumInitializer.swift:16` 等 | 各异 | 搜索、文件 IO、初始化幂等 | 与渲染主线无关 |

全局串行队列的定义与不变量：

```149:151:/Users/Daniel/Projects/ArcPDFKit/Classes/PDFium/Document.swift
public static let pdfiumQueue: DispatchQueue = DispatchQueue(
    label: "com.arc.pdfium.serial.global",
    qos: .userInitiated)
```

统一投递口 `Document.perform`（`Document.swift:258-269`）用 `withCheckedContinuation` 包一层 `pdfiumQueue.async`，并在 DEBUG 下用 `dispatchPrecondition(.onQueue(...))` 断言。注释明确写了“单文档串行不够，必须进程唯一”。

### 为什么必须进程唯一

`Document.swift:139-148` 的注释给出实测事故：PDFium 文档级操作本可并行，但 `CFX_FontMapper::m_InstalledFonts` 是进程级、无锁、惰性扩容的全局 vector；多个文档并发触发字体替换会在扩容时损坏堆（崩溃栈 `AddInstalledFont → __emplace_back_slow_path → pointer being freed was not allocated`）。因此**所有标签页/窗口/批量任务共享一条队列**。

Rust 侧给出了同构设计：`arc-pdf-engine/src/serial.rs:1-11` 注释说明即便 Rust wrapper 是 `!Send`，不同文档仍可能从不同线程被调用，因此用 `static PDFIUM_LOCK: OnceLock<Mutex<()>>` 收口，并用 `thread_local! LOCK_DEPTH` 实现可重入（`serial.rs:16-55`）。

---

## 2. PageView 的 preview + tiledLayer 绘制链路

### 2.1 触发源

- 滚动：`PDFClipView` bounds 变化 → `PDFView.clipViewDidChangeBounds` → `DocumentView.visibleRectDidChange` → `didScrollSinglePageScroll`（`DocumentView.swift:240-302`）。
- 预载带：`visibleRect.insetBy(dx: 0, dy: -preloadVerticalMargin)`，`preloadVerticalMargin` 约 0.8 屏（`DocumentView.swift:47-49,255`）。
- 新建页：`makePageView` 后对 `wantedVisibleSet` 每页调用 `renderPreviewIfNeeded()`（`DocumentView.swift:267-295`）。
- 布局/失效：`PageView.layout()` → `renderPreviewIfNeeded()`（`PageView.swift:187-193`）；`invalidateContent(in:)` 置脏并按需重渲（`PageView.swift:532-593`）。

### 2.2 低清 preview（整页，回主线程上屏）

`PageView.swift:210-278` 是 `@MainActor` 方法，链路：

1. 已有图且不脏：只 `tiledLayer?.setNeedsDisplay()` 返回（`:212-216`）。
2. 构造 `cacheKey`、`scale = Constants.previewScale(...)`，捕获弱引用 `PageViewVisibility` 以避免跨线程捕获非 Sendable 的 `PageView`（`:218-242`）。
3. **缓存命中**：`await document.decompress { previewCache.image(forKey:) }`（`:235`）→ WebP 解码在 `decompressQueue`，不占主线程。
4. **缓存未命中**：`await document.perform { ... }`（`:243-259`）→ 在 `pdfiumQueue` 上：
   - 二次检查缓存（`:245-247`）；
   - `shouldRenderBlock` 检查“仍在预载区 + 仍无缓存”（`:248-253`）；
   - `page.renderRect(frame, scale:..., isRenderAnnot:false, renderForms:false)`（`:254`）；
   - `previewCache.setImage`（`:256`）。
5. **回主线程**：`await MainActor.run`（`:265-276`）写 `previewLayer?.contents = image`、`snapshotCache`、`previewIsDirty = false`、`updateShadowPath()`、`textHighlightsView.setNeedsDisplay`、`invokePageRenderedHandlerIfNeeded()`、`tiledLayer?.setNeedsDisplay()`。

`Page.renderRect`（`ArcPDFKit/Classes/PDFium/Page.swift:244-362`）是唯一渲染入口：先建 `CGContext` 作为位图后端，`FPDFBitmap_CreateEx` 直接挂到 `context.data`（`:297-303`），`FPDF_RenderPageBitmapWithMatrix`（`:347`）+ `FPDF_FFLDrawWithMatrix`（`:350`）+ 夜间模式处理，最后 `context.makeImage()`（`:357`）。入口和渲染前各做一次 `shouldRenderBlock` 检查（`:253-255,338-341`）。

### 2.3 高清瓦片（CATiledLayer，后台线程 blit）

层配置 `PDFTiledLayer.swift:16-24`：`levelsOfDetail = 32`、`levelsOfDetailBias = 31`、`tileSize = 512 * backingScaleFactor`。`PageView` 内部逻辑瓦片是 128×128（`PageView.swift:84-85`）。

`PageView.draw(_ layer:, in ctx:)`（`PageView.swift:846-913`）运行在 **Core Animation 的 `CATiledLayer` 后台渲染线程**，流程：

1. 从 `ctx.boundingBoxOfClipPath` 和 `ctx.ctm` 算出本次超格与 `targetScale`，按 128pt 切格（`:854-876`）。
2. 每格查 `tileCache`（`FPDFRenderCache(mode:.tile)`）：
   - 命中：`ctx.draw(image, in: tileRect)`（`:885`）**就在后台线程直接 blit 到 layer backing store**；若 `cached.scale == targetScale`，`return` 不再触发重画（`:887-889`），避免自刷反馈环。
   - 未命中/scale 不符：构造 `shouldRenderBlock`（`:894-901`，可见性 + 竞态缓存双重检查），调用 `drawTile`（`:902-907`）。
3. `drawTile`（`:919-946`）开 `Task`，在 `pdfiumQueue` 上 `page.renderRect` 并 `tileCache.setImage`（`:931-937`）；只有**本次真的产出新图且仍可见**才 `tiledLayer?.setNeedsDisplay(rect)`（`:942-943`）。下一次 `CATiledLayer` draw 周期再把新图 `ctx.draw` 上屏。

```942:943:/Users/Daniel/Projects/ArcPDF-macOS/Quill/PDFKit/View/PageView.swift
if (renderedImage ?? nil) != nil, self.isRectVisible(rect) {
    self.tiledLayer?.setNeedsDisplay(rect)
}
```

`isRectVisible` / `isRectInPreloadRange` 是 `nonisolated`；主线程用 `MainActor.assumeIsolated`，后台线程用 `DispatchQueue.main.sync` 读取可见性（`:971-996`）。

### 2.4 完整链路图

```
滚动/布局
  └─(主线程) DocumentView.visibleRectDidChange → renderPreviewIfNeeded
       └─(主线程 Task) ┬─ decompressQueue: WebP 解码 hit
                       └─ pdfiumQueue: page.renderRect → previewCache
                            └─(MainActor.run) previewLayer.contents / tiledLayer.setNeedsDisplay
                                 └─(CATiledLayer 后台线程) draw(_:in:)
                                      ├─ tileCache hit → ctx.draw 直接 blit（不上主线程）
                                      └─ miss → drawTile Task → pdfiumQueue renderRect
                                                   → tileCache.setImage → setNeedsDisplay(rect)
                                                   → 下一轮 draw → ctx.draw blit
```

---

## 3. 快速滚动为什么不阻塞主线程

| 机制 | 证据 | 效果 |
|---|---|---|
| 主线程零 PDFium 渲染 | preview/tile/注解全部走 `document.perform`；`PageView.swift:243,295,931`、`AnnotationLayer.swift:164-200` | 重活不在 UI 线程 |
| WebP 解码外移 | `Document.swift:183-185,273-280`；`PageView.swift:235` | 缓存页进入视口不再主线程解码 |
| 两级可见区 | 预载带 0.8 屏（`DocumentView.swift:47-49,255,290-295`），tile 严格 `visibleRect`（`PageView.swift:896,924,942`） | 屏外格不占队列 |
| 渲染期守卫 | `Page.swift:253-255,339-341`、`PageView.swift:894-901` | 滚出视口/竞态命中即返回 nil，不写脏 |
| 防自刷新反馈环 | `PageView.swift:883-889,928-943`：命中缓存不触发 `setNeedsDisplay` | 避免队列被同格反复塞满 |
| 延迟回收 | `DocumentView.swift:304-329`，`asyncAfter(0.15)` + 取消旧 work item + 离开前 `renderPreviewIfDirty()` | 抖动滚动不抖动建页 |
| 任务取消 | `previewTask?.cancel()` + `Task.isCancelled`（`:284,306`）、work item cancel、搜索 generation | 过期结果有丢弃路径 |
| 缓存分层 | `previewCache`（WebP）、`tileCache`（raw CGImage）、`snapshotCache` | 命中即省掉 PDFium |

**残留风险**（不是“完全无主线程开销”）：

- `PageView.swift:975,993` 后台 `DispatchQueue.main.sync` 读可见性：虽是短读，仍构成“后台等主线程”，在极端负载下会放大主线程延迟。
- `docs/performance/concurrency-model-race-backlog.md:79`：原生表格开启时 `TextHighlightsView.draw(_:)` 在主线程跑 FPDFText 查询；文档称 AI 已接管表格、拟删除。
- `docs/performance/pdfiumqueue-sync-audit.md:26-39` 记录了主线程 `pdfiumQueue.sync` 与队列内等主线程互道的实测死锁（`TextCreateSession.fontMetrics`），目前热路径已改异步，但 `close()`、`commitSync` 等 teardown 仍保留 sync。
- `PDFTiledLayer` 未设置 `fadeDuration = 0` 或自定义 `drawsAsync`；LOD 32 / bias 31 与 512×backing 超格组合可能带来多余 overdraw，需实测。

---

## 4. Rust 是否有“UI 线程”？线程模型详解

### 4.1 语言层

**Rust 标准库没有“UI 线程”这个一等概念。** `main` 所在线程只是运行 `main()` 的普通 OS 线程；`std::thread::spawn` 创建 OS 线程；并发安全由 `Send`/`Sync` 在编译期表达；事件循环、线程亲和性、主线程断言都由具体框架（AppKit/UIKit/Win32/GPUI/winit 等）约定。Rust 的 `async` 也不绑定线程——future 在哪个线程 poll 取决于 executor。

### 4.2 Arc-Rust 中的实际形态

- **UI/主线程**：`crates/arc-pdf-app/src/main.rs:5-18` 调 `gpui_platform::application()` + `app.run(...)`；macOS 上 AppKit 要求 UI 操作在主线程。GPUI 的 `App::spawn` 文档显式写 “Spawns the future ... on the main thread”（`vendor/zed/crates/gpui/src/app.rs:2559-2572`）。
- **PDFium 专用线程**：`crates/arc-pdf-viewer/src/actor.rs:20-35` 用 `BackgroundExecutor::spawn_dedicated` 起一个**真实独立 OS 线程**跑 `worker::run`；`worker.rs:355-368` 是 `while let Some(request) = receiver.next().await { handle(...) }` 的 FIFO 循环。GPUI 测试也证明 `spawn_dedicated` 使用独立线程（`vendor/zed/crates/gpui/src/platform_scheduler.rs:242-263`）。
- **全局锁**：`crates/arc-pdf-engine/src/serial.rs:16-55`，`PDFIUM_LOCK: OnceLock<Mutex<()>>` + `thread_local LOCK_DEPTH` 可重入；所有 FPDF 调用都经 `with_pdfium`。这是比 Swift 队列更低一层的安全网。
- **跨线程边界**：`Document`/`DocumentEditor` 用 `PhantomData<*const ()>` 显式 `!Send`（`engine/src/document.rs:11-19`、`editor.rs:1-6`）；跨 actor 只传 Send 快照，编译期断言在 `viewer/src/actor.rs:243-255`；裸句柄不跨线程。
- **结果回传**：`oneshot::Receiver<Result<Raster,...>>`（`actor.rs:122-154`）；UI 侧 `cx.spawn` / `window.spawn` 等待后用 `cx.update_entity` 写实体（`viewer/src/controller/tiles.rs:56-77`、`preview.rs:36-73`）。
- **C ABI**：`crates/arc-pdf-abi/src/lib.rs` 导出 12 个 `#[no_mangle]` 函数；句柄表是 `thread_local! STATE: RefCell<Option<AbiState>>`（`:113-128`），跨线程返回 `ERR_INVALID_HANDLE`；宿主 hook 是同步 C 函数指针（`:65-95,178-215`）。**Rust 侧没有“回主线程”的机制，由宿主负责。**
- 工作区内没有 `.swift` 文件；当前 macOS App 仍通过 Pod `ArcPDFKit`/`ArcPDFium` 调用 C PDFium（`ArcPDF-macOS/Podfile:10-12`），未直接调用 Rust `arcpdf_*` ABI。

### 4.3 Swift 与 Rust 对照

| 维度 | ArcPDF-macOS (Swift) | Arc-Rust |
|---|---|---|
| UI 线程 | AppKit 主线程 + `@MainActor` | GPUI 主线程（`app.run` / `App::spawn`），由平台约定而非语言 |
| PDFium 串行化 | GCD 全局 serial queue `com.arc.pdfium.serial.global` | 专用 actor 线程 + 进程级可重入 `Mutex` |
| 任务投递 | `Document.perform` → `pdfiumQueue.async` | `mpsc::unbounded` + `oneshot` |
| 排队策略 | FIFO，无优先级 | FIFO，无优先级（虽有 `RenderScheduler::Priority` 定义但未接入 actor） |
| 过期控制 | `shouldRenderBlock` + `Task.isCancelled` | `RenderGuard`（`AtomicBool` + 版本 `AtomicU64`）+ generation |
| 句柄线程性 | Swift 对象 + 队列约定 | `!Send` wrapper、ABI 线程本地句柄表 |
| 缓存 | WebP preview + raw tile CGImage | WebP preview + `RenderImage`，tile 随实体销毁 |
| 回 UI | `MainActor.run` 写 layer / `DispatchQueue.main.async` | `cx.update_entity`（主线程 poll 的 future） |

---

## 5. 优化方向（按收益/风险排序）

### P0 — 低风险、高收益

1. **给串行队列加优先级与合并去重。**  
   Swift 的 `pdfiumQueue` 是纯 FIFO：快速滚动时，已滚出视口的旧 tile 任务仍排在前面，只在真正执行时被 `shouldRenderBlock` 拒绝，白白占队列。建议在 `perform` 前加一层调度器：按 `(visible tile > preview > prefetch > search/export)` 分级，同 `(page, tile, scale, generation)` 只保留最新请求，出队时再做一次 generation/可见性判断。Rust 侧同理：`RenderScheduler::Priority`（`crates/arc-pdf-render/src/lib.rs:138-144`）已定义但未接进 actor，且 `actor.rs:24,29` 是 `mpsc::unbounded`，建议改优先级通道 + 队列长度上限/背压。

2. **把 Rust 主线程上的 CPU 工作移走。**  
   `cx.spawn` / `window.spawn` 的 future 在主线程 poll（`app.rs:2559-2572`）。`viewer/src/controller/preview.rs:51-57` 的 `encode_rgba`（WebP 编码）和 `RasterImage::from_raster`（逐行拷贝）都发生在这条路径上；tiles.rs:63 也有 `from_raster`。Swift 的做法是把 WebP 编码放进 `pdfiumQueue` 内的 `previewCache.setImage`（`FPDFRenderCache.swift:51-54`）。Rust 可用 `BackgroundExecutor::spawn` 做编码/格式转换，完成后仅 `cx.update_entity` 提交 `RenderImage`。

3. **消除残余 `DispatchQueue.main.sync`。**  
   `PageView.swift:975,993` 的可见性查询改为主线程维护的“可见页/可见格快照 + generation”，后台只读原子快照。这样彻底断开“后台等主线程”的路径。

4. **去掉 Rust 冗余逐行拷贝。**  
   `engine/src/page.rs:65-72` 和 `annotation.rs:244-250` 生成的 `Raster.stride` 恒等于 `width * 4`，`pixels.len == width*height*4`，且 BGRA→RGBA 已原地 swap。因此 `page_view.rs:36-45` 的 `image_from_raster` 逐行 `copy_from_slice` 可以改为直接把 `raster.pixels` 移动进 `RgbaImage::from_raw`（仅当 stride 相等时走快路径），省一次全帧拷贝。

### P1 — 结构性优化

5. **缓存与内存治理。**  
   Swift `tileCache` 是 `.tile` 模式且无容量上限（`FPDFRenderCache.swift:63-72,87-89`），只随 `PageView` 销毁释放；key 为 `"\(index)-\(x)-\(y)"`（`PageView.swift:915-917`），scale 不符时覆盖旧图，缩放回退需重渲。建议：全局字节预算 LRU、key 含 scale bucket 与 generation（Rust `TileKey` 已含 `ScaleBucket`/`ContentGeneration`，可借鉴）。另注意 `FPDFRenderCache.currentTotalSize` 是普通 `Int`（`:37`），`setImage`/`evictOldest`/`removeImage` 跨线程改写时不受 `ThreadSafeDictionary` 保护，存在数据竞争，应纳入同一锁或原子计数。

6. **不要试图简单并行化 PDFium 本身。**  
   全局字体表等无锁状态是硬约束（Swift `Document.swift:139-148`、Rust `serial.rs:3-6`）。可行的并行化路径只有：
   - 把**非 PDFium 阶段**（WebP 编解码、夜间模式像素变换、文本布局后处理、瓦片合成）移到线程池；
   - 升级/打补丁让 PDFium 全局状态线程安全；
   - 真需要多文档并行时采用**进程隔离**（每进程一套 PDFium 全局状态），代价是 IPC 与内存。

7. **tile 参数与预取策略实测调优。**  
   `levelsOfDetail = 32` / `bias = 31` / `tileSize = 512*backing` / 逻辑格 128pt 的组合值得 A/B：可按 zoom 分桶选择 tile 粒度、`fadeDuration = 0` 减少交叉淡入、依据滚动速度动态扩展预载带；同时为 `CATiledLayer.draw` 增加 signpost 计时，确认后台 blit 是否成为瓶颈。

8. **可观测性。**  
   为 `renderRect` 加 `os_signpost`；采集队列深度、任务在队列中的等待时间、stale 丢弃率、preview/tile 命中率、主线程 hang time、tile 内存峰值。没有这些指标，优先级和缓存策略的调整只能靠感觉。

---

## 6. 关键文件索引

| 主题 | 路径 |
|---|---|
| 全局 pdfium 队列、`perform`、`decompress` | `/Users/Daniel/Projects/ArcPDFKit/Classes/PDFium/Document.swift:139-185,249-280` |
| 唯一渲染入口 `renderRect` | `/Users/Daniel/Projects/ArcPDFKit/Classes/PDFium/Page.swift:244-362` |
| PageView preview / tile 上屏 | `/Users/Daniel/Projects/ArcPDF-macOS/Quill/PDFKit/View/PageView.swift:210-314,846-996` |
| TiledLayer 配置 | `/Users/Daniel/Projects/ArcPDF-macOS/Quill/PDFKit/View/PDFTiledLayer.swift:10-24` |
| 滚动预载/回收 | `/Users/Daniel/Projects/ArcPDF-macOS/Quill/PDFKit/View/DocumentView.swift:240-329` |
| 缓存实现与线程安全 | `/Users/Daniel/Projects/ArcPDFKit/Classes/Render/FPDFRenderCache.swift`、`Classes/Utility/ThreadSafeDictionary.swift` |
| 并发/死锁审计 | `/Users/Daniel/Projects/ArcPDF-macOS/docs/performance/concurrency-model-race-backlog.md`、`pdfiumqueue-sync-audit.md` |
| Rust 全局 PDFium 锁 | `/Users/Daniel/Projects/Arc-Rust/crates/arc-pdf-engine/src/serial.rs:1-55` |
| Rust actor 与 worker | `/Users/Daniel/Projects/Arc-Rust/crates/arc-pdf-viewer/src/actor.rs:20-35`、`actor/worker.rs:334-368` |
| Rust 渲染与回 UI | `/Users/Daniel/Projects/Arc-Rust/crates/arc-pdf-engine/src/page.rs:53-143`、`crates/arc-pdf-viewer/src/controller/{preview,tiles}.rs`、`crates/arc-pdf-view/src/page_view.rs:36-51` |
| Rust App/UI 线程 | `/Users/Daniel/Projects/Arc-Rust/crates/arc-pdf-app/src/main.rs:5-18`、`vendor/zed/crates/gpui/src/app.rs:2559-2572` |
| C ABI 线程契约 | `/Users/Daniel/Projects/Arc-Rust/crates/arc-pdf-abi/src/lib.rs:65-128,178-215`、`docs/C_ABI_CONTRACT.md` |
