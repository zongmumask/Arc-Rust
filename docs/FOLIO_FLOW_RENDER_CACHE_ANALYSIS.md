# Folio-Flow 主工作区 PDF 视图渲染与缓存机制分析

> 文档日期：2026-12-10
>
> 性质：只读源码分析 + 可借鉴性评估。**不修改 Folio-Flow 源码，不修改 Arc-Rust 源码，不修改 PDFium。**
>
> 标注约定（全文严格区分）：
>
> - **【事实】**：在指定路径/行号可直接读到的源码内容。
> - **【推论】**：基于源码事实的架构判断，尚未通过运行时 profiling 或实机压测验证。
> - **【建议】**：面向其他阅读器/文档渲染项目的设计选择，不是 Folio-Flow 的现有实现。
> - **【未确认】**：本次只读分析无法确定，需要运行时测量或进一步确认。
>
> 分析基线：
>
> | 仓库 | 本地路径 | 用途 |
> |---|---|---|
> | Folio-Flow | `/Users/danielhu/Projects/Github/Folio-Flow` | 主工作区 PDF 视图的滚动/缩放渲染、瓦片、低清预览与缓存机制分析对象 |
>
> 路径约定：除特别说明，本文所有源码路径均相对 Folio-Flow 仓库根目录 `/Users/danielhu/Projects/Github/Folio-Flow`。
>
> 范围约定：**【事实/建议】** 本文只分析主工作区 PDF 视图的滚动与缩放，不考虑 Sidebar 缩略图列表、Organizer 视图及其预取；源码中主视图通过 `viewer.wanted(0..0)` 计算需求，Sidebar 页面由 `wanted_thumbnails(sidebar_pages)` 另行合并，后者不在本文范围内（`src/app/mod.rs:1151-1161`）。
>
> 一句话结论：**【推论】** 主工作区 PDF 视图本质上就是“低清 preview + 分辨率瓦片 + 多级缓存”的架构；但值得借鉴的不是某个缓存容器，而是把“视口需求清单、在途去重、按字节预算淘汰、旧分辨率视觉降级、稳定身份重映射”组合成闭环的整套协议；具体常量、单 worker 架构和无磁盘缓存策略应谨慎照搬。

---

## 0. 阅读指引

1. 第 1 章界定技术栈和分析边界。
2. 第 2–3 章给出渲染主链路与页面状态模型。
3. 第 4–5 章分别分析主视图瓦片与低清 preview/回退底图机制。
4. 第 6–8 章分析任务调度、失效、预取和持久化。
5. 第 9 章给出可借鉴性评估和适用边界。
6. 第 10–11 章集中列出未确认项与源码索引。

---

## 1. 技术栈与分析边界

**【事实】** Folio-Flow 是 Rust + Iced 0.14 + PDFium 的原生桌面 PDF 阅读器/页面编辑器。`Cargo.toml:1-8`、`README.md:168-170` 描述了其桌面应用属性。

**【事实】** `site/index.html` 是静态产品落地页；`src/web.rs:1-6` 只是把 PDF 链接交给系统浏览器打开的 OS 集成，不是页面渲染前端模块。

因此，本文不涉及也不存在以下机制：

- IndexedDB / localStorage / Service Worker
- HTTP 响应缓存
- React Query 或等价的前端请求缓存
- 浏览器 Canvas 瓦片渲染

**【事实】** 仓库中实际存在的缓存包括：

| 缓存 | 位置 | 性质 |
|---|---|---|
| `tiles: LruCache<TileKey, Tile>` | `src/ui/viewer/mod.rs:158-159` | CPU 侧解码后瓦片，按字节预算淘汰 |
| `thumbnails: LruCache<u32, image::Handle>` | `src/ui/viewer/mod.rs:164` | 主视图整页低清预览/回退底图（非 Sidebar 列表） |
| `texts: LruCache<u32, Arc<PageText>>` | `src/ui/viewer/mod.rs:167` | 文本层/链接/批注命中测试 |
| worker 解析页缓存 | `src/engine/worker/mod.rs:29-33, 751-766` | 最近 4 个 PDFium 页句柄 |
| `Wanted.received` / `Session.sent` | `src/engine/mod.rs:258-268`、`src/engine/worker/render.rs:24-49` | 在途瓦片去重与水位协议 |
| Iced/wgpu 图像缓存 | `vendor/iced-window-host/iced_wgpu/src/image/cache.rs:12-40` | 框架自带纹理图集和栅格缓存 |

