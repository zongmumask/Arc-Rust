//! Prompt templates ported from Arc-AI-Core `Models/PromptTemplate.swift`.
//! Chip options, values and resolver semantics are preserved exactly.

use serde::{Deserialize, Serialize};

use crate::models::{AIResponseType, Language};

/// `ChipOption` — PromptTemplate.swift:13-23
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChipOption {
    pub title: String,
    pub value: String,
    #[serde(default)]
    pub is_page_range: bool,
}

impl ChipOption {
    pub fn new(title: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            value: value.into(),
            is_page_range: false,
        }
    }
}

/// `PromptChip` — PromptTemplate.swift:28-40
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptChip {
    pub selected_title: String,
    pub selected_value: String,
    pub placeholder: String,
    pub options: Vec<ChipOption>,
}

/// `TemplateSegment` — PromptTemplate.swift:45-48
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "lowercase")]
pub enum TemplateSegment {
    Text(String),
    Chip(PromptChip),
}

/// `PromptTemplate` — PromptTemplate.swift:53-68
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PromptTemplate {
    pub action: String,
    pub segments: Vec<TemplateSegment>,
    pub response_type: AIResponseType,
}

/// `SuggestedAction` action strings (AIChatPanelController.swift:55-62).
pub const ACTION_SUMMARIZE: &str = "summarize";
pub const ACTION_TRANSLATE: &str = "translate";
pub const ACTION_EXTRACT_TABLE: &str = "extract_table";
pub const ACTION_DIAGRAM: &str = "diagram";
pub const ACTION_OUTLINE: &str = "outline";
pub const ACTION_QUESTIONS: &str = "questions";

pub const SUGGESTED_ACTIONS: [&str; 6] = [
    ACTION_SUMMARIZE,
    ACTION_TRANSLATE,
    ACTION_EXTRACT_TABLE,
    ACTION_DIAGRAM,
    ACTION_OUTLINE,
    ACTION_QUESTIONS,
];

fn page_scope_options() -> Vec<ChipOption> {
    vec![
        ChipOption::new("All pages", "all_pages"),
        ChipOption {
            title: "Page range".into(),
            value: "page_range".into(),
            is_page_range: true,
        },
    ]
}

fn text_scope_options() -> Vec<ChipOption> {
    vec![
        ChipOption::new("Selected text", "selected_text"),
        ChipOption::new("All pages", "all_pages"),
        ChipOption {
            title: "Page range".into(),
            value: "page_range".into(),
            is_page_range: true,
        },
    ]
}

fn color_style_options() -> Vec<ChipOption> {
    vec![
        ChipOption::new("Classic color", "classic_color"),
        ChipOption::new("Shades of gray", "shades_of_gray"),
        ChipOption::new("Outline only", "outline_only"),
    ]
}

fn diagram_type_options() -> Vec<ChipOption> {
    vec![
        ChipOption::new("Mind Map", "mindmap"),
        ChipOption::new("Flowchart", "flowchart"),
        ChipOption::new("Sequence Diagram", "sequence"),
        ChipOption::new("Organization Chart", "orgchart"),
        ChipOption::new("Timeline", "timeline"),
    ]
}

fn question_count_options() -> Vec<ChipOption> {
    ["3", "5", "10", "15"]
        .iter()
        .map(|v| ChipOption::new(*v, *v))
        .collect()
}

fn language_options() -> Vec<ChipOption> {
    Language::ALL
        .iter()
        .map(|l| ChipOption::new(l.display_name(), l.language_code()))
        .collect()
}

fn chip(title: &str, value: &str, placeholder: &str, options: Vec<ChipOption>) -> TemplateSegment {
    TemplateSegment::Chip(PromptChip {
        selected_title: title.into(),
        selected_value: value.into(),
        placeholder: placeholder.into(),
        options,
    })
}

