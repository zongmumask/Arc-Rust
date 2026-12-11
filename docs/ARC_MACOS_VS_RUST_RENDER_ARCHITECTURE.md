# Arc-macOS 与 Arc-Rust PDF 渲染架构对比

> 性质：只读静态源码分析 + 架构对比文档。未修改 Arc-macOS、ArcPDFKit 或 Arc-Rust 的运行时代码，未运行应用，未做帧时间/内存/命中率 profiling。
>
> 标记约定：
>
> - **【源码】**：当前源码或工程配置可直接验证。
> - **【推断】**：基于源码调用链的架构判断。
> - **【文档】**：来自仓库内文档，可能与源码漂移，使用时已标注。
>
> 分析对象：
>
> - Arc-macOS：`/Users/danielhu/Projects/Arc-macOS`
> - ArcPDFKit：`/Users/danielhu/Projects/ArcPDFKit`（Arc-macOS 通过 dev pod 实际编译此仓库）
> - Arc-Rust：`/Users/danielhu/Projects/Arc-Rust`（含本轮已落地的瓦片缓存/调度改造）

---

## 0. 结论先行

**【源码 + 推断】** Arc-macOS 是一套 **AppKit 多 NSView/CALayer 分层 + CATiledLayer + 进程唯一 PDFium 串行队列** 的成熟架构：低清 preview 作为独立 `CALayer`，高清瓦片由 `PDFTiledLayer` 在渲染服务线程按需回调，批注/文本/编辑各自叠加独立视图层。优点是层级清晰、系统级瓦片 LOD 成熟、局部脏区失效精细；代价是 UI 层级复杂，并存在主线程 `performSync` 与队列内 `DispatchQueue.main.sync` 互等的历史风险。

**【源码 + 推断】** 当前 Arc-Rust 是一套 **GPUI 单 canvas 合成 + 显式 ScaleBucket/TileGrid + 进程级 PdfiumGate + 参数化缓存键** 的架构。本轮改造后补上了按字节预算的瓦片 LRU、旧 bucket 整页回退、wanted 排序/取消和同页整页渲染后切片。Rust 侧在缓存正确性、取消协议和调度显式性上已经超过旧 Swift 的一些历史实现，但在脏区增量失效、稳定页身份重映射、统一缓存治理和系统级瓦片 LOD 上仍不等价。

**【结论】** 如果继续演进 Arc-Rust，优先借鉴 Arc-macOS 的不是 `CATiledLayer` 本身，而是：

1. 局部脏区的“预渲后一次性换装”协议；
2. 跨 preview/tile/thumbnail 的统一缓存视角；
3. 可见页资源卸载与页面 identity 保护；
4. 对主线程/队列互等的严格禁令。

---

## 1. 源码口径：ArcPDFKit 到底编译哪份

**【源码】** `/Users/danielhu/Projects/Arc-macOS/Podfile:10`：

```ruby
pod 'ArcPDFKit', :path => '../ArcPDFKit'
```

因此承担 PDFium 渲染、缓存、文档模型职责的权威源码是：

- `/Users/danielhu/Projects/ArcPDFKit/Classes/**`

而不是：

- `/Users/danielhu/Projects/Arc-macOS/Pods/ArcPDFKit/Classes/**`

**【源码】** 两份副本已经漂移，例如权威 `FPDFRenderCache.swift:10-14` 的 `.tile(maxCapacity: Int? = nil)` 支持容量参数，而 Pods 副本仍是旧形态；`PageView.swift:84` 使用 `.tile(maxCapacity: 256 * 1024 * 1024)`，只有权威源能编译。

**【结论】** 任何引用 `Pods/ArcPDFKit/...` 的旧文档行号都可能过期；本文以 `ArcPDFKit/Classes/**` 为准。

---

# 第一部分：Arc-macOS 当前架构

## 2. 窗口如何显示 PDF：完整 UI 层级

### 2.1 容器链

**【源码】** 从应用入口到 PDF 内容为：

```text
AppDelegate
  showMainWindow()                         AppDelegate.swift:161,179
  └─ PDFWindowController                   PDFWindowController.swift:13
     └─ PDFWorkspaceSplitViewController    PDFWorkspaceSplitViewController.swift:23
        └─ PDFTabBarController (NSTabView) PDFTabBarController.swift:42
           └─ PDFViewController            PDFViewController.swift:51
              └─ PDFView : NSScrollView    PDFView.swift:13
```

**【源码】** `PDFWindowController` 将 `splitViewController` 设为 `window.contentViewController`；`PDFTabBarController` 用 `NSTabViewItem(viewController: pdfController)` 承载每个文档页签；`PDFViewController.configViews()` 把 `pdfView` 加入自身 view：`PDFViewController.swift:196-198`。