**【事实】** 页面瓦片和缩略图没有磁盘持久化。`src/reading.rs` 只持久化阅读位置；对该文件检索 `thumbnail|tile|TileKey` 无匹配。

---

## 2. 总体渲染链路

### 2.1 主链路

```text
视口/滚动/缩放/布局消息
  → App::sync()
  → Viewer::wanted(0..0)（主视图；Sidebar 请求不在本文范围）
  → 与 last_wanted 比较，仅变化时 Engine::want(doc_id, wanted)
  → PDFium worker 从 Mutex<Queue> + Condvar 取最高优先级任务
  → Task::Tiles / Task::Thumbnail / Task::Text
  → mpsc::Sender<Event> 回传 UI
  → engine_event() 按 doc.id 过滤陈旧事件
  → Viewer::insert_tile / insert_thumbnail / insert_text
  → LruCache 写入与淘汰
  → Widget::draw() 直接 peek() 缓存绘制
```

关键依据：

- `src/engine/mod.rs:1-8`：单 worker 拥有 PDFium；UI 只发布需求并接收事件；每次视口变化整体替换 Wanted。
- `src/ui/viewer/cache.rs:80-278`：计算当前缺失资源。
- `src/app/document.rs:1072-1087`：只在 Wanted 变化时提交。
- `src/engine/worker/mod.rs:586-749`：worker 任务调度。
- `src/app/events.rs:264-295`：按当前文档 id 接收或丢弃事件。
- `src/ui/viewer/widget.rs:715-880`：从缓存读取并绘制。

### 2.2 两个执行域

**【事实】** UI 线程不直接调用 PDFium。PDFium 由独立 `"pdf-engine"` worker 持有；worker 侧通过 `EXCLUSIVE` 互斥保证 PDFium 调用串行：`src/engine/worker/mod.rs:61-72, 711`。

**【推论】** 这种设计让 PDFium 的线程约束被隔离到一个 actor 中，UI 不会被渲染阻塞；代价是渲染吞吐受单 worker 限制，长任务不能抢占。

---

## 3. 页面渲染与预览策略

### 3.1 视口虚拟化

**【事实】** `src/ui/viewer/mod.rs:1-7` 明确说明：只有与视口相交的页面会被布局、绘制或渲染，成本与文档长度无关。

**【事实】** `Viewer::wanted()` 以 `scroll_y`、`viewport.height` 和 `visible_pages()` 计算可见范围，再为每页求瓦片行列：`src/ui/viewer/cache.rs:93-153`。

### 3.2 Wanted 优先级

**【事实】** 可见瓦片按以下键排序：`src/ui/viewer/cache.rs:99-112`：

1. 页面中心到视口中心的行距离；
2. 是否为当前 `reading_page`；
3. 页码；
4. 纵坐标到视口中心的距离；
5. row、col。

源码注释说明目标是“一次完成一页”，让页面尽早进入 complete 状态，而不是让多个页面都只完成一半。

**【推论】** 这会改善连续阅读时的主观流畅度，因为用户先得到一整页，而不是若干页的零散瓦片。

### 3.3 渐进降级绘制

**【事实】** `Widget::draw()` 的绘制顺序是：`src/ui/viewer/widget.rs:803-880`

1. 当前 scale 的所有可见瓦片齐全：逐块绘制高清瓦片。
2. 未齐全：先绘制整页缩略图占位。
3. 再叠加旧 scale 的回退瓦片。
4. 都没有则显示白底。

**【事实】** 源码明确避免将新旧分辨率瓦片交错绘制；若存在缩略图，则只在旧 scale 完整覆盖时才叠加旧瓦片，否则会出现清晰/模糊拼缝：`src/ui/viewer/layout.rs:1156-1165`。

**【推论】** 这套降级顺序是 Folio-Flow 最值得借鉴的视觉策略：缓存未命中时不是显示空洞，而是以较低质量维持版面连续性。

### 3.4 直接回答：这是 preview + 瓦片 + 缓存架构吗？

**【结论】是。** 若只看主工作区 PDF 视图的滚动与缩放，Folio-Flow 确实是“**低清 preview + 分辨率瓦片 + 多级缓存**”架构；更精确地说：

