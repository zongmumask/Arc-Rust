//! egui migration of the persistent Fill & Sign signature library.

use egui::{Color32, Context, Ui};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Signature {
    id: String,
    name: String,
    png: Vec<u8>,
}

pub struct SignatureLibrary {
    open: bool,
    signatures: Vec<Signature>,
    error: Option<String>,
}

impl Default for SignatureLibrary {
    fn default() -> Self {
        let mut library = Self {
            open: false,
            signatures: Vec::new(),
            error: None,
        };
        library.load();
        library
    }
}

impl SignatureLibrary {
    fn path() -> Option<PathBuf> {
        let home = std::env::var("HOME").ok()?;
        Some(PathBuf::from(home).join("Library/Application Support/Arc PDF/signatures.json"))
    }

    fn load(&mut self) {
        let Some(path) = Self::path() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        if let Ok(signatures) = serde_json::from_str::<Vec<Signature>>(&text) {
            self.signatures = signatures;
        }
    }

    fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(&self.signatures) {
            let _ = std::fs::write(path, text);
        }
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn ui(&mut self, ctx: &Context, on_place: impl FnMut(&str, &[u8])) {
        let mut on_place = on_place;
        let mut open = self.open;
        egui::Window::new("Signatures")
            .open(&mut open)
            .default_size([320.0, 360.0])
            .show(ctx, |ui| self.ui_content(ui, &mut on_place));
        self.open = open;
    }

    fn ui_content(&mut self, ui: &mut Ui, on_place: &mut impl FnMut(&str, &[u8])) {
        ui.horizontal(|ui| {
            if ui.button("Add Signature…").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Image", &["png", "jpg", "jpeg"])
                    .pick_file()
                {
                    match std::fs::read(&path) {
                        Ok(png) => {
                            let name = path
                                .file_stem()
                                .map(|stem| stem.to_string_lossy().into_owned())
                                .unwrap_or_else(|| "Signature".to_owned());
                            self.signatures.push(Signature {
                                id: format!("sig-{}", self.signatures.len()),
                                name,
                                png,
                            });
                            self.save();
                        }
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
            }
            ui.add_space(ui.available_width().max(0.0));
            if ui.button("Close").clicked() {
                self.open = false;
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(Color32::RED, error);
        }
        ui.separator();
        for signature in &self.signatures {
            ui.horizontal(|ui| {
                if ui.button(&signature.name).clicked() {
                    on_place(&signature.name, &signature.png);
                }
                ui.label(format!("{} bytes", signature.png.len()));
            });
        }
        if self.signatures.is_empty() {
            ui.label("No signatures saved yet.");
        }
    }
}