/// `PromptTemplateDefinitions` — PromptTemplate.swift:117-205
pub fn template_for(action: &str) -> Option<PromptTemplate> {
    let t = match action {
        ACTION_SUMMARIZE => PromptTemplate {
            action: action.into(),
            segments: vec![
                TemplateSegment::Text("Summarize ".into()),
                chip("All pages", "all_pages", "scope", page_scope_options()),
                TemplateSegment::Text(" of this document.".into()),
            ],
            response_type: AIResponseType::Chat,
        },
        ACTION_TRANSLATE => PromptTemplate {
            action: action.into(),
            segments: vec![
                TemplateSegment::Text("Translate ".into()),
                chip(
                    "Selected text",
                    "selected_text",
                    "scope",
                    text_scope_options(),
                ),
                TemplateSegment::Text(" to ".into()),
                chip("English", "en", "language", language_options()),
                TemplateSegment::Text(".".into()),
            ],
            response_type: AIResponseType::Chat,
        },
        ACTION_EXTRACT_TABLE => PromptTemplate {
            action: action.into(),
            segments: vec![
                TemplateSegment::Text("Extract all tables from ".into()),
                chip("All pages", "all_pages", "scope", page_scope_options()),
                TemplateSegment::Text(" of this document.".into()),
            ],
            response_type: AIResponseType::Table,
        },
        ACTION_DIAGRAM => PromptTemplate {
            action: action.into(),
            segments: vec![
                TemplateSegment::Text("Generate a ".into()),
                chip(
                    "Mind Map",
                    "mindmap",
                    "diagram_type",
                    diagram_type_options(),
                ),
                TemplateSegment::Text(" for ".into()),
                chip("All pages", "all_pages", "scope", page_scope_options()),
                TemplateSegment::Text(" with ".into()),
                chip(
                    "Classic color",
                    "classic_color",
                    "color_style",
                    color_style_options(),
                ),
                TemplateSegment::Text(".".into()),
            ],
            response_type: AIResponseType::Mindmap,
        },
        ACTION_OUTLINE => PromptTemplate {
            action: action.into(),
            segments: vec![
                TemplateSegment::Text("Generate an outline for ".into()),
                chip("All pages", "all_pages", "scope", page_scope_options()),
                TemplateSegment::Text(" of this document.".into()),
            ],
            response_type: AIResponseType::Outline,
        },
        ACTION_QUESTIONS => PromptTemplate {
            action: action.into(),
            segments: vec![
                TemplateSegment::Text("Suggest ".into()),
                chip("5", "5", "count", question_count_options()),
                TemplateSegment::Text(" questions about ".into()),
                chip("All pages", "all_pages", "scope", page_scope_options()),
                TemplateSegment::Text(".".into()),
            ],
            response_type: AIResponseType::Chat,
        },
        _ => return None,
    };
    Some(t)
}

/// Resolves the response type from a chip selection, mirroring
/// `responseTypeResolver` on the diagram template: only `diagram_type`
/// changes it; mindmap stays Mindmap, everything else becomes Diagram.
pub fn resolved_response_type(
    template: &PromptTemplate,
    values: &[(String, String)],
) -> AIResponseType {
    if template.action == ACTION_DIAGRAM {
        if let Some((_, value)) = values
            .iter()
            .find(|(placeholder, _)| placeholder == "diagram_type")
        {
            return if value == "mindmap" {
                AIResponseType::Mindmap
            } else {
                AIResponseType::Diagram
            };
        }
    }
    template.response_type
}

/// Resolves the template segments into the display text shown in the input box.
/// `page_range` chips render their extra page-range text instead of the option title.
pub fn display_text(template: &PromptTemplate) -> String {
    let mut out = String::new();
    for segment in &template.segments {
        match segment {
            TemplateSegment::Text(text) => out.push_str(text),
            TemplateSegment::Chip(chip) => out.push_str(&chip.selected_title),
        }
    }
    out
}

/// Resolves the detailed prompt sent to the model, substituting scope phrases.
/// Mirrors PromptTemplate.swift:227-353.
pub fn detailed_prompt(
    template: &PromptTemplate,
    values: &[(String, String)],
    page_range_text: Option<&str>,
) -> String {
    let mut out = String::new();
    for segment in &template.segments {
        match segment {
            TemplateSegment::Text(text) => out.push_str(text),
            TemplateSegment::Chip(chip) => {
                let value = values
                    .iter()
                    .find(|(placeholder, _)| placeholder == &chip.placeholder)
                    .map(|(_, v)| v.as_str())
                    .unwrap_or(&chip.selected_value);
                if value == "page_range" {
                    out.push_str(page_range_text.unwrap_or("selected pages"));
                } else {
                    out.push_str(
                        chip.options
                            .iter()
                            .find(|o| o.value == value)
                            .map(|o| o.title.as_str())
                            .unwrap_or(value),
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_six_templates_exist() {
        for action in SUGGESTED_ACTIONS {
            assert!(template_for(action).is_some(), "{action}");
        }
        assert!(template_for("unknown").is_none());
    }

    #[test]
    fn diagram_resolver_semantics() {
        let t = template_for(ACTION_DIAGRAM).unwrap();
        assert_eq!(
            resolved_response_type(&t, &[("diagram_type".into(), "mindmap".into())]),
            AIResponseType::Mindmap
        );
        assert_eq!(
            resolved_response_type(&t, &[("diagram_type".into(), "flowchart".into())]),
            AIResponseType::Diagram
        );
    }
}
