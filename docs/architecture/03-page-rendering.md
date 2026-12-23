# 03 · 页面渲染

> 从 PDFium 光栅化原语到 egui/wgpu 纹理与叠加层的完整链路。路径相对于仓库根目录。

## 1. 渲染总览

```mermaid
flowchart TD
  subgraph UI["ReaderState::draw（canvas.rs:1149）"]
    LAY["scale_for(available)<br/>raster_scale = scale * ppp"]
    ENS["cache.ensure_page(...)<br/>needs_tiles?"]
    WHOLE["ensure_whole → actor.render_page"]
    TILE["ensure_tiles → actor.render_region"]
    DRAW["draw_page：painter.image(handle, rect)"]
    ANN["draw_annotations：PaintBatch<br/>批注 / 搜索 / 选区 / 矢量"]
    CB["paint_batch → BatchCallback::paint<br/>set_viewport(全屏) + NDC 顶点"]
  end
  subgraph W["worker.rs:39-69,845-886"]
    G["RenderGuard 校验 → PdfiumGate 排队"]
  end
  subgraph PDF["crates/pdfium/src/model/page.rs:88-214"]
    BM["FPDFBitmap_CreateEx(BGRA) + 白底"]
    M["FS_MATRIX(a=d=scale, e=-x*scale, f=-y*scale)"]
    R["FPDF_RenderPageBitmapWithMatrix<br/>FPDF_REVERSE_BYTE_ORDER"]
    RA["Raster { width,height,stride,pixels }<br/>BGRA→RGBA"]
  end
  TEX["raster_to_color_image → ctx.load_texture<br/>PageTextureCache { pages, clock }"]
  PRUNE["cache.prune：MAX_PAGE_TEXTURES=6<br/>MAX_TILE_TEXTURES=32"]

  LAY --> ENS --> WHOLE & TILE --> G --> BM --> M --> R --> RA --> TEX
  TEX --> DRAW --> ANN --> CB
  ENS --> PRUNE
```

---

## 2. PDFium 引擎层：区域光栅化

`crates/pdfium/src/model/page.rs`：

- `Page::render_page(scale, guard)`（`:75-79`）取 `doc.page_size(self.id)`，委托 `render_region(0, 0, width_pt, height_pt, scale, guard)`，若 `Ok(None)`（guard 拒绝）返回错误。
- `Page::render_region(x_pt, y_pt, width_pt, height_pt, scale, guard)`（`:88-214`）：
  1. **第一道 guard**（`:106-112`）：分配位图前 `if !guard() { return Ok(None); }`。
  2. **尺寸**（`:113-117`）：`width = (width_pt * scale).ceil()`，`height = (height_pt * scale).ceil()`；为 0 报 `empty render target`。
  3. **位图**（`:119-133`）：`pixels = vec![0u8; width * height * 4]`，`stride = width * 4`，`serial::with_pdfium(|| FPDFBitmap_CreateEx(..., FPDFBitmap_BGRA, ...))`，RAII `BitmapGuard`（`pdfium/src/lib.rs:128-133`）。
  4. **白底**（`:135-149`）：`FPDFBitmap_FillRect(..., 0xFFFF_FFFF)`。
  5. **矩阵与裁剪**（`:150-163`）：
     ```rust
     FS_MATRIX { a: scale, b: 0.0, c: 0.0, d: scale,
                 e: -x_pt * scale, f: -y_pt * scale }
     FS_RECTF { left: 0.0, top: 0.0, right: width as f32, bottom: height as f32 }
     ```
  6. **第二道 guard**（`:164-174`）：FPDF 调用前最后检查。
  7. **渲染**（`:186-194`）：`FPDF_RenderPageBitmapWithMatrix(bitmap, page, &matrix, &clip, FPDF_REVERSE_BYTE_ORDER)`。
  8. **通道转换**（`:195-213`）：`pixels.as_chunks_mut::<4>()` 交换 0/2 字节（BGRA→RGBA），返回 `Raster`（`pdfium/src/lib.rs:121-126`）。

