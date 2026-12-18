# Arc PDF GitHub Actions 执行文档

本文描述 Arc PDF 的目标构建、刷新与发版流程，按以下三个 workflow 展开：

1. `pdfium-refresh.yml`
2. `ci.yml`
3. `release.yml`

核心原则：

- PDFium 源码不入库。
- PDFium 编译后的静态库入库，放在 `prebuilt/pdfium/<target>/`，建议使用 Git LFS。
- `pdfium-refresh.yml` 是低频维护流程，负责重建静态库并开 PR。
- `ci.yml` 是每个提交/PR 的验证 gate，只验证，不出包。
- `release.yml` 是发版流程，只消费已验证的预编译库，输出各平台安装包。
- 发版流程永远不重新拉取和构建 PDFium 源码。

本文是目标流程文档。当前仓库仍需要从现有“release 时构建 PDFium”模式迁移到“预编译库入库”模式。

---

## 落地前准备

实施三个 workflow 前，需要先补齐以下基础设施。

### 1. 入库目录

新增：

```text
prebuilt/pdfium/<target>/
  libpdfium.a 或 pdfium.lib
  include/
  internal_headers/
  manifest.json
  BUILD_INFO.md
```

不要入库：

```text
build/
artifacts/
artifacts/pdfium/<target>/out/
target/
dist/
```

当前 `artifacts/pdfium/macos_arm64` 约 76 MB，其中大部分是 `out/` 中间产物。真正需要入库的只有静态库、public headers、internal headers、manifest 和构建信息。

### 2. 需要的脚本与工具

需要新增或修改：

```text
scripts/vendor-pdfium.sh
  从 artifacts/pdfium/<target> 校验并复制精简产物到 prebuilt/pdfium/<target>。

tools/check-pdfium-manifests.py
  批量校验多个 target 的 manifest，并要求所有 target 使用同一个 PDFium revision。

tools/check-pdfium-manifest.py
  增加 --root 参数，可校验 artifacts/pdfium 或 prebuilt/pdfium。

ffi/pdfium-sys/build.rs
ffi/pdfium-ext/build.rs
  默认从 prebuilt/pdfium/<target> 读取库和头文件；
  支持通过 ARCPDF_PDFIUM_ARTIFACT_DIR 临时覆盖为 artifacts/pdfium/<target>。

各平台 package 脚本
  支持 RELEASE_DIST_DIR，把产物输出到 dist/release/<version>/<target>/。
```

### 3. Git LFS

`.a` / `.lib` 建议使用 Git LFS：

```text
prebuilt/pdfium/**/*.a    filter=lfs diff=lfs merge=lfs -text
prebuilt/pdfium/**/*.lib  filter=lfs diff=lfs merge=lfs -text
```

所有 GitHub Actions 的 `actions/checkout@v4` 都需要：

```yaml
with:
  lfs: true
```

---

# 1. `pdfium-refresh.yml`：定期刷新预编译 PDFium 库

## 1.1 目标

周期性拉取 PDFium 源码，按平台和 CPU 架构构建静态库，并把验证通过的产物更新到 Git 仓库中的 `prebuilt/pdfium/<target>/`。

产出的是 PDFium 静态库，不是 Arc PDF 安装包。

## 1.2 触发方式

```yaml
name: PDFium refresh

on:
  schedule:
    - cron: '0 0 1 * *'   # 每月 1 号 00:00 UTC，08:00 北京时间
  workflow_dispatch:
    inputs:
      revision:
        description: 'PDFium 40-hex revision；留空则取上游 HEAD'
        required: false
        type: string
      targets:
        description: '逗号分隔的 target，留空则构建全部 implemented target'
        required: false
        type: string
```

手动触发示例：

```bash
gh workflow run pdfium-refresh.yml -f revision=<40-hex-sha>
gh workflow run pdfium-refresh.yml -f targets=macos_arm64,windows_x86_64
```

## 1.3 权限和 secrets

```yaml
permissions:
  contents: write
  pull-requests: write
```

需要的 secret：