### 2.2 PDFView 内部层级

**【源码】** `PDFView.init(frame:document:...)` 位于 `PDFView.swift:161-193`：

- `:13` `PDFView: NSScrollView`
- `:22` `let clipView = PDFClipView()`
- `:35-37` `layoutView = documentView as! DocumentView`
- `:182-183` `clipView.delegate = self; contentView = clipView`
- `:185` `documentView = DocumentView(...)`
- `:178-180` `allowsMagnification = true`，`maxMagnification = Constants.levelsOfDetail`

**【源码】** 层级如下：

```text
PDFView : NSScrollView
└─ PDFClipView : NSClipView
   └─ DocumentView : NSView
      └─ pageContainerView : NSView
         └─ PageView : NSView        // 仅可见 + 0.8 屏预载页
```

`DocumentView.swift:31-33` 持有：

- `pageViewFrames`：所有页的 frame，全量常驻；
- `pageContainerView`：PageView 直接父视图；
- `visiblePageViews`：当前存在的 PageView 实例。

**【结论】** **【源码】** 全量页只计算 frame，不创建所有 PageView；**【推断】** 这是 Swift 侧的“虚拟化”边界：布局几何全量，视图/位图按需。

### 2.3 PageView 内部 layer/subview 堆叠

**【源码】** `PageView.setupViews()` 位于 `PageView.swift:367-387`，按插入顺序：

```text
shadowLayer (CALayer, insert at 0)
previewLayer (CALayer, 低清整页 WebP)
PDFTiledLayer (CATiledLayer, 高清瓦片)
TextHighlightsView
AnnotationCanvasView
hoverLayerView
sessionLayerView
bookmarkCornerView
动态层：DashedOutlineView / SearchResultView / AlignmentGuideView / Lookup 锚点
```

**【推断】** 最终视觉顺序是“阴影 → 低清底图 → 高清瓦片 → 文本高亮 → 批注/表单 → 编辑交互 → 搜索/对齐等临时覆盖”。源码没有显式 `zPosition`，层级来自插入次序。

### 2.4 坐标系

**【源码 + 推断】**

- `DocumentView.swift:272-277` 用 `make.bottom.equalTo(self).offset(-frame.origin.y)`，说明 AppKit 默认左下原点、y 向上。
- PDF 用户空间到视图空间通过 `page.cropBoxOffset.reverse()` 换算，例如 `PageView.swift:566-572`。
- `ArcPDFKit/Classes/PDFium/Page.swift:487-493` 在 macOS 分支做 `y = pageSize.height - rect.origin.y - rect.size.height`，把左下 y-up 的局部 rect 转成位图/设备顶缘坐标。
- `PDFClipView.constrainBoundsRect` 在小文档时居中，会影响 `visibleRect.origin` 读数。

---

## 3. preview 与瓦片：生成、存储和叠加

### 3.1 低清整页 preview

**【源码】** `PageView.renderPreviewIfNeeded()`：`PageView.swift:211-308`。

关键事实：

| 项目 | 实现 |
|---|---|
| 触发 | `DocumentView.didScrollSinglePageScroll` 对 wanted 页强制调用（`DocumentView.swift:290-295`）；`PageView.layout()` 也调用 |
| scale | `Constants.previewScale(for:)`，base 2×，最大边 1600px（`Constants.swift:104-114`） |
| cache key | `"\(page.index)"`（`PageView.swift:223`），**page-only** |
| 缓存实例 | `document.previewCache`，associated object，`FPDFRenderCache(mode: .preview(maxCapacity: 256MB))`（`Document+.swift:38-51`） |
| 命中路径 | `await document.decompress { previewCache.image(forKey:) }`，WebP 解码在 `decompressQueue`（`PageView.swift:244-247`） |
| 未命中 | `document.perform { page.renderRect(..., isRenderAnnot:false, renderForms:false) }`，在 `pdfiumQueue`（`PageView.swift:268-281`） |
| 上屏 | `MainActor.run` 设置 `previewLayer?.contents = image`，同时写 `snapshotCache`，再触发 `textHighlightsView.setNeedsDisplay` 与 `tiledLayer?.setNeedsDisplay()`（`PageView.swift:292-305`） |
| 去重/取消 | `previewTask == nil` 守卫、`previewGeneration` 代际校验（`PageView.swift:218-232,285-295`） |

**【源码】** 脏预览重渲 `regeneratePagePreview()` 使用 `isRenderAnnot: true`（`PageView.swift:328`），但首渲使用 `false`。