`Document::render_page` / `render_region`（`model/document.rs:96-122`）加载 `FPDF_PAGE` 后委托给 `Page`；`Page::load` 与 `Drop` 在 `page.rs:37-48,355-358`。

---

## 3. 调度策略：`RenderKey` / `RenderGuard` / `PdfiumGate`

### 3.1 已实现的策略层

`crates/render/src/viewport.rs`：

- `ScaleBucket(pub i16)`（`:58-76`）：四分之一八度量化，`from_scale(scale) = (scale.log2() * 4.0).round()`，避免连续缩放每帧失效全部瓦片。
- `RenderKey { document, page, role, tile, bucket, generation, flags }`（`:98-146`），`RenderRole::{Preview, Tile, Thumbnail, Annotation}`，`RenderFlags { annotations, forms, night }`。
- `Priority`（`:148-161`，值越大越优先）：`Thumbnail < Prefetch < Preview < VisibleTile`。
- `Viewport::prefetch()`（`:18-26`）仅纵向扩展 ±0.8×可见高度；`TileGrid::visible_tiles`（`:179-203`）按 128pt 网格枚举可见瓦片。
- `RenderScheduler`（`scheduler.rs:15-58`）负责 in-flight 去重与 `cancel_generation`；`PriorityRenderQueue`（`:97-224`）是容量 64、按 `(priority, seq)` 排序的有界 BinaryHeap，满队列淘汰最低优先级项。

`crates/worker/src/actor/guard.rs`：

```rust
pub enum RenderScope { VisibleTile, TilePrefetch, VisiblePreview, PrefetchPreview, Thumbnail } // :22-28
pub struct RenderGuard {
    valid: Arc<AtomicBool>,
    version: Arc<AtomicU64>,
    identity: Arc<RenderIdentity>,   // key + priority + scope + tile_rect
    region: Arc<Mutex<RegionState>>, // visible + prefetch + page_rect + has_viewport
}                                    // :47-52
```

- `can_render(current)`（`:171-173`）：`valid() && generation() == current`。
- `can_render_in_region(current)`（`:178-201`）：再结合 `publish_viewport` 发布的可见/预取区域与 `tile_rect` 相交性做取消；`Thumbnail` 直接放行。
- `with_generation(valid, generation)`（`:127-131`）：兼容构造函数，写入代次但使用占位 key / `Priority::Thumbnail` / `RenderScope::Thumbnail`。

`worker.rs:39-69` 的 `with_pdfium_slot` 先检查 `guard.valid()`、向 `PdfiumGate` 提交 key，再 `ticket.enter()` 等待单 permit；RAII `GatePermit::drop` 释放下一个。

### 3.2 当前 egui 路径的实际接线（重要）

`canvas.rs:1889-1892`（整页）、`canvas.rs:1964-1968`（瓦片）与 `navigation.rs:759-760`（缩略图）**全部使用 `RenderGuard::with_generation(true, ContentGeneration(content_generation))`**。因此：

- 经 `PdfiumGate` 时所有请求的 key 都是同一占位值（doc 0 / page 0 / Preview / bucket 0，仅 generation 不同），priority 恒为 `Thumbnail`；
- `publish_viewport` 未被 UI 调用，区域可见性取消未生效；
- `for_preview` / `for_tile` 只在 `guard.rs` 单测中使用；
- **当前实际生效的取消机制**：`guard.set(false)`（generation 失效时，`canvas.rs:1817-1829,1846-1854,1946-1951,2030-2032`）+ `ContentGeneration` 比对 + `worker.rs` 三处 `can_render_in_region` + `page.rs` 两处 FPDF 前 guard。

也就是说，`crates/render` 与 `PdfiumGate` 的优先级调度基础设施已就绪，但尚未在 egui 画布接线；这是后续性能优化的明确抓手。

---

## 4. Canvas：`PageTextureCache` 与瓦片

`crates/app/src/canvas.rs` 常量（`:20-26`）：

