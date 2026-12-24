use arc_pdf_model::{MarkupStyle, PageId, Rect, TextModel};

#[derive(Clone, Debug, PartialEq)]
pub struct WatermarkEdit {
    pub page: PageId,
    pub definition: arc_pdf_model::WatermarkDefinition,
}

impl WatermarkEdit {
    pub fn to_engine(&self) -> arc_pdfium::WatermarkSnapshot {
        arc_pdfium::WatermarkSnapshot {
            page: self.page,
            definition: self.definition.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextEdit {
    pub before: TextModel,
    pub after: TextModel,
}

impl TextEdit {
    pub fn page(&self) -> PageId {
        self.before.page
    }

    pub fn is_empty(&self) -> bool {
        self.before.page != self.after.page
            || !self.before.is_order_isomorphic()
            || !self.after.is_order_isomorphic()
            || self.before.semantic_string() == self.after.semantic_string()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum EditCommand {
    AddWatermark(Box<WatermarkEdit>),
    RemoveWatermark(PageId, String),
    AddWatermarkGroup(Vec<WatermarkEdit>),
    RemoveWatermarkGroup(Vec<WatermarkEdit>),
    EditText(Box<TextEdit>),
}

impl EditCommand {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::AddWatermark(edit) => edit.definition.id.is_empty(),
            Self::RemoveWatermark(_, guid) => guid.is_empty(),
            Self::AddWatermarkGroup(edits) | Self::RemoveWatermarkGroup(edits) => {
                edits.is_empty() || edits.iter().any(|edit| edit.definition.id.is_empty())
            }
            Self::EditText(edit) => edit.is_empty(),
        }
    }

    pub fn inverse(&self) -> Self {
        match self {
            Self::AddWatermark(edit) => {
                Self::RemoveWatermark(edit.page, edit.definition.id.clone())
            }
            Self::RemoveWatermark(page, guid) => Self::AddWatermark(Box::new(WatermarkEdit {
                page: *page,
                definition: arc_pdf_model::WatermarkDefinition {
                    id: guid.clone(),
                    text: Some(guid.clone()),
                    ..Default::default()
                },
            })),
            Self::AddWatermarkGroup(edits) => Self::RemoveWatermarkGroup(edits.clone()),
            Self::RemoveWatermarkGroup(edits) => Self::AddWatermarkGroup(edits.clone()),
            Self::EditText(edit) => Self::EditText(Box::new(TextEdit {
                before: edit.after.clone(),
                after: edit.before.clone(),
            })),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MarkupEdit {
    pub page: PageId,
    pub style: MarkupStyle,
    pub quads: Vec<Rect>,
}

impl MarkupEdit {
    pub fn is_empty(&self) -> bool {
        self.quads.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditSnapshot {
    pub generation: u64,
    pub content_generation: arc_pdf_model::ContentGeneration,
    pub annotation_count: usize,
    pub watermark_guids: Vec<String>,
    pub watermarks: Vec<arc_pdfium::WatermarkInfo>,
    pub watermark_pages: Vec<PageId>,
    pub watermark_sources: Vec<Option<Vec<u8>>>,
    pub can_undo: bool,
    pub can_redo: bool,
}