**【推断】** 同一个 page-only key 会承载两种不同参数的图像；重渲后若 `AnnotationCanvasView` 仍单独叠加批注，存在**批注双重绘制**风险；转场快照也会带上批注，与网格缩略图口径不一致。

### 3.2 高清瓦片

**【源码】** `PDFTiledLayer: CATiledLayer`：`PDFTiledLayer.swift:10-24`。

- `levelsOfDetail = Constants.levelsOfDetail`
- `levelsOfDetailBias = Constants.levelsOfDetail - 1`
- `tileSize = 512 * NSScreen.main.backingScaleFactor`（2x 屏为 1024×1024 point 超格）
- `PDFView.maxMagnification = Constants.levelsOfDetail`（`PDFView.swift:179`）

**【源码】** PageView 内部按 `fixedTileSize = 128` 逻辑格切分（`PageView.swift:85`）：

- `draw(_:in:)`：`PageView.swift:886-954`，运行于 CATiledLayer 的渲染服务后台线程；
- 从 `ctx.boundingBoxOfClipPath` 取超格，从 `ctx.ctm.a/d` 取 `targetScale`；
- 逐 128×128 逻辑格查 `tileCache`；
- key = `"\(index)-\(col)-\(row)"`，**不含 scale**（`PageView.swift:956-958`）；
- 命中且 `cached.scale == targetScale` 直接 blit 并结束；
- 命中但 scale 不同则先 blit 旧图垫一帧，再异步重渲；
- 未命中走 `drawTile(with:identifier:scale:shouldRenderBlock:)`（`PageView.swift:960-989`）。

**【源码】** `drawTile` 在 `document.perform` 上调用 `page.renderRect(..., isRenderAnnot:false, renderForms:false)`，写 `tileCache`，仅当“本次真的写入了新图且仍可见”才 `tiledLayer?.setNeedsDisplay(rect)`。

**【源码】** 注释 `PageView.swift:971-973` 明确记录过历史 bug：丢弃 `renderRect` 返回值导致已命中缓存的格仍反复碰脏，形成永久自刷环。

### 3.3 叠加关系

**【源码 + 推断】** 同一 PageView 内 `previewLayer` 在下、`tiledLayer` 在上；预览先上屏，高清瓦片异步逐格替换。未渲染格仍露出低清底图，避免白块。批注和表单不烘焙进页面位图，而是由上层 `AnnotationCanvasView` 独立绘制。

---

## 4. Arc-macOS 的缓存策略

### 4.1 统一容器 `FPDFRenderCache`

**【源码】** `/Users/danielhu/Projects/ArcPDFKit/Classes/Render/FPDFRenderCache.swift`：

- `Mode` 三态：`.preview(maxCapacity:)`、`.thumbnail(maxCapacity:)`、`.tile(maxCapacity: Int? = nil)`（`:10-14`）；
- 存储：`ThreadSafeDictionary<String, FPDFCachedImage>` + `frameCache` + 裸 `Int currentTotalSize`（`:43-46`）；
- preview/thumbnail 存 WebP 压缩字节，tile 存原始 `CGImage`（`:56-82`）；
- 超预算按 `timestamp` 最小者循环淘汰（`:96-98,116-128`）；
- 读命中不刷新 timestamp，**严格说是 FIFO 倾向的 LRU 混合**；
- 提供 `removeImage/removeAll/removeCache(in:)/removeCache(for:in:)`（`:130-161`）。

**【推断】** `currentTotalSize` 是无锁裸 `Int`，且 `setImage` 的“读旧值 → 减 → remove → set → 加”多步非原子；在 pdfiumQueue、主线程、decompressQueue 多路写入下存在数据竞争风险。类标为 `@unchecked Sendable`，编译器不检查。

### 4.2 各缓存对照

| 缓存 | 位置 | key | 内容/容量 | 失效 |
|---|---|---|---|---|
| preview | `Quill/Extensions/Document+.swift:38-51` | `"\(index)"` | WebP，256 MB | `invalidateContentViewRect` 删除并置 dirty；结构变化/关闭全部 tag 时 `removeAll` |
| thumbnail | `ArcPDFKit/Classes/PDFium/Document.swift:48` | `"\(i)"` / `"\(i)@N"`（`PageThumbnailProvider.swift:21-26`） | WebP，256 MB | `invalidatePageCaches` 只删基础 key；结构变化/关闭全部 tag 时 `removeAll` |
| tile | `Quill/PDFKit/View/PageView.swift:84` | `"\(index)-\(col)-\(row)"` | raw CGImage，256 MB，每 PageView 一份 | 不直接删；按脏区重渲覆盖 |
| snapshot | `PageView.swift:75-78` | 无 | 单 CGImage，随 PageView | 覆盖更新 |
| Printable preview | `Quill/Views/PrintablePDFView.swift:15` | `"\(index)"` | raw CGImage，无淘汰 | deinit 清空 |