- `PDFIUM_BOT_TOKEN`：用于推送分支和创建 PR。
  - 如果使用默认 `GITHUB_TOKEN` 创建 PR，新 PR 通常不会触发其它 `pull_request` workflow。
  - 如果希望刷新 PR 自动触发 `ci.yml`，使用 PAT。

## 1.4 Target 矩阵

GN 参数参考：

```text
/Users/Daniel/Projects/Github/pdfium-binaries/.github/workflows/build-all.yml:552-700
```

推荐 target 映射：

| Arc-Rust target | GN `target_os` | GN `target_cpu` | Runner | 静态库 |
|---|---|---|---|---|
| `macos_arm64` | `mac` | `arm64` | `macos-15` | `libpdfium.a` |
| `macos_x86_64` | `mac` | `x64` | `macos-15` | `libpdfium.a` |
| `windows_x86_64` | `win` | `x64` | `windows-2022` | `pdfium.lib` |
| `windows_arm64` | `win` | `arm64` | `windows-2022` | `pdfium.lib` |
| `linux_x86_64` | `linux` | `x64` | `ubuntu-22.04` | `libpdfium.a` |
| `linux_arm64` | `linux` | `arm64` | `ubuntu-22.04` | `libpdfium.a` |

这些 target 已在 `pdfium/pdfium-revision.toml:55-97` 中声明为 `implemented`。

暂不添加 Android / iOS / WASM / musl / mips 等 target，除非 Arc PDF 本身支持对应平台。

## 1.5 Job：`prepare`

职责：确定唯一 revision，并写入 manifest。

执行逻辑：

```bash
# 手动指定 revision：使用 inputs.revision
# 否则查询上游 HEAD
git ls-remote https://pdfium.googlesource.com/pdfium.git HEAD | cut -f1
```

校验：

```bash
[[ "$REVISION" =~ ^[0-9a-f]{40}$ ]] || exit 1
```

更新唯一真相文件：

```bash
python3 scripts/build-pdfium update-revision --revision "$REVISION"
```

上传 artifact：

```text
name: pdfium-revision-manifest
path: pdfium/pdfium-revision.toml
```

验收标准：

- 得到 40-hex revision。
- `pdfium/pdfium-revision.toml` 中所有平台共享同一 revision。
- 后续所有 matrix job 使用这份更新后的 manifest。

## 1.6 Job：`build`

职责：每个 target 在对应宿主 runner 上构建 PDFium。

### 通用步骤

```yaml
- uses: actions/checkout@v4
  with:
    lfs: true

- uses: actions/download-artifact@v4
  with:
    name: pdfium-revision-manifest
    path: .
```

然后：

1. 安装 Python 3.12。
2. 安装 `gn`、`ninja`、`depot_tools`。
3. 安装平台 SDK / sysroot。
4. 恢复 `build/depot_tools` 和 `build/pdfium` 缓存。

缓存 key 建议：

```yaml
key: pdfium-source-${{ matrix.target }}-${{ needs.prepare.outputs.revision }}-${{ hashFiles('scripts/build-pdfium') }}
```

### macOS / Linux 构建命令

```bash
python3 scripts/build-pdfium --target "$TARGET" sync
python3 scripts/build-pdfium --target "$TARGET"
python3 tools/check-pdfium-manifest.py \
  --root artifacts/pdfium \
  --target "$TARGET"
python3 scripts/vendor-pdfium.sh \
  --target "$TARGET"
```

### Windows 构建命令

```bash
GN_PATH="$(cygpath -w "$PWD/build/depot_tools/gn.bat")"
python3 scripts/build-pdfium --gn "$GN_PATH" --target "$TARGET" sync
python3 scripts/build-pdfium --gn "$GN_PATH" --target "$TARGET"
python3 tools/check-pdfium-manifest.py \
  --root artifacts/pdfium \
  --target "$TARGET"
python3 scripts/vendor-pdfium.sh \
  --target "$TARGET"
```

### `scripts/vendor-pdfium.sh` 职责

