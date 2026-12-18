//! Per-document chat history, ported from Arc-AI-Core
//! `Services/AIChatHistoryStore.swift`. Dual cap: 40 in memory / 200 on disk,
//! 0.5s debounced writes, image data stripped before every write.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::models::{now_millis, AIMessage};

pub const MAX_MESSAGES_IN_MEMORY: usize = 40;
pub const MAX_MESSAGES_ON_DISK: usize = 200;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatHistoryFile {
    pub document_id: String,
    pub updated_at: i64,
    pub messages: Vec<AIMessage>,
}

/// Filesystem-safe document key: base64 of the standardized path with `/`,
/// `+`, `=` replaced/stripped (Document+ChatHistory.swift:9-32).
pub fn document_key(path: &str) -> String {
    let standardized = std::fs::canonicalize(path)
        .unwrap_or_else(|_| PathBuf::from(path))
        .to_string_lossy()
        .to_string();
    base64_encode(standardized.as_bytes())
        .replace('/', "_")
        .replace('+', "-")
        .replace('=', "")
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn strip_image_data(messages: &mut [AIMessage]) {
    for message in messages {
        message.image_base64 = None;
        message.image_mime_type = None;
    }
}

/// Disk-backed store. Writes are explicit (the host schedules the 0.5s debounce).
pub struct ChatHistoryStore {
    base_dir: PathBuf,
}

impl ChatHistoryStore {
    pub fn new(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }

    fn file_for(&self, document_id: &str) -> PathBuf {
        self.base_dir.join(format!("{document_id}.json"))
    }

    pub fn load(&self, document_id: &str) -> Vec<AIMessage> {
        let Ok(text) = std::fs::read_to_string(self.file_for(document_id)) else {
            return Vec::new();
        };
        let Ok(file) = serde_json::from_str::<ChatHistoryFile>(&text) else {
            return Vec::new();
        };
        let mut messages = file.messages;
        if messages.len() > MAX_MESSAGES_ON_DISK {
            let skip = messages.len() - MAX_MESSAGES_ON_DISK;
            messages.drain(..skip);
        }
        messages
    }

    pub fn save(&self, document_id: &str, messages: &[AIMessage]) {
        if self.base_dir != Path::new("") {
            let _ = std::fs::create_dir_all(&self.base_dir);
        }
        let mut stored: Vec<AIMessage> = messages.to_vec();
        strip_image_data(&mut stored);
        if stored.len() > MAX_MESSAGES_ON_DISK {
            let skip = stored.len() - MAX_MESSAGES_ON_DISK;
            stored.drain(..skip);
        }
        let file = ChatHistoryFile {
            document_id: document_id.to_string(),
            updated_at: now_millis(),
            messages: stored,
        };
        if let Ok(text) = serde_json::to_string_pretty(&file) {
            let tmp = self.file_for(document_id).with_extension("tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(tmp, self.file_for(document_id));
            }
        }
    }

    pub fn delete(&self, document_id: &str) {
        let _ = std::fs::remove_file(self.file_for(document_id));
    }

    /// Evict oldest documents beyond `max_documents` (AIChatHistoryStore:107-123).
    pub fn evict_if_needed(&self, max_documents: usize) {
        let Ok(entries) = std::fs::read_dir(&self.base_dir) else {
            return;
        };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
            .filter_map(|e| {
                e.metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .map(|t| (t, e.path()))
            })
            .collect();
        files.sort();
        while files.len() > max_documents {
            let (_, path) = files.remove(0);
            let _ = std::fs::remove_file(path);
        }
    }
}

/// In-memory multi-document history with the 40-message cap
/// (AIServiceManager.swift:59,80-96).
pub struct HistoryManager {
    pub current_document_id: String,
    pub messages: Vec<AIMessage>,
    cache: HashMap<String, Vec<AIMessage>>,
}

impl Default for HistoryManager {
    fn default() -> Self {
        Self::new()
    }
}

impl HistoryManager {
    pub fn new() -> Self {
        Self {
            current_document_id: String::new(),
            messages: Vec::new(),
            cache: HashMap::new(),
        }
    }

    pub fn switch_to_document(&mut self, id: &str, store: &ChatHistoryStore) {
        if self.current_document_id == id {
            return;
        }
        if !self.current_document_id.is_empty() {
            self.cache
                .insert(self.current_document_id.clone(), self.messages.clone());
        }
        self.current_document_id = id.to_string();
        let loaded = self.cache.remove(id).unwrap_or_else(|| store.load(id));
        self.messages = loaded
            .into_iter()
            .rev()
            .take(MAX_MESSAGES_IN_MEMORY)
            .rev()
            .collect();
    }

    pub fn append(&mut self, message: AIMessage, store: &ChatHistoryStore) {
        self.messages.push(message);
        if self.messages.len() > MAX_MESSAGES_IN_MEMORY {
            self.messages.remove(0);
        }
        self.flush(store);
    }

    pub fn remove_last(&mut self, store: &ChatHistoryStore) {
        self.messages.pop();
        self.flush(store);
    }

    pub fn clear(&mut self, store: &ChatHistoryStore) {
        self.messages.clear();
        store.delete(&self.current_document_id);
    }

    fn flush(&self, store: &ChatHistoryStore) {
        if !self.current_document_id.is_empty() {
            store.save(&self.current_document_id, &self.messages);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_key_is_filesystem_safe() {
        let key = document_key("/tmp/test.pdf");
        assert!(!key.contains('/'));
        assert!(!key.contains('+'));
        assert!(!key.contains('='));
    }

    #[test]
    fn base64_roundtrip_shape() {
        assert_eq!(base64_encode(b"f"), "Zg==");
    }
}
