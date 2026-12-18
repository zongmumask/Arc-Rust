//! Lightweight dependency-direction checks for the workspace.

use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("..")
        .join("..");
    let mut failures = Vec::new();

    let forbidden: &[(&str, &[&str])] = &[
        ("model", &["gpui", "arc-pdfium", "arc-pdf-worker"]),
        ("pdfium", &["gpui", "arc-pdf-canvas", "arc-pdf-shell"]),
        ("render", &["gpui", "arc-pdfium", "arc-pdf-worker"]),
        (
            "worker",
            &[
                "arc-pdf-canvas",
                "arc-pdf-shell",
                "arc-pdf-navigation",
                "arc-pdf-library",
                "arc-pdf-shell",
            ],
        ),
        (
            "engine",
            &[
                "gpui",
                "arc-pdf-canvas",
                "arc-pdf-shell",
                "arc-pdf-navigation",
                "arc-pdf-library",
            ],
        ),
        ("canvas", &["arc-pdf-shell"]),
        ("navigation", &["arc-pdf-shell"]),
        ("library", &["arc-pdf-shell"]),
    ];

    for (dir, banned) in forbidden {
        let manifest = root.join("crates").join(dir).join("Cargo.toml");
        let Ok(text) = fs::read_to_string(manifest) else {
            continue;
        };
        for dep in *banned {
            if text.contains(&format!("{dep} = {{")) {
                failures.push(format!("{dir} must not depend on {dep}"));
            }
        }
    }

    if failures.is_empty() {
        println!("layering ok");
    } else {
        for failure in failures {
            eprintln!("{failure}");
        }
        std::process::exit(1);
    }
}