```text
低清整页 preview（thumbnail）
  → 当前 scale 的 510px 瓦片
  → 旧 scale 瓦片作为缩放期回退
  → Wanted / LRU / sent-received / doc.id 组成缓存与调度层
```

**【事实】** 仓库中没有独立的“preview”组件或 preview 缓存类型。主视图的预览效果由以下三者承担：

- 整页 `thumbnail`：在主视图中作为瓦片尚未到齐时的低清占位，以及跳转落点页的底图；`src/ui/viewer/cache.rs:266-275`、`src/ui/viewer/widget.rs:845-850`
- 旧 scale 瓦片：缩放过程中的 stale fallback；`src/ui/viewer/layout.rs:1096-1168`、`src/ui/viewer/widget.rs:852-879`
- `PageSnapshot`：编辑/旋转动画期间冻结 thumbnail 与瓦片集合；`src/ui/viewer/mod.rs:106-112`、`src/ui/viewer/cache.rs:441-487`、`src/ui/viewer/widget.rs:884-944`

**【推论】** 这里的“preview”不是独立模块，而是**低清整页底图 + 旧分辨率瓦片**构成的视觉降级链路；它与瓦片缓存、在途去重、预算淘汰共同组成完整架构。Sidebar 与 Organizer 也使用同一份 `thumbnails` 缓存，但本文不分析那部分用途。

---

## 4. 瓦片机制

### 4.1 瓦片 key

**【事实】** `TileKey` 由页号、scale 的 `f32` 位模式、列号和行号组成：`src/engine/mod.rs:65-78`。

```rust
pub struct TileKey {
    pub page: u32,
    pub scale: u32,
    pub col: u16,
    pub row: u16,
}
```

**【事实】** scale 是每 point 的设备像素数；`f32::to_bits()` 使其可哈希：`src/engine/mod.rs:68, 74-78`。

### 4.2 瓦片尺寸

**【事实】** `TILE = 510` 设备像素：`src/engine/mod.rs:32-39`。

注释给出三个原因：

1. 渲染器把图像打包进 2048² 纹理，带 1px padding 后 16 块 510 恰好填满；
2. 512 只能放 9 块；
3. 510×510 RGBA 略小于 1 MiB，低于同步纹理上传阈值，到达当帧即可显示。

**【推论】** 瓦片尺寸应同时考虑纹理图集、单块内存和 GPU 上传延迟。510 是 Iced/wgpu 特定参数，不应作为通用常量照搬。

### 4.3 请求范围与越界处理

**【事实】** `tile_range()` 将视口与页面像素范围求交，并把像素坐标转成瓦片行列：`src/ui/viewer/cache.rs:34-66`。

**【事实】** worker 侧对 `x >= width || y >= height` 的瓦片直接跳过，不渲染、不回传：`src/engine/worker/render.rs:39-49`。

### 4.4 两条渲染路径

**【事实】** `Session::tiles()` 有两条路径：

| 条件 | 路径 | 依据 |
|---|---|---|
| 单块且不需要缩略图 | 直接渲染该 Region | `src/engine/worker/render.rs:61-88` |
| 多块，或需要同页缩略图 | 一次整页渲染，再内存切片 | `src/engine/worker/render.rs:90-135` |

**【事实】** 多瓦片整页渲染的注释说明，这是为了避免对 50+ MP 扫描 JPEG 每块重复解码：`src/engine/worker/render.rs:90-92`。

**【事实】** 同页同 scale 的请求会被合批；若页面像素不超过 800 万，则合并同页瓦片并 piggyback 同页缩略图：`src/engine/worker/mod.rs:625-649`。

**【推论】** “先算合批收益，再决定整页渲染还是逐块直渲”是比固定策略更稳健的设计。

### 4.5 按字节预算的 LRU

**【事实】** 瓦片缓存预算为：

```text
tile_budget = needed + fallback_bytes + clamp(needed / 2, 8 MiB, 64 MiB)
```

依据：`src/ui/viewer/cache.rs:306-315`。

**【事实】** `insert_tile()` 写入新瓦片后调用 `trim_tiles()`，不断 `pop_lru()` 直到低于预算：`src/ui/viewer/cache.rs:342-365`。