1. 检查 `artifacts/pdfium/<target>/manifest.json`。
2. 验证库文件 SHA-256。
3. 只复制必要文件到 `prebuilt/pdfium/<target>/`。
4. 写入 `BUILD_INFO.md`，记录：
   - PDFium revision；
   - GN args；
   - patch 列表；
   - 构建时间；
   - GitHub Actions run URL；
   - runner 和 target。

### 上传 artifact

```yaml
- uses: actions/upload-artifact@v4
  with:
    name: prebuilt-${{ matrix.target }}
    path: prebuilt/pdfium/${{ matrix.target }}
    retention-days: 7
```

## 1.7 Job：`open-pr`

职责：汇总所有平台产物并开 PR。

步骤：

```bash
# 下载 pdfium-revision-manifest
# 下载 prebuilt-* artifacts 到 .
```

校验所有 manifest：

```bash
python3 tools/check-pdfium-manifests.py \
  --root prebuilt/pdfium \
  --expect-same-revision \
  --expect-revision "$REVISION"
```

创建分支：

```text
chore/pdfium-<short-sha>
```

PR 中只允许出现：

```text
pdfium/pdfium-revision.toml
prebuilt/pdfium/**
```

如果 PR 中出现以下内容，视为失败：

```text
build/
artifacts/
target/
dist/
```

## 1.8 完成标准

`pdfium-refresh.yml` 成功的前提：

- 6 个 target 全部构建成功；
- 6 个 manifest 指向同一个 PDFium revision；
- 每个库文件 SHA-256 校验通过；
- `prebuilt/pdfium/<target>/` 只有库、头文件、manifest 和构建信息；
- 已创建刷新 PR；
- 没有直接推送到 main。

---

# 2. `ci.yml`：每个提交/PR 的验证 gate

## 2.1 目标

每次 push / pull request 验证：

- 源码质量；
- 构建脚本语法；
- 入库 PDFium 库完整性；
- 各平台 Rust 编译 gate。

不构建 PDFium 源码，不打包，不上传 release 产物。

## 2.2 触发方式

```yaml
on:
  push:
  pull_request:
  workflow_dispatch:
```

应从当前 `ci.yml` 移除：

- `schedule`；
- `pdfium-artifacts` 构建 job；
- 任何短期 artifact 上传 PDFium 的逻辑。

周期性 PDFium 构建全部交给 `pdfium-refresh.yml`。

## 2.3 Job：`source-gate`

Runner：

```yaml
runs-on: ubuntu-22.04
```

步骤：

```yaml
- uses: actions/checkout@v4
  with:
    lfs: true
```

检查工具链：

```bash
rustc --version | grep -q '1.100.0'
cargo fmt --version
cargo clippy --version
python3 --version
```

检查构建脚本：

```bash
python3 -m py_compile tools/check-pdfium-manifest.py
python3 -m py_compile tools/check-pdfium-manifests.py

python3 scripts/build-pdfium --list-targets

for target in $(python3 scripts/build-pdfium --list-targets \
  | awk '$2=="implemented"{print $1}'); do
  python3 scripts/build-pdfium --target "$target" --dry-run >/dev/null
done
```

检查入库 PDFium 库：

```bash
python3 tools/check-pdfium-manifests.py \
  --root prebuilt/pdfium \
  --expect-same-revision
```

源码检查：

```bash
cargo fmt --all -- --check
cargo check -p arc-pdf-model --locked
cargo test -p arc-pdf-model --locked
cargo clippy -p arc-pdf-model --all-targets --locked -- -D warnings
```

## 2.4 Job：`cross-platform-check`

职责：在各平台验证源码能编译、clippy 通过。

矩阵：

| OS | Arc target | Rust target |
|---|---|---|
| `macos-15` | `macos_arm64` | `aarch64-apple-darwin` |
| `macos-15` | `macos_x86_64` | `x86_64-apple-darwin` |
| `windows-2022` | `windows_x86_64` | `x86_64-pc-windows-msvc` |
| `windows-2022` | `windows_arm64` | `aarch64-pc-windows-msvc` |
| `ubuntu-22.04` | `linux_x86_64` | `x86_64-unknown-linux-gnu` |
| `ubuntu-22.04` | `linux_arm64` | `aarch64-unknown-linux-gnu` |

