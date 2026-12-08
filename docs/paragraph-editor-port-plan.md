# 段落文本编辑器移植计划（对齐 macOS ParagraphDataModel）

目标：让 Edit 模式的文本编辑达到 macOS `ArcPDFKit/Classes/PDFium/ParagraphDataModel.swift`
的行为——每键 reflow、写回 PDFium、重渲染，并支持中文输入法（IME）预选词与候选框。

参考实现：
- macOS: `ParagraphDataModel.swift`（模型+reflow）、`ParagraphMutation.swift`（插入/删除）、
  `Quill/Views/TextEditView.swift`（光标/预选词/候选框 `firstRect`）。
- GPUI IME: `quiet-md` 的 `EntityInputHandler` 实现（`src/input.rs`）+
  `window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx)`。

## 现状差距（已核实）

| 能力 | 现状 | 目标 |
|---|---|---|
| 输入字符 | `type_text` 原地覆盖 `char_code`，不插入 | 真插入 `ParagraphChar`，重排 |
| 删除 | 只清 `semantic_text`，`char_code` 未变，写回仍是原字 | 真删除 + 重排 |
| 写回 | 仅 Enter/commit 调一次 `apply_text_model*` | 每键写回 + `GenerateContent` |
| 重渲染 | commit 走 `mark_annotation_dirty`，不推进 generation | 推进 `content_generation` → 瓦片重渲 |
| IME | 无 `EntityInputHandler`，靠 `on_key_down` 抓 `key_char` | 实现 `EntityInputHandler` + 预选胶囊 + 候选框 |
| 光标 | 用点击时缓存的 `char_rects`，不随编辑更新 | 由 `ParagraphModel::cursor_rect` 实时算 |

## 架构

新增纯逻辑层（无 PDFium / 无 GPUI，可单测）：
`crates/arc-pdf-core/src/paragraph.rs`
- `Matrix { a,b,c,d,e,f }`
- `ParagraphChar`（char_code, semantic_text, matrix, font_size, advance, rect,
  char_spacing, word_spacing, kerning_after, is_hard/soft_line_break, is_tab, semantic_source）
- `ParagraphModel`（characters, cursor, marked, bounds, baseline_matrix,
  line_spacing, is_single_line, line_spacing_multiplier, paragraph_after_spacing, alignment）
- 方法：`insert_text`, `delete_text`, `build_reflowed_lines`, `cursor_rect`,
  `cursor_index_at`, `line_at`, `effective_width`, `per_line_spacing`

引擎层桥接（有 PDFium）：
- 从 `TextModel` 的段落切片构造 `ParagraphModel`（用 `FPDFTextObj_GetCharBox` 填 rect/advance）。
- `ParagraphModel` → 写回：把每行 characters 重新构建为 PDFium 文本对象
  （对齐 `createAndUpdatePageObjects`：删旧对象、按行建对象、`GenerateContent`、`invalidateDisplay`）。
- 新增 actor 请求 `PreviewParagraphEdit { page, model }`：写回 + `mark_content_dirty` + 返回 snapshot。

UI 层：
- `PdfWindow` 实现 `EntityInputHandler`，在 render 的 canvas 注册
  `window.handle_input(&self.focus, ElementInputHandler::new(bounds, cx.entity()), cx)`。
- 内部维护段落 `ParagraphModel` 副本 + `marked` 区间；`replace_text_in_range` /
  `replace_and_mark_text_in_range` 调 `insert_text`/`delete_text` 并发写回请求。
- `bounds_for_range` 返回 `ParagraphModel::cursor_rect` 转换后的窗口坐标 → 候选框定位。
- 预选词：对齐 macOS `drawMarkedText`——蓝胶囊 + 文本，锚光标矩形。
- `on_key_down` 只处理功能键（方向/退格/回车/ESC），可打印键不消费，交给 IME。

## 阶段

- **阶段 1（本轮）**：`arc-pdf-core/src/paragraph.rs` 纯模型 + 插入/删除 + reflow 主循环
  + 光标矩形/命中 + 单元测试。`cargo test -p arc-pdf-core` 通过。
- 阶段 2：引擎层 `ParagraphModel ↔ TextModel` 桥接 + `FPDFTextObj_GetCharBox` 填度量；
  每键写回请求 `PreviewParagraphEdit`，推进 `content_generation`。
- 阶段 3：`PdfWindow` 实现 `EntityInputHandler` + canvas 注册 + UTF-16 转换。
- 阶段 4：预选词胶囊绘制 + `bounds_for_range` 候选框定位（对齐 `drawMarkedText`/`firstRect`）。
- 阶段 5：撤销/重做（每键快照）、会话注册进 `active_sessions`、保存链路、
  修 `worker.rs` 的 `add_session(command.is_empty())` 取反语义。

## 关键算法要点（来自 macOS）

- reflow：逐字定位，`currentX` 累加 `horizontal_advance`，超过 `originalBounds.maxX + 5`
  自动换行（新行从左缘 `originalBounds.origin.x` 起）；硬换行提交行并推进段索引；
  软换行跳过；tab 推进到下一个制表位；`advance <= 0` 的字形跳过。
- 行距：`perLineSpacing = originalLineSpacing * line_spacing_multiplier`，单行估算
  `typingFormat.fontSize * 1.2`；段距 `paragraph_after_spacing` 注入硬换行后的新段首行。
- 光标矩形：`caret(x, baselineY) = (x, baselineY - em*0.2, 1, em)`，`em = fontSize*|matrix.d|`；
  行末锚 `lastRect.maxX`；行首锚 `charRect.origin.x`；硬换行结尾取段缩进。
- 光标命中：字盒 `contains` 命中按左右半；否则最近字盒中心；无则段末。
- 插入：新字符复制前一字符的 font/size/matrix/charSpacing/wordSpacing，
  `char_code` 由字体映射（阶段 2 接 `FPDFFont_GetCharCode`），`semantic_text=字符`。
- 删除：移除 range 内字符，然后 reflow。

## 取舍与风险

- 阶段 1 的 `advance`（用户空间前进）来自快照，暂用 `rect.width` 近似；
  阶段 2 接 PDFium 精确度量后替换为 `FPDFTextObj_GetCharBox` / 字体宽度。
- 每键整页 `GenerateContent` 对大文档有性能压力；后续可按页/脏区域优化或防抖。
- `TextModel` 的 order-isomorphic 约束保持不变：写回仍走 `apply_text_model`；
  `ParagraphModel` 是编辑期工作副本，最终折叠回 `TextModel`。
