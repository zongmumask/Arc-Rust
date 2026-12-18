//! Engine façade for UI, CLI and C ABI adapters.

pub use arc_pdf_comment as comment;
pub use arc_pdf_edit as edit;
pub use arc_pdf_export as export;
pub use arc_pdf_fill_sign as fill_sign;
pub use arc_pdf_layer as layer;
pub use arc_pdf_ocr as ocr;
pub use arc_pdf_organize as organize;
pub use arc_pdf_outline as outline;
pub use arc_pdf_prepare_form as prepare_form;
pub use arc_pdf_search as search;

pub use arc_pdfium::{
    CommitData, CommitGate, CommitPayload, DeferredSession, DirtyState, Document, DocumentEditor,
    EngineError, PdfSession, PdfiumRuntime, PendingSession, Result, SaveOutcome,
};

// Transitional flat re-export so UI crates depend only on the engine façade.
pub use arc_pdfium::*;
pub use arc_pdf_ocr::{OcrRecognizer, OcrText, OcrTextBox, OcrTextSourceKind};
pub use arc_pdf_outline::{read_user_bookmarks, toggle_user_bookmark};

pub use arc_pdf_organize::{
    append_pages_from_path, delete_page, delete_pages, export_pages, insert_blank_page,
    insert_page, insert_pages_from_bytes, move_page, reorder_pages, rotate_page,
    set_page_rotation,
};

pub use arc_pdf_search::{search_page, TextMatch, TextSearchHit};

pub use arc_pdf_comment::{
    annotation_edit_at, annotation_snapshots, annotation_state_at, create_annotation,
    create_text_markup, move_ink_annotation, remove_annotation, remove_text_markup,
    update_annotation,
};
pub use arc_pdf_edit::{
    add_text_watermark, add_watermark, apply_text_model, apply_text_model_and_generate_content,
    apply_watermark, apply_watermark_group, create_image, create_text, extract_text_model,
    flip, matrix_for_rect, object_matrix, paragraph_at, paragraph_caret_at, paragraphs_in,
    remove_object, remove_watermark, remove_watermark_by_guid, remove_watermark_group,
    remove_watermarks, reorder_object, rotate, scaled, transform_object, translated,
    watermark_image, watermark_image_png, watermarks, element_at, extract_page_elements,
    ImageEdit, ObjectMatrix, PageElement, PageElementKind, ParagraphSnapshot, TextEditSnapshot,
    TextModelCommand,
};
pub use arc_pdf_fill_sign::{create_fill_sign, render_typed_signature};
