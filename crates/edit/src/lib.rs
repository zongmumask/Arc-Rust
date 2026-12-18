//! Editing operations: objects, text, watermarks and reversible commands.

mod object_edit;
mod page_element;
mod text_edit;
mod watermark;
mod watermark_commands;

pub use page_element::{element_at, extract_page_elements, PageElement, PageElementKind};
pub use object_edit::{
    create_image, create_text, flip, matrix_for_rect, object_matrix, remove_object, reorder_object,
    rotate, scaled, transform_object, translated, ImageEdit, ObjectMatrix,
};
pub use text_edit::{
    apply_text_model, apply_text_model_and_generate_content, extract_text_model, paragraph_at,
    paragraph_caret_at, paragraphs_in, ParagraphSnapshot, TextEditSnapshot, TextModelCommand,
};
pub use watermark::{
    add_text_watermark, add_watermark, remove_watermark_by_guid, remove_watermarks,
    watermark_image, watermark_image_png, watermarks,
};
pub use watermark_commands::{
    apply_watermark, apply_watermark_group, remove_watermark, remove_watermark_group,
};
