# Arc PDF C ABI 契约（P0）

`arc-pdf-abi` 是跨平台迁移的 L2→宿主边界。它把引擎封装为纯 C 符号，导出
`libarc_pdf_abi.{dylib,a}`；Rust 句柄（`Document`/`Page`，含 `NonNull`）不会跨
过 ABI。

命名约定：`ARCPDF_*` 用于常量，`arcpdf_*` 用于函数，`ArcPdf*` 用于类型。
这是 C ABI 的大小写惯例，与 Rust 侧 `snake_case`/`PascalCase` 的分工不同，
不要按 Rust 风格统一。

## 不变量

1. **不透明句柄**：`ArcPdfDocument`、`ArcPdfPage` 均为单个 `u64`，零不是有效
   句柄；page 句柄编码 `(文档槽 << 32) | 页号`，不携带指针。
2. **句柄固定线程**：句柄表是线程本地的，文档只能在打开它的线程上使用；
   跨线程调用返回 `ERR_INVALID_HANDLE`。这对应引擎对象的 `!Send` 语义。
3. **只传值快照**：几何为 `ArcPdfRect`，栅格形状为 `ArcPdfRasterInfo`，状态为
   `ArcPdfStatus { int32 code }`，文本为 UTF-16 缓冲区，不使用宿主对象。
4. **错误通过显式参数**：`error_out/error_len` 由调用者提供，写入 UTF-8 错误
   消息；成功时为首个字节为 NUL 的空字符串。
5. **所有引擎调用在进程唯一串行域上**：ABI 层不创建第二条 PDFium 执行路径，
   而是通过 `PdfiumRuntime` / `arc-pdf-engine` 复用全局可重入锁。
6. **注入接缝**：`arcpdf_set_host_hooks` 一次性装配本地化解析、OCR 资源定位、
   字体资源定位三个宿主回调；未装配时使用回退值。回调只接受基本类型与
   UTF-8 快照，不回传句柄。
7. **版本固定**：`ARCPDF_ABI_VERSION = 1`。任何函数签名、枚举取值、结构体
   布局变化都必须递增此值。`arcpdf_abi_version()` 可在 init 前及任意线程调用。

## 导出符号

| 函数 | 作用 |
|---|---|
| `arcpdf_abi_version()` | 最小 C ABI 版本查询（烟测入口之一） |
| `arcpdf_set_host_hooks(hooks)` | 一次性注入宿主回调 |
| `arcpdf_resolve_string(key, fallback, out, len)` | 本地化解析 |
| `arcpdf_resource_path(kind, out, len)` | OCR/字体资源定位 |
| `arcpdf_document_open(path, out, err, len)` | 打开文档，返回不透明句柄 |
| `arcpdf_document_page_count(handle, out)` | 页数快照 |
| `arcpdf_document_close(handle)` | 关闭文档并失效其页句柄 |
| `arcpdf_page_load(doc, index, out, err, len)` | 获取不透明页句柄 |
| `arcpdf_page_size(page, out)` | 页面几何快照（PDF points） |
| `arcpdf_page_render_argb(doc, index, scale, pixels, cap, info, err, len)` | 渲染 ARGB 位图 |
| `arcpdf_page_text(doc, index, out, cap)` | 提取 UTF-16 文本，返回码元数 |
| `arcpdf_smoke(path, err, len)` | 打开→渲染→取文本→关闭一键烟测 |

`ArcPdfStatus.code`：`0 = OK`，`1 = invalid handle`，`2 = invalid argument`，
`3 = engine error`。

## 验证

```sh
cargo test -p arc-pdf-abi --locked
nm -gU target/debug/libarc_pdf_abi.dylib | grep arcpdf_
```

P0 门禁 `scripts/check.sh` 包含 ABI 烟测与全工作区 check/test/clippy；
CI 配置见 `.github/workflows/ci.yml`。