**【事实】** 源码注释明确指出：预算不能低于当前仍需要的字节，否则刚淘汰的瓦片会立刻被重新渲染，并挤掉另一块瓦片。

**【推论】** 这是比“最多 N 块”更可靠的缓存控制方式，尤其适用于不同缩放级别下瓦片实际内存差异很大的场景。

### 4.6 stale scale 回退

**【事实】** 缩放或 DPI 变化时，旧 scale 会记录到 `stale_scales`，最多 4 个：`src/ui/viewer/mod.rs:54`、`src/ui/viewer/layout.rs:1096-1127`。

**【事实】** 当前视图未完整时，仍可见的旧瓦片字节数计入 `fallback_bytes`，避免被 LRU 淘汰：`src/ui/viewer/cache.rs:232-255`。

**【事实】** 当前视图完整后，清空 stale scales、fallback bytes 并执行裁剪：`src/ui/viewer/cache.rs:232-235`。

**【推论】** 该机制把“缓存容量管理”和“过渡期视觉稳定性”绑定起来，避免纯 LRU 在无感知情况下淘汰正在用于回退的资源。

---

## 5. 主视图内的低清预览（thumbnail）机制

**【范围说明】** 本章只讨论 `thumbnail` 在主 PDF 工作区中作为“瓦片未到齐时的低清底图/回退图”的作用，不讨论 Sidebar 列表或 Organizer 网格。

### 5.1 生成

**【事实】** 独立缩略图按 `THUMBNAIL_WIDTH = 640` 设备像素宽渲染，高度上限为 `640 * 8`：`src/engine/mod.rs:41-42`、`src/engine/worker/render.rs:137-155`。

**【事实】** 若同页整页瓦片渲染已经发生，缩略图可由整页 bitmap 通过 box filter 降采样得到：`src/engine/worker/render.rs:108-118, 246-293`。

**【事实】** 单独渲染缩略图时，worker 优先复用最近解析页缓存；未命中时渲染但不保留页句柄：`src/engine/worker/render.rs:156-168`。

**【推论】** 对主视图而言，thumbnail 有两个生成来源：独立小尺寸渲染，以及整页瓦片渲染的降采样副产物。后者节省重复解码成本，但依赖合适的合批时机。

### 5.2 主视图请求范围

**【事实】** 主视图通过 `viewer.wanted(0..0)` 计算需求：`src/app/mod.rs:1151-1153`。在该调用下，thumbnail 请求只来自：`src/ui/viewer/cache.rs:266-275`

- 当前可见页；
- 跳转落点所在整行页面。

**【事实】** Sidebar 页面由 `wanted_thumbnails(sidebar_pages)` 另行计算后再合并进同一个 `Wanted`：`src/app/mod.rs:1153-1159`。这条路径不在本文范围内。

### 5.3 容量策略

**【事实】** 在 `wanted(0..0)` 主视图路径中，容量目标为 `0 + THUMBNAIL_SPARE = 12`；只有当前容量小于该值才 `resize`，且不会在同一帧内缩小：`src/ui/viewer/cache.rs:258-264`、`src/ui/viewer/mod.rs:51-53`。

**【事实】** Sidebar/Organizer 请求会另行扩大同一份 LRU 容量：`src/app/mod.rs:1151-1159`、`src/app/document.rs:186-191`、`src/ui/viewer/cache.rs:291-295`；这些路径不在本文范围内。

**【推论】** 只扩容是为了避免同帧内后续请求互相淘汰。主视图单独使用时容量基线较小，若同一屏可见页多于 12，仍需关注可见预览之间互踢。

### 5.4 与主视图缓存的关系

**【事实】** `insert_thumbnail()` 写入 `thumbnails` LRU；绘制时 `Widget::draw()` 在当前 scale 瓦片未齐全时 `peek()` 该缓存并绘制整页占位：`src/ui/viewer/cache.rs:390-400`、`src/ui/viewer/widget.rs:845-850`。

**【推论】** 在主视图架构里，thumbnail 不是导航缩略图，而是低清 preview 层；它与瓦片缓存共同完成“先有画面、再提升清晰度”。

---

## 6. 任务调度、并发与在途去重

### 6.1 worker 优先级

**【事实】** `Session::serve()` 的优先级大致为：`src/engine/worker/mod.rs:586-749`