**【源码】** thumbnail 的高倍 key `"\(i)@N"` 不被 `Document.invalidatePageCaches` 清理，属于潜在陈旧缓存。

### 4.3 失效与复用

**【源码】** 编辑/结构变化的统一入口是 `PageView.invalidateContent(in:)` / `invalidateWholePageContent` → `invalidateContentViewRect`（`PageView.swift:565-626`）：

1. 主线程同步删除 preview key，置 `previewIsDirty = true`；
2. 枚举 `frameCache` 找与脏区相交的瓦片；
3. `document.perform` 中按每片原 scale 预渲并覆盖写回；
4. 全部完成后一次性 `tiledLayer.setNeedsDisplay(viewRect)`，实现原子换装。

**【推断】** 这是 Arc-macOS 最值得借鉴的缓存协议：不是“删了等 draw 再渲染”，而是“先离线补齐，再一次性让系统层重画”。

---

## 5. Arc-macOS 的线程模型

### 5.1 队列清单

| 队列/执行域 | 定义 | 职责 |
|---|---|---|
| `Document.pdfiumQueue` | `ArcPDFKit/Classes/PDFium/Document.swift:139-151` | 进程唯一 serial queue，label `com.arc.pdfium.serial.global`，承载所有 PDFium 操作 |
| `Document.decompressQueue` | `Document.swift:180-185` | 每文档 serial queue，WebP 解码，与 PDFium 并行 |
| `Document.perform` | `Document.swift:258-269` | `withCheckedContinuation + pdfiumQueue.async`，DEBUG 下 `dispatchPrecondition(.onQueue)` |
| `Document.performSync` | `Document.swift:271-277` | 主线程 undo 路径同步等待队列 |
| `CATiledLayer` 渲染线程 | 系统管理 | `PageView.draw(_:in:)` 瓦片回调 |
| `SearchViewController.searchQueue` | `SearchViewController.swift:104-105` | OperationQueue，名义上串行 |

**【源码】** `pdfiumQueue` 必须进程唯一的原因写在 `Document.swift:139-148`：PDFium 的 `CFX_FontMapper::m_InstalledFonts` 等全局状态无锁且惰性初始化，多文档并行会损坏堆内存。

### 5.2 结果回主线程与死锁风险

**【源码】** 三种回主线程方式：

1. `await MainActor.run`：preview 上屏、annotation cache 写、部分通知；
2. `DispatchQueue.main.async`：`Document.invalidateDisplay`、搜索回调、渲染完成回调；
3. **`DispatchQueue.main.sync`**：`PageView.swift:1028,1045,1064` 的 `isPageVisible/isRectVisible/isRectInPreloadRange`，以及 `ThumbnailViewController.swift:25`。

**【源码 + 推断】** 死锁闭环可以构造：

```text
主线程：performSync → pdfiumQueue.sync(等待队列)
pdfiumQueue：renderRect → shouldRenderBlock → isRectVisible → DispatchQueue.main.sync(等待主线程)
```

**【源码】** `dispatchPrecondition` 只在 DEBUG 生效（`Document.swift:263`、`AnnotationRenderer.swift:28`），RELEASE 下纪律违例不会被拦截。

**【结论】** Arc-Rust 当前没有 `main.sync` 反向等待，这是架构上的明确改进，不应回退。

---

## 6. 滚动、缩放、编辑与页面生命周期

### 6.1 滚动

**【源码】** `DocumentView.swift:47-49`：

```swift
var preloadVerticalMargin: CGFloat { visibleRect.height * 0.8 }
```

滚动时 `didScrollSinglePageScroll` / `didScrollDoublePageScroll` 用扩展后的 visible rect 计算 wanted 页：

- 新页：`makePageView` + `addSubview` + SnapKit 约束 + `renderPreviewIfNeeded`（`DocumentView.swift:266-295`）；
- 离屏页：`removeInvisiblePages` 延迟 0.15s，二次校验后 `renderPreviewIfDirty → unloadPageResourcesIfPossible → removeInvisiblePageView`（`DocumentView.swift:304-328`）。

**【源码】** 卸载由 `Page.unloadIfNeeded` 执行，带 lease/dirty 保护（`ArcPDFKit/Classes/PDFium/Page.swift:353-392`）。

### 6.2 缩放

**【源码】** `PDFView.magnification.didSet` 发通知并设置 `isZooming`（`PDFView.swift:207-212`）。**【源码】** 全工程只写不读 `isZooming`，没有基于它的节流或降级。