每个矩阵 job：

```yaml
- uses: actions/checkout@v4
  with:
    lfs: true
```

校验对应预编译库：

```bash
python3 tools/check-pdfium-manifest.py \
  --root prebuilt/pdfium \
  --target "$TARGET"
```

设置环境变量：

```bash
export ARCPDF_PDFIUM_TARGET="$TARGET"
```

Rust gate：

```bash
cargo check --workspace --locked --target "$RUST_TARGET"
cargo clippy --workspace --all-targets --locked --target "$RUST_TARGET" -- -D warnings
```

如果希望 gate 包含真实链接，可再加：

```bash
cargo build --release --locked \
  --target "$RUST_TARGET" \
  -p arc-pdf-app
```

Windows ARM64 / Linux ARM64 是否启用链接 gate，取决于 runner 上 ARM64 工具链和 sysroot 是否完整。最小可用版本可以先做 `cargo check + clippy`，把真实链接放到 `release.yml`。

## 2.5 完成标准

`ci.yml` 成功的前提：

- 所有 PR 检查 job 通过；
- 6 个 target 的编译 gate 通过；
- PDFium 预编译库 manifest 全部有效；
- 没有生成或上传安装包；
- PR 只有全部 gate 通过后才允许合并。

---

# 3. `release.yml`：打 tag 发布安装包

## 3.1 目标

使用已经入库并验证过的 PDFium 预编译库，构建各平台 Arc PDF 包，并创建 GitHub draft release。

发版 workflow 不做：

- 不拉 PDFium 源码；
- 不运行 `scripts/build-pdfium`；
- 不安装 depot_tools；
- 不重新生成预编译库。

## 3.2 触发方式

```yaml
on:
  push:
    tags:
      - 'v*'
  workflow_dispatch:
    inputs:
      tag:
        description: 'Release tag，例如 v0.1.0'
        required: true
        type: string
```

推荐发版命令：

```bash
git tag v0.1.0
git push origin v0.1.0
```

手动重跑：

```bash
gh workflow run release.yml -f tag=v0.1.0
```

## 3.3 Job：`prepare`

职责：解析 tag、校验版本、校验发布说明和 PDFium 库一致性。

```bash
TAG="${{ inputs.tag || github.ref_name }}"
VERSION="${TAG#v}"
```

tag 格式校验：

```bash
[[ "$TAG" =~ ^v[0-9]+(\.[0-9]+)*([-.][0-9A-Za-z.]+)?$ ]] || exit 1
```

版本一致性必须 hard fail：

```bash
CARGO_VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
[ "$VERSION" = "$CARGO_VERSION" ] || {
  echo "tag $TAG != Cargo.toml $CARGO_VERSION" >&2
  exit 1
}
```

检查发布说明：

```text
docs/releases/<tag>.md
```

如果不存在，可以使用 GitHub auto-generated notes。

检查所有 PDFium 库：

```bash
python3 tools/check-pdfium-manifests.py \
  --root prebuilt/pdfium \
  --expect-same-revision
```

输出：

```text
version
tag
release_notes
pdfium_revision
```

## 3.4 Job：`build`

矩阵：

| OS | Arc target | Rust target | 包格式 |
|---|---|---|---|
| `macos-15` | `macos_arm64` | `aarch64-apple-darwin` | `.zip` |
| `macos-15` | `macos_x86_64` | `x86_64-apple-darwin` | `.zip` |
| `windows-2022` | `windows_x86_64` | `x86_64-pc-windows-msvc` | `.zip` |
| `windows-2022` | `windows_arm64` | `aarch64-pc-windows-msvc` | `.zip` |
| `ubuntu-22.04` | `linux_x86_64` | `x86_64-unknown-linux-gnu` | `.tar.gz` |
| `ubuntu-22.04` | `linux_arm64` | `aarch64-unknown-linux-gnu` | `.tar.gz` |

步骤：

```yaml
- uses: actions/checkout@v4
  with:
    lfs: true
```

设置 Rust：