1. 关闭/替换文档检查；
2. 页复制；
3. 瓦片；
4. 文本层；
5. 复制/搜索/编辑/导入/导出等交互任务；
6. 独立缩略图；
7. 空闲 tidy 或等待。

**【推论】** 瓦片优先于文本和缩略图，符合“先把页面画出来”的阅读体验目标。

### 6.2 `received` / `sent` 协议

**【事实】** `Wanted.received` 表示 UI 在生成该清单时已接收的瓦片数：`src/engine/mod.rs:258-268`。

**【事实】** worker 用 `Session.sent: VecDeque<(TileKey, u64)>` 记录已发出但尚未确认接收的瓦片：`src/engine/worker/mod.rs:576-579`。

**【事实】** 渲染前执行：

- LCD 文本开关变化时清空 `sent`：`src/engine/worker/render.rs:18-22`；
- 弹出 `place <= received` 的旧条目：`src/engine/worker/render.rs:24-32`；
- 跳过仍在 `sent` 或本批 `pending` 的 key：`src/engine/worker/render.rs:39-49`。

**【推论】** 这是一套轻量“水位确认 + 在途去重 + 逻辑取消”协议。滚出视口的内容因为 Wanted 被整体替换而不再开始渲染；已发出的内容则靠 doc id 和接收过滤丢弃。

### 6.3 Wanted 变化去重

**【事实】** `App::sync()` 用 `last_wanted` 比较文档 id 和整个 Wanted 内容，只有变化时才调用 `engine.want()`：`src/app/document.rs:1072-1087`。

**【推论】** 这避免滚动停止后每帧重复下发相同请求。

### 6.4 文档版本隔离

**【事实】** `DocInfo.id` 每次加载/重建递增；Tile、Thumbnail、Text 事件都带 doc id：`src/engine/mod.rs:115-123, 182-196`。

**【事实】** UI 只接收 `Some(doc) == current` 的事件，其他事件被忽略：`src/app/events.rs:264-295`。

**【推论】** 这是处理异步渲染竞态的关键机制：旧文档的迟到结果不会污染新文档缓存。

### 6.5 取消能力

**【事实】** 没有针对单个瓦片的抢占式取消。取消通过整体替换 Wanted、清空队列和 doc id 过滤实现：`src/engine/mod.rs:6-8`、`src/engine/worker/mod.rs:608-611`。

**【推论】** 正在进行的一批渲染会跑完，但结果可能被丢弃。这对短瓦片任务可接受，对长任务则会浪费 CPU。

---

## 7. 失效、淘汰与持久化

| 触发 | 行为 | 依据 |
|---|---|---|
| 当前可见瓦片完整 | 清 stale、清 fallback、执行 LRU 裁剪 | `src/ui/viewer/cache.rs:232-235` |
| LCD 子像素字体偏好变化 | worker 清 `sent`；UI 清 tiles | `src/engine/worker/render.rs:18-22`、`src/ui/viewer/mod.rs:244-253` |
| 切换/关闭文档 | 清空 tiles、thumbnails、texts、stale、received 等主视图缓存 | `src/ui/viewer/mod.rs:255-315` |
| 缩放/DPI 变化 | 新 scale 产生新 key；旧 scale 进入 stale 列表 | `src/ui/viewer/layout.rs:1096-1127` |
| 编辑/旋转/重排 | 按源页身份重映射未失效缓存 | `src/ui/viewer/mod.rs:317-376` |
| 陈旧异步结果 | 按 doc id 丢弃 | `src/app/events.rs:264-295` |

**【事实】** 编辑后的重映射以源页身份为稳定键：遍历旧的 `PageOrder`，跳过 `invalidated`，要求新旧页尺寸差小于 0.5，才把缓存 key 从旧 slot 改成新 slot：`src/ui/viewer/mod.rs:317-343`。

**【推论】** 缓存绑定稳定文档身份而非展示位置，可避免编辑后全量重渲染。

**【事实】** 瓦片和缩略图不落盘；只有阅读位置写入 `reading.json`，且按规范化路径 + 文件长度 + mtime 识别：`src/reading.rs:6-33, 55-90`。

**【推论】** 不落盘简化了文件版本一致性，但冷启动必须重渲染。

---

## 8. 预取与首屏启动

### 8.1 打开时 Plan

