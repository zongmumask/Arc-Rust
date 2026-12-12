# GPUI Multiply Blend 补丁记录

日期：2026-12-12

## 背景

Arc-Rust 使用 vendored GPUI：

```toml
gpui = { path = "../../vendor/zed/crates/gpui" }
```

本地源码声明版本为 `0.2.2`，但它**不是 crates.io 官方 `gpui 0.2.2` 原样源码**。仓库基线中已经包含一份带 patch 的 vendored GPUI：

- crates.io 官方 `gpui 0.2.2`：`window.rs` / `scene.rs` 中没有 `with_blend_mode`、`element_blend_mode`、`blend_mode`
- crates.io 官方 `gpui 0.3.0`：同样没有上述 API
- 当前仓库 `vendor/zed/crates/gpui`：已有 `with_blend_mode`，但原本只对 sprite/image 生效

本补丁在此基础上继续让 **vector path** 支持 `Multiply` 混合，使 `.ink` 批注可以保持矢量渲染并实时被橡皮擦修改，同时高亮墨迹仍能正确压在文字上。

## 能力范围

| 绘制类型 | Multiply 支持 | 说明 |
|---|---|---|
| 图片 / sprite | 支持 | 仓库基线已有，补丁未改变语义 |
| 矢量 path | 支持 | 本次补丁新增，当前 macOS Metal renderer 已实现 |
| 文本 glyph | 支持 | 仓库基线已有，补丁未改变语义 |
| WGPU renderer | 仅编译兼容 | 数据结构已适配，但尚未实现 path multiply pipeline |
| Windows DirectX renderer | 仅编译兼容 | 数据结构已适配，但尚未实现 path multiply pipeline |

当前应用主要运行在 macOS，所以本次完整实现的是 Metal 路径。

## 本地 GPUI 修改点

### 1. `vendor/zed/crates/gpui/src/window.rs`

`Window::paint_path()` 现在把当前 element blend mode 传给 scene：

```rust
PaintedPath::new(
    path,
    scale_factor,
    content_mask,
    color.opacity(opacity),
    self.element_blend_mode(),
)
```

这使 `window.with_blend_mode(BlendMode::Multiply, ...)` 包住 `paint_path()` 时，blend mode 能进入 scene primitive。

### 2. `vendor/zed/crates/gpui/src/scene.rs`

修改内容：

- `PaintedPath` 增加 `blend_mode: BlendMode`
- `PaintedPath::new()` 接收 blend mode
- `PrimitiveBatch::Paths` 从 `Paths(Range<usize>)` 改为：

```rust
Paths {
    range: Range<usize>,
    blend_mode: BlendMode,
}
```

- `BatchIterator` 对 path 批次按 `blend_mode` 分组，避免同一批路径混用不同 blend state

注意：GPU shader 使用的 `PathPaint` 结构没有改动，因此 Metal/WGPU/DirectX 的 shader struct 布局不需要改。

### 3. `vendor/zed/crates/gpui_apple/src/metal_renderer.rs`

新增 multiply path pipeline：

```rust
multiply_path_tiles_pipeline_state
```

它复用 `path_tile_vertex` / `path_tile_fragment`，但使用 `build_pipeline_state_with_blend(..., BlendMode::Multiply)` 创建。

`draw_path_tiles()` 现在接收 `BlendMode`，按批次选择：

- `BlendMode::Normal` → `path_tiles_pipeline_state`
- `BlendMode::Multiply` → `multiply_path_tiles_pipeline_state`

`PrimitiveBatch::Paths` 的匹配处同步传入 `blend_mode`。

### 4. 其他平台 renderer

以下文件只做了枚举结构适配，保证编译：

- `vendor/zed/crates/gpui_wgpu/src/wgpu_renderer.rs`
- `vendor/zed/crates/gpui_windows/src/directx_renderer.rs`

它们目前忽略 path blend mode，后续若需要 Windows/Linux 矢量 multiply，需要按 Metal 的方式新增对应 pipeline。

## 应用层修改点

`crates/arc-pdf-view/src/pdf_view.rs`：

- `.ink` 不再因为 highlighter 被切到 AP 位图
- pen ink 与 highlighter ink 都保持 vector geometry
- `alpha < 0.999` 的 `.ink` 被分入 `vectors_multiply`
- paint 阶段：

```rust
window.with_blend_mode(BlendMode::Multiply, |window| {
    for vector in &state.vectors_multiply {
        window.paint_path(...);
    }
});
```

- 仍保留 `/C` 颜色回退，用于 PDFium `FPDFAnnot_GetColor` 返回空颜色的情况
- 修正过 vector inset 坐标系：
  - vector path 的 x inset 使用像素值：`horizontal_inset + scroll_origin.x`
  - y origin 使用 page 单位：`scroll_origin.y / zoom`
  - paint 时再补 `bounds.origin - scroll_origin`

左侧批注列表 `crates/arc-pdf-view/src/navigation/annotations.rs` 中 ink 缩略图原本已用 `with_blend_mode`，现在因为 GPUI patch 生效，也会变成真正的矢量 multiply。

## 验证

已执行：

```bash
cargo check -p arc-pdf-app
cargo test -p arc-pdf-view
```

说明：

- `cargo check -p arc-pdf-app` 通过
- `cargo test -p arc-pdf-view` 通过
- `cargo test -p gpui` 在当前 vendored 环境下无法完整运行，原因是缺少 dev-dependencies 和若干示例资源文件（如 `proptest`、`postage`、字体资源），与本次补丁无关

## 升级 / 同步检查清单

后续升级 vendored GPUI 时，**必须重新检查 multiply patch**。

### 1. 检查上游是否已经原生支持

在目标版本的源码中搜索：

```bash
grep -R "with_blend_mode" vendor/zed/crates/gpui/src
grep -R "element_blend_mode" vendor/zed/crates/gpui/src
grep -R "blend_mode" vendor/zed/crates/gpui/src/scene.rs
grep -R "multiply_path_tiles" vendor/zed/crates/gpui_apple/src
```

也可关注：

- crates.io：`https://crates.io/crates/gpui`
- 官方仓库：`https://github.com/zed-industries/gpui`

已知状态：

- crates.io `0.2.2`：没有 vector/path multiply；当前本地版本是仓库基线 patch 后才支持 image/sprite multiply
- crates.io `0.3.0`：没有 `with_blend_mode` / `BlendMode` 相关 API

### 2. 如果上游仍不支持

需要重新打上相同语义的补丁：

1. `Window::paint_path` 传递 `element_blend_mode`
2. `PaintedPath` 保存 blend mode
3. `PrimitiveBatch::Paths` 按 blend mode 分批
4. Metal renderer 增加 multiply path pipeline 并按批次选择
5. WGPU / DirectX renderer 若项目需要跨平台，也要补对应 pipeline

### 3. 如果上游已支持

需要确认其语义：

- `with_blend_mode` 是否仍存在
- `paint_path` 是否真的把 blend mode 传入 scene
- 是否新增了自己的 batch grouping
- 是否改变了 `PaintedPath` / `PrimitiveBatch` / renderer pipeline 结构

确认等价后，应删除本地重复 patch，避免语义冲突。

### 4. 回归验证

每次升级后至少验证：

- Highlight AP 位图 multiply 后文字仍可见
- 红色 pen ink 正常显示并可擦除
- 黄色 highlighter ink 以矢量 multiply 显示且文字可见
- 左侧批注列表缩略图显示正确
- `cargo check -p arc-pdf-app` 通过
- `cargo test -p arc-pdf-view` 通过