```rust
const MAX_PAGE_TEXTURES: usize = 6;     // 页纹理上限
const MAX_TILE_TEXTURES: usize = 32;    // 瓦片纹理上限
const MAX_WHOLE_PAGE_PX: f32 = 8192.0;  // 超过此像素边长触发瓦片化
const TILE_PX: f32 = 1024.0;            // 单瓦片目标像素
const PAGE_GAP_PT: f32 = 14.0;
const MIN_SCALE: f32 = 0.1; const MAX_SCALE: f32 = 8.0;
```

`ReaderState::draw` 中（`:1204-1210`）：`scale = scale_for(available)`（FitWidth / FitPage / Absolute），`raster_scale = scale * ui.ctx().pixels_per_point()`（按物理像素光栅，避免 Retina 模糊），`update_scale` 在 scale 或 raster_scale 变化 >0.005 时 `invalidate_generation()`。

缓存结构（`:1754-1801`）：

```rust
struct PendingWhole { receiver: oneshot::Receiver<Result<Raster, ActorError>>, guard: RenderGuard }
struct PendingTile  { receiver: oneshot::Receiver<Result<Option<Raster>, ActorError>>, guard: RenderGuard }
struct TileTexture  { handle: Option<TextureHandle>, pending: Option<PendingTile>,
                      scale: f32, generation: u64, last_used: u64 }
struct PageEntry    { handle: Option<TextureHandle>, pending: Option<PendingWhole>,
                      tiles: HashMap<(u32,u32), TileTexture>,
                      tiled: bool, scale: f32, generation: u64, last_used: u64 }
struct PageTextureCache { pages: HashMap<usize, PageEntry>, clock: u64,
                          extracted_images: Vec<TextureHandle> }
```

流程：

- `ensure_page`（`:1831-1865`）：`needs_tiles(page_size, raster_scale)` 决定整页或瓦片路径；scale/generation/tiled 变化时取消在途 `pending.guard.set(false)`。
- `ensure_whole`（`:1867-1920`）：无 handle 且无 pending 时 `actor.render_page(PageId(page), scale, guard)`；收到 `Raster` 后 `raster_to_color_image` → `ctx.load_texture("arc-pdf-page-{page}-{generation}", image, TextureOptions::LINEAR)`。
- `ensure_tiles`（`:1922-1995`）：`(cols, rows) = tile_grid(page_size, raster_scale)`，每瓦片 `tile_page_rect` → `actor.render_region(...)` → `ctx.load_texture("arc-pdf-tile-{page}-{col}-{row}-{generation}", ...)`。
- `prune`（`:1997-2042`）：保留 `visible ± 1` 页，按 `last_used` 裁剪整页至 6、瓦片至 32，淘汰前 `guard.set(false)`。
- `invalidate_generation`（`:1817-1829`）：取消全部在途请求并更新 entry.generation。

`raster_to_color_image`（`:2176-2195`）按 `stride` 逐行读取并交换 BGRA→RGBA；缩略图使用 `navigation.rs:1842-1857` 的 `raster_image`。

---

## 5. 坐标变换与叠加层（易错点）

页面坐标与屏幕坐标之间存在**两套原点**，务必区分：

| 函数 | 位置 | 输入坐标系 | 行为 |
|---|---|---|---|
| `screen_to_page_point` | `canvas.rs:2104-2109` | 屏幕 → 页面**左上原点** | `(point - page_rect.min) / scale` |
| `page_to_view` | `canvas.rs:2111-2116` | 页面**左下原点**（PDF 原生） | `min.y + (page_size.y - point.y) * scale`，**翻转 Y** |
| `page_view_rect` | `canvas.rs:2120-2128` | 页面**左上原点**（`TextSelection.rects`） | `min + origin * scale`，**不翻转 Y** |
| `quad_view_points` | `canvas.rs:2130-2141` | PDF 批注 quad（左下原点） | 逐点调 `page_to_view` |

各叠加层的数据来源与映射：

