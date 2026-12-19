//! Build the consumer-side PDFium extensions migrated from Arc-PDFium.
//!
//! The C++ sources use PDFium internal headers, so they compile against the
//! internal header mirror exported with the prebuilt artifact. No live
//! PDFium source checkout is required: consumers only need `artifacts/pdfium/<target>`.
//! HarfBuzz headers are part of that mirror; the HarfBuzz symbols are already
//! present in the PDFium archive (`harfbuzz.enabled = false` in the config).

use std::env;
use std::path::{Path, PathBuf};

fn repo_root(manifest_dir: &Path) -> PathBuf {
    manifest_dir
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = repo_root(&manifest_dir);
    let cpp_dir = manifest_dir.join("cpp");
    let include_dir = manifest_dir.join("include");
    let target = env::var("ARCPDF_PDFIUM_TARGET").unwrap_or_else(|_| "macos_arm64".into());
    let artifact_root =
        env::var("ARCPDF_PDFIUM_ARTIFACT_DIR").unwrap_or_else(|_| "prebuilt/pdfium".into());
    let artifact_root = PathBuf::from(artifact_root);
    let artifact_root = if artifact_root.is_absolute() {
        artifact_root
    } else {
        root.join(artifact_root)
    };
    let artifact_dir = artifact_root.join(&target);
    let internal_dir = artifact_dir.join("internal_headers");
    let public_dir = artifact_dir.join("include");
    let manifest_path = artifact_dir.join("manifest.json");
    let win32_compat = include_dir.join("win32_compat.h");

    println!("cargo:rerun-if-env-changed=ARCPDF_PDFIUM_TARGET");
    println!("cargo:rerun-if-env-changed=ARCPDF_PDFIUM_ARTIFACT_DIR");
    for path in [&cpp_dir, &include_dir, &manifest_path] {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    for dir in [&internal_dir, &public_dir] {
        if !dir.exists() {
            panic!(
                "PDFium header mirror {} is missing for {}. Run pdfium-refresh.yml or set ARCPDF_PDFIUM_ARTIFACT_DIR",
                dir.display(),
                target
            );
        }
    }

    // Verify the manifest records this internal mirror, so a stale artifact
    // cannot silently fall back to a live source checkout.
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&manifest_path).expect("read PDFium artifact manifest"),
    )
    .expect("parse PDFium artifact manifest");
    let recorded_dir = manifest["artifacts"]["internal_headers_dir"]
        .as_str()
        .unwrap_or_default();
    let relative = internal_dir
        .strip_prefix(&root)
        .unwrap_or(&internal_dir)
        .to_string_lossy()
        .replace('\\', "/");
    if recorded_dir != relative {
        panic!(
            "artifact manifest does not record internal header mirror: expected {}, got {}",
            relative, recorded_dir
        );
    }

    // Match the ArcPDFium podspec: gnu++20, system libc++, Apple frameworks.
    // Header order matters: extension headers take precedence, then the
    // exported internal mirror, then the public C headers.
    let mut build = cc::Build::new();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let msvc = target_env == "msvc";
    let linux = target_os == "linux";
    if linux && artifact_dir.join("libcxx/include/__config").is_file() {
        // Linux PDFium artifacts ship Chromium's custom libc++ headers and
        // static runtime. Use them so std:: types have the same ABI namespace.
        let libcxx_include = artifact_dir.join("libcxx/include");
        let generated = PathBuf::from(env::var("OUT_DIR").unwrap()).join("libcxx-include");
        std::fs::create_dir_all(&generated).expect("create generated libc++ include dir");
        std::fs::write(
            generated.join("__config_site"),
            r#"#ifndef _LIBCPP_CONFIG_SITE
#define _LIBCPP_CONFIG_SITE
#define _LIBCPP_ABI_NAMESPACE __Cr
#define _LIBCPP_ABI_NAMESPACE_LEN 3
#define _LIBCPP_ABI_VERSION 2
#define _LIBCPP_NO_ABI_TAG
#define _LIBCPP_DISABLE_VISIBILITY_ANNOTATIONS
#define _LIBCPP_HAS_VENDOR_AVAILABILITY_ANNOTATIONS 0
#define _LIBCPP_ABI_FORCE_ITANIUM 1
#define _LIBCPP_HAS_THREADS 1
#define _LIBCPP_HAS_MONOTONIC_CLOCK 1
#define _LIBCPP_HAS_THREAD_API_PTHREAD 1
#define _LIBCPP_HAS_FILESYSTEM 1
#define _LIBCPP_HAS_RANDOM_DEVICE 1
#define _LIBCPP_HAS_LOCALIZATION 1
#define _LIBCPP_HAS_UNICODE 1
#define _LIBCPP_HAS_WIDE_CHARACTERS 1
#define _LIBCPP_ASSERTION_SEMANTIC_DEFAULT _LIBCPP_ASSERTION_SEMANTIC_OBSERVE
#define _LIBCPP_HARDENING_MODE_DEFAULT _LIBCPP_HARDENING_MODE_NONE
#define _LIBCPP_VERBOSE_ABORT(...) ::std::__libcpp_verbose_abort(__VA_ARGS__)
#endif
"#,
        )
        .expect("write __config_site");
        std::fs::write(
            generated.join("__assertion_handler"),
            "#ifndef _LIBCPP___ASSERTION_HANDLER\n#define _LIBCPP___ASSERTION_HANDLER\n#include <__config>\n#include <__verbose_abort>\n#define _LIBCPP_ASSERTION_HANDLER(message) _LIBCPP_VERBOSE_ABORT(\"%s\", message)\n#endif\n",
        )
        .expect("write __assertion_handler");
        if env::var_os("CXX").is_none() {
            build.compiler("clang++-22");
        }
        build.flag("-nostdinc++");
        build.flag(format!("-I{}", generated.display()));
        build.flag(format!("-I{}", libcxx_include.display()));
        println!("cargo:rerun-if-changed={}", libcxx_include.display());
    }
    if msvc {
        // PDFium's internal headers require Clang: byteorder.h has an explicit
        // #error for cl.exe, and several headers use Clang/GNU inline asm.
        build.prefer_clang_cl_over_msvc(true);
        // Prebuilt PDFium libraries are compiled with /MT; clang-cl defaults
        // to /MD, which MSVC's linker rejects as a RuntimeLibrary mismatch.
        build.static_crt(true);
        // Match the Windows PDFium artifacts: UNICODE selects the W-suffixed
        // GDI aliases used by the mirrored headers, and NOMINMAX protects
        // std::min/std::max.
        build.define("UNICODE", None);
        build.define("_UNICODE", None);
        build.define("NOMINMAX", None);
        build.define("_CRT_SECURE_NO_WARNINGS", None);
        // Force the same macros before windows.h is first included by a source.
        build.flag(format!("/FI{}", win32_compat.display()));
        println!("cargo:rerun-if-changed={}", win32_compat.display());
        println!("cargo:rerun-if-env-changed=CC_PREFER_CLANG_CL_OVER_MSVC");
    }
    build
        .cpp(true)
        .std("c++20")
        .flag_if_supported("-fno-exceptions")
        .flag_if_supported("-fno-rtti")
        .include(&include_dir)
        .include(&internal_dir)
        .include(&public_dir)
        .include(internal_dir.join("third_party/freetype/src/include"))
        .include(internal_dir.join("third_party/harfbuzz/src/src"))
        .warnings(false);

    for entry in std::fs::read_dir(&cpp_dir).expect("read extension cpp dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().is_some_and(|ext| ext == "cpp") {
            // Linux PDFium archives already define CPDF_PageContentGenerator,
            // and rust-lld reports the extension's copy as duplicate symbols.
            // No extension API references this class; skip it there.
            if target_os == "linux"
                && path.file_name().and_then(|n| n.to_str())
                    == Some("cpdf_pagecontentgenerator.cpp")
            {
                continue;
            }
            build.file(path);
        }
    }
    build.compile("arc-pdfium-ext");

    if cfg!(target_os = "macos") || cfg!(target_os = "ios") {
        println!("cargo:rustc-link-lib=framework=CoreText");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
    } else if cfg!(target_os = "windows") {
        println!("cargo:rustc-link-lib=advapi32");
        println!("cargo:rustc-link-lib=user32");
        println!("cargo:rustc-link-lib=gdi32");
    } else {
        println!("cargo:rustc-link-lib=stdc++");
        println!("cargo:rustc-link-lib=pthread");
        println!("cargo:rustc-link-lib=dl");
    }

    // Bindgen the pure-C extension headers against public PDFium headers only;
    // internal C++ headers stay confined to the C++ build above.
    let headers: Vec<PathBuf> = std::fs::read_dir(&include_dir)
        .expect("read extension include dir")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.starts_with("fpdf") && (n.ends_with("_ext.h") || n == "fpdf_font_subset.h")
            })
        })
        .collect();

    let mut builder = bindgen::Builder::default()
        .clang_arg(format!("-I{}", include_dir.display()))
        .clang_arg(format!("-I{}", artifact_dir.join("include").display()))
        .allowlist_function("FPDF.*")
        .allowlist_type("FPDF.*")
        .allowlist_var("FPDF.*")
        .layout_tests(false)
        .derive_debug(false)
        .generate_comments(false);
    for header in headers {
        builder = builder.header(header.to_string_lossy());
    }
    let bindings = builder
        .generate()
        .expect("failed to generate extension bindings");
    bindings
        .write_to_file(PathBuf::from(env::var("OUT_DIR").unwrap()).join("bindings.rs"))
        .expect("failed to write extension bindings");
}
