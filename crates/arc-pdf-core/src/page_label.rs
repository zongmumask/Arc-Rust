//! Logical page labels, ported from ArcPDFKit `Models/PageLabel.swift`.
//!
//! Raw values match the `FPDFPAGELABEL_STYLE` C enum so ranges cross the FFI
//! boundary unchanged.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageLabelStyle {
    NoNumber = 0,
    Decimal = 1,
    UpperRoman = 2,
    LowerRoman = 3,
    UpperAlpha = 4,
    LowerAlpha = 5,
}

impl PageLabelStyle {
    /// Format a 1-based number exactly like PDFium's `GetLabelNumPortion`.
    pub fn format(self, number: i64) -> String {
        match self {
            Self::NoNumber => String::new(),
            Self::Decimal => number.to_string(),
            Self::UpperRoman => roman(number).to_uppercase(),
            Self::LowerRoman => roman(number),
            Self::UpperAlpha => letters(number).to_uppercase(),
            Self::LowerAlpha => letters(number),
        }
    }
}

fn roman(n: i64) -> String {
    const VALUES: [i64; 13] = [1000, 900, 500, 400, 100, 90, 50, 40, 10, 9, 5, 4, 1];
    const SYMBOLS: [&str; 13] = [
        "m", "cm", "d", "cd", "c", "xc", "l", "xl", "x", "ix", "v", "iv", "i",
    ];
    let mut n = n % 1_000_000;
    if n <= 0 {
        return String::new();
    }
    let mut out = String::new();
    for (value, symbol) in VALUES.into_iter().zip(SYMBOLS) {
        while n >= value {
            n -= value;
            out.push_str(symbol);
        }
    }
    out
}

fn letters(n: i64) -> String {
    if n == 0 {
        return String::new();
    }
    let zero_based = n - 1;
    let count = ((zero_based / 26 + 1) % 1000) as usize;
    let letter = (b'a' + (zero_based % 26) as u8) as char;
    std::iter::repeat_n(letter, count).collect()
}

/// A contiguous page-label range: pages `[first_index, next.first_index)`
/// share one numbering rule, with `start_number` numbering `first_index`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageLabelRange {
    pub first_index: usize,
    pub prefix: String,
    pub style: PageLabelStyle,
    pub start_number: i64,
}

impl PageLabelRange {
    pub fn new(
        first_index: usize,
        prefix: impl Into<String>,
        style: PageLabelStyle,
        start_number: i64,
    ) -> Self {
        Self {
            first_index,
            prefix: prefix.into(),
            style,
            start_number,
        }
    }

    /// `label = prefix + style(page_index - first_index + start_number)`.
    pub fn label(&self, index: usize) -> String {
        let n = index as i64 - self.first_index as i64 + self.start_number;
        format!("{}{}", self.prefix, self.style.format(n))
    }

    /// A plain decimal range starting at the physical page number equals no label.
    pub fn is_default(&self, index: usize) -> bool {
        self.style == PageLabelStyle::Decimal
            && self.first_index == index
            && self.start_number == index as i64 + 1
            && self.prefix.is_empty()
    }
}

/// Migrate label specs after pages move/delete. `old_to_new` maps an original
/// page index to its new position; removed pages have no entry. Ported from
/// ArcPDFKit `Document.rebasingPageLabels` so labels follow content.
pub fn rebasing_page_labels(
    ranges: &[PageLabelRange],
    old_page_count: usize,
    old_to_new: &std::collections::HashMap<usize, usize>,
) -> Vec<PageLabelRange> {
    #[derive(Clone)]
    struct Spec {
        new_index: usize,
        prefix: String,
        style: PageLabelStyle,
        suffix: i64,
    }

    let mut specs: Vec<Spec> = Vec::new();
    for (index, range) in ranges.iter().enumerate() {
        let next_first = ranges
            .get(index + 1)
            .map(|next| next.first_index)
            .unwrap_or(old_page_count);
        let limit = next_first.min(old_page_count);
        if range.first_index >= limit {
            continue;
        }
        for old in range.first_index..limit {
            if let Some(&new_index) = old_to_new.get(&old) {
                specs.push(Spec {
                    new_index,
                    prefix: range.prefix.clone(),
                    style: range.style,
                    suffix: old as i64 - range.first_index as i64 + range.start_number,
                });
            }
        }
    }
    specs.sort_by_key(|spec| spec.new_index);

    let mut result: Vec<PageLabelRange> = Vec::new();
    let mut previous: Option<&Spec> = None;
    for spec in &specs {
        let merge = previous.is_some_and(|prev| {
            spec.new_index == prev.new_index + 1
                && spec.prefix == prev.prefix
                && spec.style == prev.style
                && spec.suffix == prev.suffix + 1
        });
        if !merge {
            result.push(PageLabelRange::new(
                spec.new_index,
                spec.prefix.clone(),
                spec.style,
                spec.suffix,
            ));
        }
        previous = Some(spec);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_match_pdfium_semantics() {
        assert_eq!(PageLabelStyle::NoNumber.format(42), "");
        assert_eq!(PageLabelStyle::Decimal.format(42), "42");
        assert_eq!(PageLabelStyle::LowerRoman.format(4), "iv");
        assert_eq!(PageLabelStyle::UpperRoman.format(1994), "MCMXCIV");
        assert_eq!(PageLabelStyle::LowerAlpha.format(1), "a");
        assert_eq!(PageLabelStyle::LowerAlpha.format(27), "aa");
        assert_eq!(PageLabelStyle::UpperAlpha.format(27), "AA");
    }

    #[test]
    fn range_label_and_default() {
        let range = PageLabelRange::new(3, "Ch.", PageLabelStyle::LowerRoman, 1);
        assert_eq!(range.label(3), "Ch.i");
        assert_eq!(range.label(5), "Ch.iii");
        let plain = PageLabelRange::new(0, "", PageLabelStyle::Decimal, 1);
        assert!(plain.is_default(0));
        assert!(!range.is_default(3));
    }

    #[test]
    fn rebasing_follows_page_positions() {
        let ranges = vec![
            PageLabelRange::new(0, "", PageLabelStyle::Decimal, 1),
            PageLabelRange::new(2, "A-", PageLabelStyle::UpperAlpha, 1),
        ];
        let old_to_new = [(0, 1), (1, 0), (2, 2), (3, 3)].into_iter().collect();
        let result = rebasing_page_labels(&ranges, 4, &old_to_new);
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].first_index, 0);
        assert_eq!(result[0].start_number, 2);
        assert_eq!(result[2].first_index, 2);
        assert_eq!(result[2].prefix, "A-");
    }
}