```yaml
uses: dtolnay/rust-toolchain@master
with:
  toolchain: '1.100.0'
  targets: ${{ matrix.rust_target }}
```

校验对应库：

```bash
python3 tools/check-pdfium-manifest.py \
  --root prebuilt/pdfium \
  --target "$TARGET"
```

设置环境变量：

```bash
export RELEASE_VERSION="$VERSION"
export ARCPDF_PDFIUM_TARGET="$TARGET"
export RUST_TARGET="$RUST_TARGET"
export RELEASE_DIST_DIR="dist/release/$VERSION/$TARGET"
```

构建：

```bash
cargo build --release --locked \
  --target "$RUST_TARGET" \
  -p arc-pdf-app
```

打包：

```bash
# macOS
bash scripts/package-macos.sh

# Windows
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/package-windows.ps1

# Linux
bash scripts/package-linux.sh
```

### 3.4.1 签名要求

macOS：

```yaml
MACOS_SIGNING_IDENTITY: ${{ secrets.MACOS_SIGNING_IDENTITY }}
MACOS_NOTARY_PROFILE: ${{ secrets.MACOS_NOTARY_PROFILE }}
```

正式发版必须有 Developer ID 签名和公证。

Windows：

```yaml
WINDOWS_CERT_THUMBPRINT: ${{ secrets.WINDOWS_CERT_THUMBPRINT }}
WINDOWS_TIMESTAMP_URL: ${{ secrets.WINDOWS_TIMESTAMP_URL }}
```

当前 `scripts/package-windows.ps1` 还没有真正使用这些 secret。正式发版前必须补齐 signtool 签名，或者让 release workflow 在缺少签名配置时直接失败。

### 3.4.2 上传 artifact

不要用：

```yaml
path: dist/release/*
```

因为历史产物可能被 Git 跟踪或残留。

应使用明确路径：

```yaml
- uses: actions/upload-artifact@v4
  with:
    name: arc-pdf-${{ needs.prepare.outputs.version }}-${{ matrix.target }}
    path: dist/release/${{ needs.prepare.outputs.version }}/${{ matrix.target }}/*
    if-no-files-found: error
    retention-days: 14
```

## 3.5 Job：`release`

职责：汇总所有平台包，校验 SHA-256，创建 draft release。

步骤：

```yaml
- uses: actions/download-artifact@v4
  with:
    path: dist/release-assets
    merge-multiple: true
```

校验所有 `.sha256`：

```bash
find dist/release-assets -name '*.sha256' -print0 \
  | xargs -0 -n1 shasum -a 256 -c
```

创建或更新 draft release：

```bash
if gh release view "$TAG" >/dev/null 2>&1; then
  gh release upload "$TAG" dist/release-assets/* --clobber
else
  gh release create "$TAG" \
    --draft \
    --title "$TAG" \
    --notes-file "$NOTES_FILE" \
    dist/release-assets/*
fi
```

不要自动 publish。维护者需要人工检查：

- 6 个 target 是否都有包；
- 文件名是否包含正确 target；
- `.sha256` 是否全部通过；
- macOS 是否签名、公证、staple；
- Windows 是否签名；
- release notes 是否正确；
- draft release 中是否没有旧产物。

## 3.6 完成标准

`release.yml` 成功的前提：

- tag 与 `Cargo.toml` 版本一致；
- 6 个平台包全部构建成功；
- 所有包都有 SHA-256；
- 所有包都来自同一个 PDFium revision；
- macOS / Windows 签名检查通过；
- 已创建或更新 draft release；
- 维护者人工确认后才点击 Publish。

---

# 总体执行顺序

```text
1. pdfium-refresh.yml
   每月/手动刷新 PDFium 预编译库 → 开 PR
                 ↓
2. ci.yml
   PR / push 验证源码和各平台编译 gate
                 ↓
3. release.yml
   打 tag → 消费已验证的预编译库 → 产出各平台包 → draft release
```

核心约束：**发版流程永远不重建 PDFium 源码；PDFium 只在刷新流程里重建一次，然后作为受控二进制依赖进入仓库。**
