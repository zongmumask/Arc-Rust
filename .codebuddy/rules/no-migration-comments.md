---
description: 迁移代码不写注释：禁止源码文件头注释和方法/文档注释，也不标注迁移来源
alwaysApply: true
enabled: true
---

# 迁移代码不写注释

本项目由 Arc-macOS / Swift / GPUI 迁移而来，迁移代码不需要注释。

- 源码文件顶部不写 `//!` 文件头或模块说明，例如「从 arc-macos 迁移」「从 gpui 迁移」「egui migration of ...」「Consumer-side PDFium extensions migrated from ...」。
- 函数、方法、类型、字段等不写 `///` 文档注释。
- 不添加说明来源实现、对照关系或迁移阶段的注释（如 `Port of Swift ...`、`mirroring old GPUI ...`、`from DocumentTools.swift:10-25`）。
- 只在解释非显而易见的实现细节或边界条件时保留简短的行内 `//` 注释；不要为了说明「这段代码是从哪里搬过来的」而写注释。

新增或移植源码文件时直接写实现代码，不补文件头，也不补方法注释。