瓦片层不显式清缓存；`draw` 从 CTM 读新 `targetScale`，scale 不匹配时旧图垫底、异步重渲覆盖。由于 tile key 不含 scale，32 级 LOD 下缩放往返会反复重渲。

### 6.3 编辑、夜间模式、OCG

- **编辑**：脏矩形入口见第 4.3 节；调用方需传“旧 bounds ∪ 新 bounds”。
- **夜间模式**：`PageView.swift:527-534` 切背景并 `invalidateWholePageContent()`。
- **OCG 图层可见性**：`LayerManager.toggleVisibility` 切 OCG 并通知 `AnnotationCanvasView` 刷新；**【源码】** PageView 未监听该通知，preview/tile/thumbnail 缓存不失效。若 OCG 影响内容流中的非批注图形，可能显示旧可见性。

---

## 7. Arc-macOS 当前性能债

**【源码 + 推断】** 当前主要问题：

1. `Pods/ArcPDFKit` 与 `../ArcPDFKit` 源码漂移；
2. `performSync` 与队列内 `main.sync` 构成死锁风险闭环；
3. tile key 不含 scale，缩放重渲抖动；
4. thumbnail 高倍 key 失效遗漏；
5. `FPDFRenderCache.currentTotalSize` 竞态与多步 set 非原子；
6. 主线程同步 WebP 解码（`PageThumbnailProvider.swift:84-93`、`LinkDestinationSectionView.swift:250-261`）；
7. `TextHighlightsView.draw` / `Selection` 在主线程直接调 FPDFText；
8. `Document.searchResults/selections` 无锁跨线程读写；
9. `TextPage.isSearchCancelled` 置 true 后无重置路径；
10. preview/thumbnail key 不编码渲染参数，已有历史污染风险；
11. `Document.close()` 不清渲染缓存，与 `docs/performance/d-state-resource-separation-design.md` 的规划不一致；
12. annotation/OCG 开关不触发页面位图缓存失效。

---

# 第二部分：当前 Arc-Rust 架构

## 8. 窗口到 PdfView / PageView 的层级

**【源码】** 链路：

```text
arc-pdf-app/src/main.rs:58-63  open_pdf_window()
└─ cx.open_window → PdfWindow::new
   └─ crates/arc-pdf-ui/src/pdf_window.rs:341-345
      ├─ PdfiumActor::spawn
      ├─ NavigationPanelState::new
      └─ PdfView::new
```

**【源码】** `PdfWindow::render` 是 flex 分栏：左侧 NavigationPanel、中间 `Entity<PdfView>` + toolbar/overlay、右侧 Inspector。`PdfView` 内部持有 `pages: HashMap<usize, Entity<PageView>>`（`crates/arc-pdf-view/src/pdf_view.rs:104`）。

**【推断】** 与 Swift 的 NSView/CALayer 多层不同，Rust 用 GPUI 的 `canvas` 在一个绘制闭包里合成所有层。

## 9. Rust 的 preview + tile 绘制链路

**【源码】** `PdfView::update_viewport`：

1. `last_dispatch == (viewport, zoom)` 时合并重复更新（`pdf_view.rs:963-968`）；
2. `wanted = visible_pages(...)`，上下各 0.8 屏预取带；
3. **本轮新增**：当前页优先、按页中心到视口中心距离排序（`pdf_view.rs:999`）；
4. preview：参数化 key + WebP 压缩缓存 + `background_executor` 解码/编码 + `PdfiumGate` 渲染；
5. tile：`PageView::request_tiles`（`page_view.rs:478`）→ `ScaleBucket::from_scale(zoom * device_scale)` → 逻辑 128pt TileGrid → wanted/sort/cancel → batch 或单 tile；
6. 缓存保护/trim：`pdf_view.rs:1208-1213`；
7. `update_visibility` + `publish_viewport` 更新 guard；
8. annotation layers + 150ms 延迟回收。

**【源码】** `paint_state`（`pdf_view.rs:1297-1394`）与 canvas（`:1634-1725`）的叠加顺序：

```text
previews（低清整页底图）
tiles（高清覆盖；paint_bucket 可为 stale fallback）
selections（Multiply tint）
annotations（AP raster / Multiply）
vectors + draft（paint_path）
```

**【源码】** 当前 bucket 不完整时，`paint_bucket = fallback_buckets.get(index).unwrap_or(bucket)`（`pdf_view.rs:1319`），整页统一使用完整旧 bucket，避免新旧分辨率交错拼缝。

## 10. Rust 缓存分层

