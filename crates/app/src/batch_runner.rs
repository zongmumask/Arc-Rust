//! Batch task execution for the egui batch window.

use crate::batch_window::BatchTask;
use arc_pdf_worker::PdfiumActor;
use std::path::{Path, PathBuf};

pub fn run(task: BatchTask, paths: Vec<PathBuf>) -> String {
    if paths.is_empty() {
        return "No files selected".to_owned();
    }
    match task {
        BatchTask::Ocr => run_ocr(&paths),
        BatchTask::Merge => run_merge(&paths),
        BatchTask::Watermark => {
            "Watermark tasks run from Tools ▸ Watermark on the active document".to_owned()
        }
    }
}

fn output_path(default_name: &str, filter: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_file_name(default_name)
        .add_filter(filter, &["pdf"])
        .save_file()
}

fn run_merge(paths: &[PathBuf]) -> String {
    let Some(output) = output_path("merged.pdf", "PDF") else {
        return "Merge cancelled".to_owned();
    };
    let result = std::thread::spawn({
        let paths = paths.to_vec();
        let output = output.clone();
        move || -> Result<(), String> {
            let first = PdfiumActor::spawn_thread();
            let rx = first.open(&paths[0]);
            match futures::executor::block_on(rx) {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => return Err(error.to_string()),
                Err(error) => return Err(error.to_string()),
            }
            for path in paths.iter().skip(1) {
                let actor = PdfiumActor::spawn_thread();
                let rx = actor.open(&path);
                match futures::executor::block_on(rx) {
                    Ok(Ok(info)) => {
                        let rx = actor.export_pages((0..info.page_count).collect());
                        let bytes = match futures::executor::block_on(rx) {
                            Ok(Ok(bytes)) => bytes,
                            Ok(Err(error)) => return Err(error.to_string()),
                            Err(error) => return Err(error.to_string()),
                        };
                        let rx = first.append_pages(path, usize::MAX);
                        let _ = futures::executor::block_on(rx);
                        let rx = first.insert_pages_from_bytes(bytes, usize::MAX, info.page_count);
                        match futures::executor::block_on(rx) {
                            Ok(Ok(_)) => {}
                            Ok(Err(error)) => return Err(error.to_string()),
                            Err(error) => return Err(error.to_string()),
                        }
                    }
                    Ok(Err(error)) => return Err(error.to_string()),
                    Err(error) => return Err(error.to_string()),
                }
            }
            let rx = first.save(&output, Vec::new());
            match futures::executor::block_on(rx) {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(error)) => Err(error.to_string()),
                Err(error) => Err(error.to_string()),
            }
        }
    })
    .join();

    match result {
        Ok(Ok(())) => format!("Merged {} files into {}", paths.len(), output.display()),
        Ok(Err(error)) => format!("Merge failed: {error}"),
        Err(_) => "Merge worker panicked".to_owned(),
    }
}

fn run_ocr(paths: &[PathBuf]) -> String {
    let Some(output) = output_path("ocr.txt", "Text") else {
        return "OCR cancelled".to_owned();
    };
    let result = std::thread::spawn({
        let paths = paths.to_vec();
        let output = output.clone();
        move || -> Result<(), String> {
            let mut all = String::new();
            for path in paths {
                let actor = PdfiumActor::spawn_thread();
                let rx = actor.open(&path);
                match futures::executor::block_on(rx) {
                    Ok(Ok(info)) => {
                        for page in 0..info.page_count {
                            let rx = actor.extract_text(arc_pdf_model::PageId(page as u32));
                            match futures::executor::block_on(rx) {
                                Ok(Ok(model)) => {
                                    all.push_str(&format!("--- {} page {} ---\n", path.display(), page + 1));
                                    for character in model.characters {
                                        all.push_str(&character.semantic_text);
                                    }
                                    all.push('\n');
                                }
                                Ok(Err(error)) => return Err(error.to_string()),
                                Err(error) => return Err(error.to_string()),
                            }
                        }
                    }
                    Ok(Err(error)) => return Err(error.to_string()),
                    Err(error) => return Err(error.to_string()),
                }
            }
            std::fs::write(&output, all).map_err(|error| error.to_string())
        }
    })
    .join();

    match result {
        Ok(Ok(())) => format!("Extracted text from {} files to {}", paths.len(), output.display()),
        Ok(Err(error)) => format!("OCR failed: {error}"),
        Err(_) => "OCR worker panicked".to_owned(),
    }
}

fn _assert_path(_: &Path) {}