- **批注层**（`draw_annotations :1523-1621`）：`AnnotationSnapshot.quads` 与 `VectorGeometry` 经 `quad_view_points` / `page_to_view`；`highlight` 用 `batch.polygon(..., Multiply)`，`underline/strikeout/squiggly` 用 `markup_line` / `squiggly_line` + `batch.polyline`。
- **搜索高亮**（`:1623-1642`）：`TextSearchHit.rect` 为左下原点，用 `page_to_view`；颜色 `(255,220,80)`，聚焦 `(255,160,40)`。⚠️ 当前 `search_hits` 无赋值点。
- **选区高亮**（`:1644-1670`）：`TextSelection.rects` 为左上原点（`crates/pdfium/src/model/text_page.rs:220-225` 的 `selection_snapshot` 已翻转），用 `page_view_rect`；颜色 `(120,180,255)`。单测 `selection_rect_maps_top_left_to_screen_without_flipping_y`（`canvas.rs:2215-2233`）守此契约。

每页绘制顺序（`draw :1453-1483`）：`ensure_page` → `draw_page`（占位背景 + "Rendering…" + 整页/瓦片纹理）→ `draw_annotations` → `objects.paint`（Edit 模式）→ `paint_markup_draft` → `ui.add_space(PAGE_GAP_PT)`；循环后 `cache.prune` → `draw_fillsign_prompt` → `draw_form_editor` → `overlays.ui`（浮动菜单/右键菜单）。

---

## 6. GPU 叠加层：`paint.rs` 与 viewport 契约

`PaintBatch`（`paint.rs:73-171`）收集 `Quad` / `Polygon` / `Polyline`，`vertices(screen_size_points)` 按 `PaintBlendMode::{Alpha, Multiply}` 分组，顶点经 `to_ndc(point, screen_size_points)`（`:511-516`）把**全屏绝对屏幕点**映射到全屏 NDC：

```rust
[point.x / screen_size_points.x * 2.0 - 1.0,
 1.0 - point.y / screen_size_points.y * 2.0]
```

`BatchCallback::prepare`（`:353-394`）由 `screen_descriptor.size_in_pixels / pixels_per_point` 计算 `screen_size_points` 并上传顶点缓冲；`paint`（`:396-440`）**必须先重置 viewport 为全屏**：

```rust
// egui_wgpu 默认把 render-pass viewport 设为 info.viewport（即 callback 的 page_rect），
// 而顶点已按全屏 NDC 生成；若不重置，叠加层会被压进页面矩形并产生横向/纵向偏移。
render_pass.set_viewport(0.0, 0.0,
    info.screen_size_px[0] as f32, info.screen_size_px[1] as f32, 0.0, 1.0);
```

`info.clip_rect` 形成的 scissor 仍然把绘制裁剪在页面内。单测 `ndc_vertices_require_full_screen_viewport`（`:603-613`）守护该契约。`multiply_blend()`（`:485-499`）使用 `src = Dst, dst = Zero`，使高亮与纸张内容正片叠底而不遮挡文字。

`paint_batch(ui, id, rect, batch, target_format, tag)`（`:455-468`）以 `Id::unique(IdSalt::new(("arc-pdf-annotations", page, self.generation)))` 作为回调 ID，代次变化即换 ID 避免旧顶点缓存被复用。

---

## 7. 已知问题与优化方向

1. **优先级调度未接线**：把 `RenderGuard::with_generation` 替换为 `for_preview` / `for_tile` 并发布 `publish_viewport`，启用 `ScaleBucket` 与 `PriorityRenderQueue` 的可见瓦片优先、预取与满队列淘汰。
2. **渲染完成无显式重绘请求**：`ensure_whole` / `ensure_tiles` 在途分支未 `request_repaint_after`，当前依赖 `poll_*` 的 16ms 轮询唤醒。
3. **双重 BGRA 交换**：`page.rs:195-197` 已交换 BGRA→RGBA，`raster_to_color_image` 再按 BGRA 读取交换；语义一致但有冗余，可统一为同一约定。
4. **搜索高亮未接线**：`search_hits` 已具备绘制逻辑但无赋值点；接入 `NavigationState::poll` 的搜索结果即可生效。
5. **`RenderAnnotation` 未使用**：`message.rs:300-306` / `worker.rs:887-920` 已有单批注 AP 光栅化路径，当前批注层直接走矢量几何与 quad，可按需启用以显示复杂外观流。