| 缓存 | key | 容量/预算 | 失效 |
|---|---|---|---|
| `PreviewCache` | `PreviewKey{doc,page,bucket,flags,generation}` | WebP 1 GB，LRU；memory pressure 减半 | `retain_generation`、`remove_page`、generation 变化 |
| `TileCache`（本轮） | `RenderKey(doc,page,col,row,bucket,gen,flags)` | `needed + clamp(needed/2, 8MiB, 64MiB)`，protected LRU | trim victims、`remove_tile`、`drop_tiles`、generation |
| annotation layers | `(page,index)+scale bucket` | 无预算 HashMap | generation 变化全清 |
| navigation thumbnails | `role=Thumbnail+page+bucket+gen` | 每页一个槽，无预算 | 回调 generation 比对 |

**【源码】** `TileCache` 是共享记账（`page_view.rs:60`），实际像素仍在各 `PageView.tiles`；页面离开预取带后 `drop_tiles()` 同步清账（`pdf_view.rs:1269-1274`）。**【推断】** 它是 PdfView 单窗口内跨页共享，不是进程级跨窗口缓存。

## 11. Rust 线程与取消

**【源码】** 四个执行域：

1. **GPUI 主线程**：实体、缓存、canvas 合成、所有异步结果回写；
2. **PdfiumActor**：每窗口一条专用线程，持有 `!Send DocumentEditor`；
3. **PdfiumGate**：进程级单例 `Mutex+Condvar` + 容量 64 的 `PriorityRenderQueue`，一次仅一个 permit；
4. **background_executor**：WebP 编解码、定时器。

**【源码】** 优先级：`Thumbnail < Prefetch < Preview < VisibleTile`；queue 按 RenderKey 去重，满时驱逐低优先级。

**【源码】** 四层取消/去重：

- `last_dispatch` 合并；
- wanted 排序与 `cancel_unwanted` / `cancel_batch`（`page_view.rs:410-450`）；
- `tile_request_seq` 防迟到结果覆盖；
- `RenderGuard` 的 generation/region checkpoint + Gate cancel。

**【推断】** Rust 没有抢占式取消：已进入 Gate 的整页 batch 会跑完，但结果会被 seq/guard 丢弃。

## 12. 本轮 Rust 改造落点

| 改动 | 关键落点 |
|---|---|
| 共享瓦片字节预算 LRU | `crates/arc-pdf-render/src/cache.rs:56-89`；`crates/arc-pdf-view/src/page_view.rs:60`；`pdf_view.rs:1208-1227` |
| stale bucket 完整回退 | `page_view.rs:367-408`；`pdf_view.rs:1183-1191,1319` |
| wanted 排序与取消 | `pdf_view.rs:999`；`page_view.rs:410-450,478` |
| 同页整页渲染后切片 | `page_view.rs:22,152,534`；`arc-pdf-render/src/viewport.rs:157` |
| 测试语义调整 | `arc-pdf-render/src/lib.rs:119` 显式调用 `trim_to_budget` |

**【结论】** 本轮补齐的核心能力是：**预算可控、缩放不闪、无效请求不启动/不回填、复杂页少解码**。

---

# 第三部分：架构对比

## 13. 核心差异表

| 维度 | Arc-macOS | 当前 Arc-Rust | 判断 |
|---|---|---|---|
| UI 层级 | `PDFView(NSScrollView) → PDFClipView → DocumentView → PageView`，每页多个 NSView/CALayer | `PdfWindow → PdfView → Entity<PageView>`，单 GPUI canvas 合成 | Swift 层级细、扩展性强但复杂；Rust 简单、可控 |
| 瓦片引擎 | `CATiledLayer`，32 级 LOD，系统管理超格 | 显式 `ScaleBucket`（1/4 倍频程）+ `TileGrid`（128pt）+ 逻辑瓦片 | Rust 更显式、可测试；Swift 借系统 LOD 更成熟 |
| 瓦片大小 | 逻辑 128pt，超格 512×backing | 128pt，无系统超格概念 | 不直接照搬 512/backing |
| preview key | `"\(page.index)"`，page-only | doc+page+bucket+flags+generation | Rust 明显更正确 |
| preview 容量 | 256 MB WebP，FIFO/LRU 混合 | 1 GB WebP，LRU + memory pressure | Rust 预算更大，但需观察实际内存 |
| tile key | `index-col-row`，**不含 scale** | `doc+page+col+row+bucket+gen+flags` | Rust 避免缩放覆盖污染 |
| tile 容量 | 每 PageView 256 MB raw CGImage | 共享记账，动态 `needed+spare` LRU | Rust 本轮已补上历史缺口 |
| 瓦片失效 | 脏区逐格预渲 + 一次性 `setNeedsDisplay` | generation 变化整页失效；wanted 替换 + cancel | Swift 有精细脏区；Rust 失效更粗但调度更显式 |
| 缩放降级 | 旧 scale 先 blit，异步重渲 | 旧 bucket 完整页整页回退，新 bucket 完整后切换 | Rust 避免混 bucket 拼缝；Swift 是逐格混合 |
| 可见性 | 可见 + 上下 0.8 屏；延迟 0.15s 卸载 | 可见 + 上下 0.8 屏；延迟 150ms 回收 | 设计一致 |
| 预取方向 | 对称预取，无方向感知 | 对称预取，无方向感知 | 共同缺口；Folio-Flow 有方向预取 |
| PDFium 线程纪律 | 进程唯一 serial `pdfiumQueue`，DEBUG precondition | 每窗口 actor + 进程 Gate，单 permit + guard checkpoint | 两者都正确；Rust 优先级/取消更显式 |
| 主线程/队列互等 | 存在 `main.sync` + `performSync` 风险闭环 | 无反向 `main.sync`，结果一律异步回 UI | Rust 更稳 |
| 批注渲染 | 每批注一个 CALayer，AP/矢量分层，按可见区刷新 | AP raster/vector layer HashMap，generation 全清 | Swift 局部性好；Rust 无预算且失效粗 |
| 统一缓存门面 | `FPDFRenderCache` 三模式 | PreviewCache / TileCache / thumbnail 各自为政 | Swift 结构上更统一，但实现有竞态 |
| 脏区更新 | 有 | 无 | Rust 明确缺口 |
| 稳定身份重映射 | 无成熟实现 | 无，generation 变化全清 | 共同缺口 |
| 可观测性 | 文档多，但大量过期 | 有 `[Render][Cache]` 日志，测试覆盖缓存语义 | 两边都需运行时测量 |

