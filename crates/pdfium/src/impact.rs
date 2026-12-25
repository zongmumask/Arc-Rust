use arc_pdf_model::PageId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Full,
    Content,
    Comments,
    Form,
    Links,
    Metadata,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AffectedPages {
    All,
    Pages(Vec<PageId>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditImpact {
    pub scope: Scope,
    pub pages: AffectedPages,
}

impl EditImpact {
    pub fn full() -> Self {
        Self {
            scope: Scope::Full,
            pages: AffectedPages::All,
        }
    }

    pub fn all(scope: Scope) -> Self {
        Self {
            scope,
            pages: AffectedPages::All,
        }
    }

    pub fn page(scope: Scope, page: PageId) -> Self {
        Self {
            scope,
            pages: AffectedPages::Pages(vec![page]),
        }
    }

    pub fn pages(scope: Scope, pages: impl IntoIterator<Item = PageId>) -> Self {
        let mut collected: Vec<PageId> = pages.into_iter().collect();
        collected.sort_by_key(|page| page.0);
        collected.dedup();
        if collected.is_empty() {
            Self {
                scope,
                pages: AffectedPages::All,
            }
        } else {
            Self {
                scope,
                pages: AffectedPages::Pages(collected),
            }
        }
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    pub fn affected_pages(&self) -> &AffectedPages {
        &self.pages
    }

    pub fn page_list(&self) -> Option<&[PageId]> {
        match &self.pages {
            AffectedPages::All => None,
            AffectedPages::Pages(pages) => Some(pages),
        }
    }

    pub fn affects_annotations(&self) -> bool {
        matches!(
            self.scope,
            Scope::Full | Scope::Comments | Scope::Form | Scope::Links
        )
    }

    pub fn affects_content(&self) -> bool {
        matches!(self.scope, Scope::Full | Scope::Content)
    }

    pub fn affects_structure(&self) -> bool {
        matches!(self.scope, Scope::Full | Scope::Metadata)
    }

    pub fn advances_generation(&self) -> bool {
        matches!(self.scope, Scope::Full | Scope::Content | Scope::Metadata)
    }

    pub fn merge(&self, other: &EditImpact) -> Self {
        let scope = if self.scope == other.scope {
            self.scope
        } else {
            Scope::Full
        };
        let pages = match (&self.pages, &other.pages) {
            (AffectedPages::All, _) | (_, AffectedPages::All) => AffectedPages::All,
            (AffectedPages::Pages(left), AffectedPages::Pages(right)) => {
                let mut merged = left.clone();
                merged.extend(right.iter().copied());
                merged.sort_by_key(|page| page.0);
                merged.dedup();
                AffectedPages::Pages(merged)
            }
        };
        Self { scope, pages }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_single_scope_and_degrades_mixed_scope_to_full() {
        let a = EditImpact::page(Scope::Comments, PageId(0));
        let b = EditImpact::page(Scope::Comments, PageId(2));
        let merged = a.merge(&b);
        assert_eq!(merged.scope, Scope::Comments);
        assert_eq!(
            merged.pages,
            AffectedPages::Pages(vec![PageId(0), PageId(2)])
        );

        let mixed = a.merge(&EditImpact::page(Scope::Content, PageId(1)));
        assert_eq!(mixed.scope, Scope::Full);
        assert_eq!(
            mixed.pages,
            AffectedPages::Pages(vec![PageId(0), PageId(1)])
        );

        let all = a.merge(&EditImpact::all(Scope::Comments));
        assert_eq!(all.pages, AffectedPages::All);
    }

    #[test]
    fn scope_flags_match_dirty_and_generation_mapping() {
        assert!(EditImpact::page(Scope::Content, PageId(0)).affects_content());
        assert!(EditImpact::page(Scope::Content, PageId(0)).advances_generation());
        assert!(!EditImpact::page(Scope::Comments, PageId(0)).advances_generation());
        assert!(EditImpact::page(Scope::Comments, PageId(0)).affects_annotations());
        assert!(EditImpact::page(Scope::Form, PageId(0)).affects_annotations());
        assert!(!EditImpact::page(Scope::Form, PageId(0)).advances_generation());
        assert!(EditImpact::page(Scope::Metadata, PageId(0)).affects_structure());
        assert!(EditImpact::page(Scope::Metadata, PageId(0)).advances_generation());
    }
}