**【事实】** `App::plan()` 用当前视口、布局、阅读位置构造一个临时 `Viewer`，在文档加载完成前计算首批 Wanted：`src/app/document.rs:142-196`。源码同时捕获侧栏参数，但本文只考虑其中主视图布局与可见瓦片/预览部分；侧栏缩略图请求不在范围内。

**【事实】** worker 在文档加载成功后立即执行 Plan，不等 UI 回环：`src/engine/mod.rs:270-273`。

**【推论】** 这缩短冷启动链路，把“等 UI 收到 Opened 再请求”改成“加载完成即开始渲染”。

### 8.2 方向预取

**【事实】** 普通阅读模式按最后一次滚动方向 `heading` 决定 ahead/behind：

- 前进：前方一屏，后方半屏；
- 后退：前方半屏，后方一屏。

依据：`src/ui/viewer/cache.rs:209-230`。

**【事实】** 演示模式预取前后各一张幻灯片，且按各自精确的 `Fit::Page` scale 渲染，避免翻页闪模糊：`src/ui/viewer/cache.rs:173-208`。

**【推论】** 预取策略与交互模式绑定，而不是一个固定半径，这是值得学习的设计。

### 8.3 首屏预算保护

**【事实】** `Event::Opened` 处理时先强制调用一次 `wanted(0..0)` 预热 `needed`，防止同批到达的预取瓦片撑爆 8 MiB 下限并淘汰首屏瓦片：`src/app/events.rs:110-115`。

**【推论】** 这是非常具体的工程细节，说明预算公式与实际事件批次顺序存在耦合；移植时不能只看公式本身。

---

## 9. 可借鉴性评估

### 9.1 高优先级借鉴

| 机制 | 判断 | 原因 |
|---|---|---|
| 每次状态变化重算完整 Wanted，整体替换 | 值得 | 滚出视口的工作不再启动，避免无效渲染 |
| `received` / `sent` 在途去重 | 值得 | 同时处理重复请求和逻辑取消 |
| 按字节预算 LRU | 值得 | 比按条目数淘汰更能适应不同分辨率 |
| 预算不低于当前所需 | 值得 | 避免抖动式重渲染 |
| stale scale + thumbnail 渐进降级 | 值得 | 缩放过程保持版面连续，避免白屏和拼缝 |
| 同页同 scale 合批与整页切片 | 值得 | 避免大图重复解码 |
| 文档版本 id 隔离异步结果 | 值得 | 防止旧渲染污染新文档 |
| 按稳定身份重映射缓存 | 值得 | 编辑/重排后保留未失效资源 |

### 9.2 中优先级借鉴

| 机制 | 判断 | 注意事项 |
|---|---|---|
| 打开时 Plan 抢跑 | 值得 | 需要能提前拿到页面尺寸和首屏布局参数 |
| 方向感知预取 | 值得 | ahead/behind 比例需按实际滚动速度调参 |
| 演示模式精确 scale 预取 | 条件适用 | 仅对分页/幻灯片式交互价值明显 |
| 低清 preview 作为瓦片底图 | 值得 | 只在主视图内维护，不需要 Sidebar 列表语义 |

### 9.3 不应直接照搬

| 机制 | 判断 | 原因 |
|---|---|---|
| `TILE = 510` | 不照搬 | 绑定 Iced/wgpu 纹理打包；其他渲染器需重新计算 |
| 单 PDFium worker | 不照搬 | 是 PDFium 非线程安全的约束结果；其他解码器可能可并行 |
| 完全不落盘 | 不照搬 | 适合版本一致性，但冷启动成本较高 |
| `f32::to_bits()` scale key | 谨慎 | 连续缩放可能产生大量近似 scale，造成缓存碎片 |
| 主视图预览缓存容量基线为 12 | 谨慎 | 可见页多时可能互踢；Sidebar 扩容路径不在本文范围 |
| 无抢占取消 | 谨慎 | 短瓦片可接受，长任务需额外取消点 |

### 9.4 对 Rust + GPUI 类项目的建议

**【建议】** 若目标是 Arc-Rust 这类 Rust + GPUI 项目，应保留 Folio-Flow 的**行为语义**，而不是翻译其具体类型：