## 14. Arc-macOS 值得继续借鉴的点

### 14.1 局部脏区的“预渲后原子换装”

**【源码】** `PageView.swift:590-626` 的流程非常适合迁移到 Rust：

1. 计算脏区覆盖的瓦片 key；
2. 在 PDFium 队列上按各瓦片存储的原 bucket 重新渲染进缓存；
3. 全部完成后一次性通知 UI 重画。

**【推断】** 对 Arc-Rust 的收益：编辑一个对象时不必让整页 preview + 所有可见 tile 一起失效，可显著减少批注移动/文本编辑后的闪白和重复渲染。实现时需要把当前 `ContentGeneration` 全清拆成“按区域 + generation”的细粒度失效。

### 14.2 统一缓存视角

**【源码】** Swift 用 `FPDFRenderCache` 统一 preview/thumbnail/tile 三种模式，虽然实现有竞态，但抽象方向正确。

**【推断】** Rust 当前 preview、tile、annotation、thumbnail 四套预算/生命周期不同，难以回答“整个窗口到底占了多少内存”。可在现有 `TileCache` 基础上扩展为统一的 `RenderCacheRegistry`，但不应引入 Swift 的裸 `Int` 记账竞态。

### 14.3 页面 identity 与资源卸载保护

**【源码】** Swift 的 `Page.unloadIfNeeded` 有 lease/dirty 保护，滚出可见页先 `renderPreviewIfDirty` 再卸载。

**【推断】** Rust 目前 `drop_tiles()` 随 PageView 回收直接释放；如果编辑会话、批注拖动或页面转场依赖旧像素，可借鉴 lease 思路，延迟到安全点释放。

## 15. 不应迁移到 Arc-Rust 的点

1. **page-only preview key**：Swift 已知缺陷，Rust 的参数化 key 更正确。
2. **tile key 不含 scale**：与 32 级 LOD 组合导致缩放抖动；Rust 的 bucket 化 key 更好。
3. **`DispatchQueue.main.sync` 可见性检查**：与 `performSync` 构成死锁闭环；Rust 的 `RenderGuard` 快照是更安全的替代。
4. **`CATiledLayer` 具体常量**：绑定 AppKit/CoreAnimation；GPUI 应继续用显式 TileGrid/ScaleBucket。
5. **过期的文档结论**：`docs/pdfium/chromium-pdf-viewer-analysis.md` 和 `docs/performance/page-resource-lifecycle-and-undo-redesign.md` 关于“无可见性卸载”“缓存无上限/1GB”的描述已与源码脱节。

## 16. Arc-Rust 当前相对 Arc-macOS 的缺口

**【源码 + 推断】**

1. 没有局部 dirty-rect 失效，编辑后整页重来；
2. 没有跨 preview/tile/annotation/thumbnail 的统一内存预算；
3. annotation layers 无容量、无 LRU；
4. navigation thumbnails 无预算，结构变化后可能残留旧像素；
5. 没有编辑/重排后的稳定身份缓存重映射；
6. 没有方向感知预取与打开文档时的首屏抢跑；
7. 没有 GPU 上传后释放 CPU 副本的机制；
8. `set_document()` 不清 preview/tile 缓存，仅清 `fallback_buckets`，同窗口换文档的隔离依赖 generation 推进，需进一步确认。

