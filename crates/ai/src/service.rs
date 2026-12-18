//! Prompt construction and request dispatch, ported from Arc-AI-Core
//! `Services/AIServiceManager.swift:675-824`. The message order is
//! behaviourally significant: the context carrier must be LAST so the
//! system+history prefix stays byte-stable for provider caches.

use crate::error::{AIError, Result};
use crate::models::{AIMessage, AIMessageRole, AIResponseType, Language, PDFContext};

/// System prompt read-only policy (AIServiceManager.swift:767-782).
pub const READ_ONLY_POLICY: &str = "You may only read and understand the document. \
You must refuse requests to edit, annotate, add bookmarks, insert/delete/rotate pages, or save the document. \
When the user asks to change the document, give exactly one in-app path using the referenced operation. \
Never recommend external software.";

fn task_guidance(response_type: Option<AIResponseType>) -> &'static str {
    match response_type {
        Some(AIResponseType::Outline) => {
            "Use the get_page_text tool to locate the correct page for each section of the outline."
        }
        Some(AIResponseType::Table) => {
            "Output only Markdown tables with consistent column counts; if none are found, say so."
        }
        Some(AIResponseType::Mindmap) | Some(AIResponseType::Diagram) => {
            "Output a nested Markdown list representing the diagram."
        }
        Some(AIResponseType::Chat) | None => "",
    }
}

/// Build the ordered system messages. Mirrors AIServiceManager.swift:758-814.
pub fn build_system_messages(
    document_title: Option<&str>,
    response_type: Option<AIResponseType>,
    language: Option<Language>,
    user_facts: Option<&str>,
) -> Vec<AIMessage> {
    let mut messages = Vec::new();

    // 1. System prompt: document title + read-only policy + task guidance.
    let mut system = String::new();
    if let Some(title) = document_title {
        system.push_str(&format!("Document: {title}\n"));
    }
    system.push_str(READ_ONLY_POLICY);
    let guidance = task_guidance(response_type);
    if !guidance.is_empty() {
        system.push('\n');
        system.push_str(guidance);
    }
    messages.push(AIMessage::new(AIMessageRole::System, system));

    // 2. Language instruction: "You must respond in X (code). Do not use any other language..."
    if let Some(language) = language {
        messages.push(AIMessage::new(
            AIMessageRole::System,
            format!(
                "You must respond in {} ({}). Do not use any other language.",
                language.display_name(),
                language.language_code()
            ),
        ));
    }

    // 3. User facts system fragment (AIUserFactsStore.systemFragment()).
    if let Some(facts) = user_facts {
        if !facts.is_empty() {
            messages.push(AIMessage::new(AIMessageRole::System, facts));
        }
    }

    messages
}

/// Prune conversation history to a token budget, newest-first
/// (AIServiceManager.swift:707-738). `charsPerToken = 1.3` from
/// AIDocumentProcessor.swift:54.
pub fn prune_history(history: &[AIMessage], budget_tokens: usize) -> Vec<AIMessage> {
    let budget_chars = (budget_tokens as f32 * 1.3) as usize;
    let mut total = 0usize;
    let mut kept = Vec::new();
    for message in history.iter().rev() {
        let len = message.content.chars().count();
        if total + len > budget_chars {
            break;
        }
        total += len;
        kept.push(message.clone());
    }
    kept.reverse();
    kept
}

/// Build the trailing, non-persisted context carrier. MUST be the last message
/// (AIServiceManager.swift:715-719,742-755).
pub fn context_carrier(context: &PDFContext) -> Option<AIMessage> {
    let mut lines = Vec::new();
    if let Some(title) = &context.document_title {
        lines.push(format!("Document: {title}"));
    }
    if let Some(page) = context.page_number {
        lines.push(format!("Current page: {page}"));
    }
    if let Some(selected) = &context.selected_text {
        if !selected.is_empty() {
            lines.push(format!("Selected text:\n{selected}"));
        }
    } else if let Some(surrounding) = &context.context_string {
        let truncated: String = surrounding.chars().take(2000).collect();
        lines.push(format!("Surrounding text:\n{truncated}"));
    }
    if lines.is_empty() {
        None
    } else {
        Some(AIMessage::new(AIMessageRole::User, lines.join("\n")))
    }
}

/// Assemble the full message list sent to the provider.
pub fn build_request_messages(
    system: &[AIMessage],
    history: &[AIMessage],
    new_message: Option<AIMessage>,
    context: Option<&PDFContext>,
) -> Vec<AIMessage> {
    let mut messages = system.to_vec();
    messages.extend(prune_history(history, 50_000));
    if let Some(message) = new_message {
        messages.push(message);
    }
    if let Some(carrier) = context.and_then(context_carrier) {
        messages.push(carrier);
    }
    messages
}

/// Central service state; request dispatch is delegated to `provider::send_message_stream`.
pub struct AIService {
    pub enabled: bool,
    pub provider: crate::models::AIProviderType,
    pub model: String,
    pub response_language: Option<Language>,
    pub user_facts: Option<String>,
}

impl Default for AIService {
    fn default() -> Self {
        Self::new()
    }
}

impl AIService {
    pub fn new() -> Self {
        Self {
            enabled: false,
            provider: crate::models::AIProviderType::Openai,
            model: "gpt-5.2".into(),
            response_language: None,
            user_facts: None,
        }
    }

    pub fn system_messages(
        &self,
        document_title: Option<&str>,
        response_type: Option<AIResponseType>,
    ) -> Vec<AIMessage> {
        build_system_messages(
            document_title,
            response_type,
            self.response_language,
            self.user_facts.as_deref(),
        )
    }

    pub fn ensure_configured(&self, api_key: &str) -> Result<()> {
        if api_key.is_empty() {
            return Err(AIError::NoProviderConfigured);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_carrier_is_last() {
        let system = build_system_messages(
            Some("Doc"),
            Some(AIResponseType::Chat),
            Some(Language::English),
            None,
        );
        let history = vec![AIMessage::new(AIMessageRole::User, "hi")];
        let context = PDFContext {
            page_number: Some(3),
            selected_text: Some("select".into()),
            ..Default::default()
        };
        let messages = build_request_messages(
            &system,
            &history,
            Some(AIMessage::new(AIMessageRole::User, "q")),
            Some(&context),
        );
        assert_eq!(
            messages.last().unwrap().content,
            context_carrier(&context).unwrap().content
        );
        assert_eq!(messages[0].role, AIMessageRole::System);
    }

    #[test]
    fn read_only_policy_present() {
        let system = build_system_messages(None, None, None, None);
        assert!(system[0].content.contains("refuse requests to edit"));
    }
}