1. 以视口需求清单驱动渲染，不让 worker 盲目消费历史任务。
2. 缓存 key 绑定稳定页身份与量化后的 scale 桶。
3. 用字节预算管理 decoded image cache。
4. 显式维护低清整页底图与高清瓦片之间的降级顺序。
5. 用 actor/queue 封装 PDFium 的线程纪律。
6. 用文档/版本 id 丢弃迟到事件。
7. 对主视图低清 preview 是否落盘单独决策：若落盘，key 必须包含文件身份、页号和渲染参数。

**【推论】** Folio-Flow 证明了一条可行路线：不必依赖 AppKit 的 `CATiledLayer` 等平台机制，也能在上层重建“低清先显、高清覆盖、缓存复用、预取与失效”的完整语义。

---

## 10. 风险与未确认项

- **【未确认】** 本次没有运行 Folio-Flow，也没有做帧时间、内存峰值或命中率 profiling。
- **【未确认】** Iced/wgpu 的纹理上传和图集淘汰行为来自框架源码与 Folio-Flow 注释，未通过 GPU 工具实测。
- **【未确认】** 连续缩放下 `f32::to_bits()` scale key 的实际碎片程度未测量；需结合真实交互采样。
- **【未确认】** 主视图低清 preview 缓存容量基线为 12，在可见页或跳转落点很多时的互踢情况未测量；Sidebar 扩容路径不在本文范围。
- **【未确认】** 单 worker 在高并发滚动、搜索、编辑叠加时的尾延迟未测量。

---

## 11. 源码索引

| 主题 | 关键路径 |
|---|---|
| PDFium 单 worker 约束 | `src/engine/mod.rs:1-8` |
| 瓦片尺寸与纹理图集理由 | `src/engine/mod.rs:32-39` |
| `TileKey` | `src/engine/mod.rs:65-78` |
| `Wanted` 与 `received` | `src/engine/mod.rs:258-273` |
| 主视图瓦片需求计算与优先级 | `src/ui/viewer/cache.rs:80-278` |
| 主视图预览/落点请求与容量 | `src/ui/viewer/cache.rs:258-275`、`src/app/mod.rs:1151-1161` |
| 瓦片预算与淘汰 | `src/ui/viewer/cache.rs:306-365` |
| 低清 preview 写入 | `src/ui/viewer/cache.rs:390-400` |
| worker 任务优先级与合批 | `src/engine/worker/mod.rs:586-749` |
| worker 页缓存 | `src/engine/worker/mod.rs:751-766` |
| 在途去重 | `src/engine/worker/render.rs:24-49` |
| 单瓦片与整页切片渲染 | `src/engine/worker/render.rs:61-135` |
| 低清预览独立渲染 | `src/engine/worker/render.rs:137-177` |
| stale scale 与 fallback | `src/ui/viewer/layout.rs:1096-1168` |
| 渐进降级绘制 | `src/ui/viewer/widget.rs:803-880` |
| 编辑后缓存重映射 | `src/ui/viewer/mod.rs:317-376` |
| 陈旧事件过滤 | `src/app/events.rs:264-295` |
| 首屏 Plan | `src/app/document.rs:142-196` |
| Wanted 变化去重 | `src/app/document.rs:1072-1087` |
| 阅读位置持久化 | `src/reading.rs:6-90` |
| Iced/wgpu 图像缓存 | `vendor/iced-window-host/iced_wgpu/src/image/cache.rs:12-40` |

---

## 12. 最终判断

**【结论】是 preview + 瓦片 + 缓存架构。** 限定到主工作区 PDF 视图的滚动/缩放后，其骨架是：低清整页 preview 先占位，当前 scale 的高清瓦片按视口需求补齐，缩放期用旧 scale 瓦片回退；`Wanted`、`received`/`sent`、按字节 LRU、`stale_scales` 和 doc id 共同构成缓存与调度层。它没有一个叫“preview”的独立模块，preview 是一种降级显示语义。

**【推论】** 这套主视图机制的借鉴价值很明确，尤其适合文档阅读器、图片浏览器、地图和任意“视口驱动的大画布”场景。

**【建议】** 最值得吸收的是其系统性：需求清单替代盲目入队、水位确认避免重复渲染、字节预算避免内存抖动、旧分辨率回退避免视觉断层、稳定身份重映射避免编辑后全量失效。

**【建议】** 最应避免的是把其技术栈耦合参数当作通用方案：510px、单 PDFium worker、无磁盘缓存、浮点位模式 scale key 都需要根据目标渲染器和交互模型重新设计。