---

## 17. 最终判断

**【结论】** Arc-macOS 的优势是“成熟的 AppKit 分层 + 系统 CATiledLayer + 精细脏区更新”；Arc-Rust 的优势是“显式调度 + 参数化缓存键 + 无反向主线程同步 + 刚补上的预算/LRU/回退协议”。两者不是简单的新旧替代关系。

如果目标是让 Arc-Rust 在渲染体验和内存稳定性上继续逼近 Arc-macOS，建议优先级：

1. **P0**：实现局部脏区失效与预渲换装；
2. **P0**：把 annotation/thumbnail 纳入统一预算或至少独立上限；
3. **P1**：引入稳定页身份 rekey，避免结构变化后全清；
4. **P1**：方向感知 tile 预取，但必须受预算与 Gate 优先级约束；
5. **P2**：运行时测量 CPU/GPU 纹理、命中率、batch 收益，再决定是否调 tile 大小或阈值。

---

## 18. 源码索引

### Arc-macOS / ArcPDFKit

| 主题 | 路径与行号 |
|---|---|
| dev pod 指向 | `/Users/danielhu/Projects/Arc-macOS/Podfile:10` |
| AppDelegate 建窗 | `/Users/danielhu/Projects/Arc-macOS/Quill/AppDelegate/AppDelegate.swift:161,179` |
| WindowController | `/Users/danielhu/Projects/Arc-macOS/Quill/Controllers/PDFWindowController.swift:13` |
| Split/Tab/VC | `PDFWorkspaceSplitViewController.swift:23`；`PDFTabBarController.swift:42`；`PDFViewController.swift:51,196-198` |
| PDFView 初始化 | `/Users/danielhu/Projects/Arc-macOS/Quill/PDFKit/View/PDFView.swift:13,161-193` |
| PDFTiledLayer | `/Users/danielhu/Projects/Arc-macOS/Quill/PDFKit/View/PDFTiledLayer.swift:10-24` |
| PageView 缓存字段 | `/Users/danielhu/Projects/Arc-macOS/Quill/PDFKit/View/PageView.swift:72-87` |
| preview 路径 | `PageView.swift:211-308` |
| layer 装配 | `PageView.swift:356-387` |
| tile draw | `PageView.swift:879-989` |
| dirty rect 失效 | `PageView.swift:565-626` |
| main.sync 风险 | `PageView.swift:1024-1067` |
| 可见页与预取 | `DocumentView.swift:47-49,252-328` |
| 渲染缓存容器 | `/Users/danielhu/Projects/ArcPDFKit/Classes/Render/FPDFRenderCache.swift:9-161` |
| pdfiumQueue / decompressQueue | `/Users/danielhu/Projects/ArcPDFKit/Classes/PDFium/Document.swift:139-151,180-185` |
| perform / performSync | `Document.swift:258-277` |
| previewCache | `/Users/danielhu/Projects/Arc-macOS/Quill/Extensions/Document+.swift:38-51` |

### Arc-Rust

| 主题 | 路径与行号 |
|---|---|
| 窗口创建 | `crates/arc-pdf-app/src/main.rs:58-63`；`crates/arc-pdf-ui/src/pdf_window.rs:341-345` |
| PdfView 字段 | `crates/arc-pdf-view/src/pdf_view.rs:104,121-128` |
| wanted 排序 | `crates/arc-pdf-view/src/pdf_view.rs:999` |
| cache trim | `crates/arc-pdf-view/src/pdf_view.rs:1208-1227` |
| paint bucket | `crates/arc-pdf-view/src/pdf_view.rs:1319` |
| canvas 合成 | `crates/arc-pdf-view/src/pdf_view.rs:1634-1725` |
| TileCache | `crates/arc-pdf-view/src/page_view.rs:60` |
| 瓦片请求 | `crates/arc-pdf-view/src/page_view.rs:478` |
| 批次取消 | `crates/arc-pdf-view/src/page_view.rs:410-450` |
| 整页切片 | `crates/arc-pdf-view/src/page_view.rs:152,534` |
| TileBatch key | `crates/arc-pdf-render/src/viewport.rs:157` |
| RenderCache 扩展 | `crates/arc-pdf-render/src/cache.rs:56-89` |
| PdfiumGate | `crates/arc-pdf-runtime/src/pdfium_gate.rs:24-112` |
| RenderGuard | `crates/arc-pdf-runtime/src/actor/guard.rs:47-210` |
