use std::env;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo_root = manifest_dir.parent().unwrap().parent().unwrap();

    println!("cargo:rerun-if-env-changed=ARCPDF_PDFIUM_TARGET");
    println!("cargo:rerun-if-env-changed=ARCPDF_PDFIUM_ARTIFACT_DIR");
    println!(
        "cargo:rerun-if-changed={}",
        repo_root.join("pdfium/pdfium-revision.toml").display()
    );

    let target = env::var("ARCPDF_PDFIUM_TARGET").unwrap_or_else(|_| "macos_arm64".to_string());
    let rust_target = env::var("TARGET").unwrap_or_default();
    let artifact_root =
        env::var("ARCPDF_PDFIUM_ARTIFACT_DIR").unwrap_or_else(|_| "prebuilt/pdfium".to_string());
    let artifact_root = PathBuf::from(artifact_root);
    let artifact_root = if artifact_root.is_absolute() {
        artifact_root
    } else {
        repo_root.join(artifact_root)
    };
    let artifact_dir = artifact_root.join(&target);
    let include_dir = artifact_dir.join("include");
    // The artifact manifest records the per-target library name; Windows
    // static PDFium builds emit pdfium.lib, other platforms libpdfium.a.
    let manifest_path = artifact_dir.join("manifest.json");
    let lib_name: String = if manifest_path.exists() {
        let data: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&manifest_path).expect("read PDFium artifact manifest"),
        )
        .expect("parse PDFium artifact manifest");
        let recorded = data
            .get("artifacts")
            .and_then(|a| a.get("lib"))
            .and_then(|v| v.as_str())
            .unwrap_or("artifacts/pdfium/<target>/libpdfium.a");
        std::path::Path::new(recorded)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("libpdfium.a")
            .to_string()
    } else {
        "libpdfium.a".to_string()
    };
    let stem = lib_name
        .strip_prefix("lib")
        .and_then(|s| s.strip_suffix(".a"))
        .map(str::to_string)
        .unwrap_or_else(|| {
            lib_name
                .strip_suffix(".lib")
                .unwrap_or(&lib_name)
                .to_string()
        });
    let lib_path = artifact_dir.join(&lib_name);

    if !lib_path.exists() || !include_dir.exists() || !manifest_path.exists() {
        panic!(
            "PDFium artifacts for {} are missing at {}. Run pdfium-refresh.yml or set ARCPDF_PDFIUM_ARTIFACT_DIR",
            target,
            artifact_dir.display()
        );
    }

    let lib_dir = lib_path.parent().unwrap();
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=static={}", stem);
    if rust_target.contains("windows") {
        // MSVC links the C++ runtime through the CRT automatically.
        println!("cargo:rustc-link-lib=advapi32");
        println!("cargo:rustc-link-lib=user32");
        println!("cargo:rustc-link-lib=gdi32");
        println!("cargo:rustc-link-lib=winspool");
    } else if rust_target.contains("apple") {
        println!("cargo:rustc-link-lib=c++");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=AppKit");
    } else {
        // Linux PDFium artifacts ship Chromium's custom libc++ headers and
        // sources. Build the runtime with the same ABI namespace so the
        // extension and PDFium agree on every std:: type.
        let libcxx_root = artifact_dir.join("libcxx");
        if libcxx_root.join("src").is_dir() {
            let include = libcxx_root.join("include");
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

            let shim = generated.join("to_chars_shim.cpp");
            std::fs::write(
                &shim,
                r#"#include <charconv>
#include <cstddef>
#include <cstdio>
#include <system_error>

namespace std {
namespace __Cr {

to_chars_result to_chars(char* first, char* last, double value, chars_format fmt, int precision) {
  if (first == nullptr || last == nullptr || first >= last) {
    return {last, errc::value_too_large};
  }

  const std::size_t size = static_cast<std::size_t>(last - first);
  const int fmt_value = static_cast<int>(fmt);
  char conversion = 'e';
  if ((fmt_value & 0x4) != 0) {
    conversion = 'a';
  } else if ((fmt_value & 0x3) == 0x3) {
    conversion = 'g';
  } else if ((fmt_value & 0x2) != 0) {
    conversion = 'f';
  }

  int written;
  if (precision >= 0) {
    switch (conversion) {
      case 'a': written = ::snprintf(first, size, "%.*a", precision, value); break;
      case 'f': written = ::snprintf(first, size, "%.*f", precision, value); break;
      case 'g': written = ::snprintf(first, size, "%.*g", precision, value); break;
      default: written = ::snprintf(first, size, "%.*e", precision, value); break;
    }
  } else {
    switch (conversion) {
      case 'a': written = ::snprintf(first, size, "%a", value); break;
      case 'f': written = ::snprintf(first, size, "%f", value); break;
      case 'g': written = ::snprintf(first, size, "%g", value); break;
      default: written = ::snprintf(first, size, "%e", value); break;
    }
  }

  if (written < 0) {
    return {last, errc::invalid_argument};
  }
  if (static_cast<std::size_t>(written) >= size) {
    return {last, errc::value_too_large};
  }
  return {first + written, errc()};
}

} // namespace __Cr
} // namespace std
"#,
            )
            .expect("write to_chars shim");

            let src = libcxx_root.join("src");
            let sources = [
                "call_once.cpp",
                "chrono.cpp",
                "condition_variable.cpp",
                "condition_variable_destructor.cpp",
                "error_category.cpp",
                "exception.cpp",
                "fstream.cpp",
                "hash.cpp",
                "ios.cpp",
                "ios.instantiations.cpp",
                "iostream.cpp",
                "locale.cpp",
                "memory.cpp",
                "mutex.cpp",
                "mutex_destructor.cpp",
                "ostream.cpp",
                "stdexcept.cpp",
                "string.cpp",
                "system_error.cpp",
                "thread.cpp",
                "verbose_abort.cpp",
            ];
            let mut libcxx = cc::Build::new();
            libcxx
                .cpp(true)
                .std("c++23")
                .compiler("clang++-22")
                .flag("-nostdinc++")
                .flag(format!("-I{}", generated.display()))
                .flag(format!("-I{}", include.display()))
                .include(&src)
                .include(src.join("include"))
                .define("_LIBCPP_BUILDING_LIBRARY", None)
                .warnings(false);
            for source in sources {
                libcxx.file(src.join(source));
            }
            libcxx.file(shim);
            libcxx.compile("c++");
        }
        println!("cargo:rustc-link-lib=c++abi");
        println!("cargo:rustc-link-lib=unwind");
        println!("cargo:rustc-link-lib=pthread");
        println!("cargo:rustc-link-lib=dl");
        println!("cargo:rustc-link-lib=rt");
        println!("cargo:rustc-link-lib=m");
        if rust_target.contains("aarch64") {
            // PDFium's libyuv objects use SME compiler-rt helpers that GCC
            // does not provide. Link the Clang builtins explicitly.
            let builtins = "libclang_rt.builtins-aarch64.a";
            if let Ok(output) = std::process::Command::new("clang++-22")
                .arg(format!("-print-file-name={builtins}"))
                .output()
            {
                let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
                if path.is_file() {
                    if let Some(parent) = path.parent() {
                        println!("cargo:rustc-link-search=native={}", parent.display());
                    }
                    println!(
                        "cargo:rustc-link-lib=static={}",
                        builtins
                            .strip_prefix("lib")
                            .and_then(|name| name.strip_suffix(".a"))
                            .unwrap_or(builtins)
                    );
                }
            }
        }
    }

    // ArcPDFKit consumes the whole public PDFium C surface through the
    // ArcPDFium module. Bind the exported headers together so the Rust
    // kernel wrappers have the same API surface (text, doc, annotations,
    // forms, bookmark/link traversal, ...).
    for header in [
        "fpdfview.h",
        "fpdf_text.h",
        "fpdf_doc.h",
        "fpdf_annot.h",
        "fpdf_edit.h",
        "fpdf_formfill.h",
        "fpdf_searchex.h",
        "fpdf_ppo.h",
        "fpdf_save.h",
        "fpdf_catalog.h",
        "fpdf_transformpage.h",
    ] {
        println!(
            "cargo:rerun-if-changed={}",
            include_dir.join(header).display()
        );
    }

    let bindings = bindgen::Builder::default()
        .header(include_dir.join("fpdfview.h").to_string_lossy())
        .clang_arg("-include")
        .clang_arg(include_dir.join("fpdf_text.h").to_string_lossy())
        .clang_arg("-include")
        .clang_arg(include_dir.join("fpdf_doc.h").to_string_lossy())
        .clang_arg("-include")
        .clang_arg(include_dir.join("fpdf_annot.h").to_string_lossy())
        .clang_arg("-include")
        .clang_arg(include_dir.join("fpdf_edit.h").to_string_lossy())
        .clang_arg("-include")
        .clang_arg(include_dir.join("fpdf_formfill.h").to_string_lossy())
        .clang_arg("-include")
        .clang_arg(include_dir.join("fpdf_searchex.h").to_string_lossy())
        .clang_arg("-include")
        .clang_arg(include_dir.join("fpdf_ppo.h").to_string_lossy())
        .clang_arg("-include")
        .clang_arg(include_dir.join("fpdf_save.h").to_string_lossy())
        .clang_arg("-include")
        .clang_arg(include_dir.join("fpdf_catalog.h").to_string_lossy())
        .clang_arg("-include")
        .clang_arg(include_dir.join("fpdf_transformpage.h").to_string_lossy())
        .clang_arg(format!("-I{}", include_dir.display()))
        .allowlist_function("FPDF.*")
        .allowlist_function("FORM_.*")
        .allowlist_type("FPDF.*")
        .allowlist_type("FS_.*")
        .allowlist_var("FPDF.*")
        .allowlist_var("FORM_.*")
        .derive_debug(false)
        .layout_tests(false)
        .generate()
        .expect("failed to generate PDFium bindings");

    let out_path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("bindings.rs");
    bindings
        .write_to_file(out_path)
        .expect("failed to write bindings");
}
