// SPDX-License-Identifier: GPL-3.0-or-later

//! “Find and replace”, the last step of a new name, on the name without its
//! extension (PLAN.md 4.11, D60).

use regex::Regex;

#[derive(Clone, Debug)]
pub(crate) enum Replace {
    Text { find: String, with: String },
    Regex { find: Regex, with: String },
}

impl Replace {
    /// `None` when there is nothing to find; the error of a regular
    /// expression that is none.
    pub(crate) fn new(find: &str, with: &str, is_regex: bool) -> Result<Option<Self>, String> {
        if find.is_empty() {
            return Ok(None);
        }
        let with = with.to_owned();
        Ok(Some(if is_regex {
            let find = Regex::new(find).map_err(|e| e.to_string())?;
            Self::Regex { find, with }
        } else {
            let find = find.to_owned();
            Self::Text { find, with }
        }))
    }

    /// Every place of `stem` replaced; `$1` and `${name}` stand for the
    /// groups of a regular expression.
    pub(crate) fn apply(&self, stem: &str) -> String {
        match self {
            Self::Text { find, with } => stem.replace(find, with),
            Self::Regex { find, with } => find.replace_all(stem, with).into_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replaced(find: &str, with: &str, is_regex: bool, stem: &str) -> String {
        let replace = Replace::new(find, with, is_regex).unwrap().unwrap();
        replace.apply(stem)
    }

    #[test]
    fn a_text_is_replaced_everywhere_as_it_is() {
        assert_eq!(replaced("IMG_", "", false, "IMG_IMG_1234"), "1234");
        assert_eq!(replaced(".", "-", false, "a.b.c"), "a-b-c");
        assert_eq!(replaced("[0-9]", "x", false, "a1[0-9]"), "a1x");
        assert_eq!(replaced("a", "$0$1", false, "a"), "$0$1");
        // The case of letters counts.
        assert_eq!(replaced("img", "x", false, "IMG"), "IMG");
    }

    #[test]
    fn a_regular_expression_has_its_groups() {
        assert_eq!(replaced(r"^IMG_(\d+)$", "$1", true, "IMG_1234"), "1234");
        assert_eq!(
            replaced(r"(\d{4})-(\d\d)", "$2.$1", true, "2026-03 2025-01"),
            "03.2026 01.2025"
        );
        assert_eq!(
            replaced(r"(?P<n>\d+)", "<${n}>", true, "a1b22"),
            "a<1>b<22>"
        );
        assert_eq!(replaced(r"(?i)img", "x", true, "IMG"), "x");
        assert_eq!(replaced(r"ż+", "z", true, "żżółw"), "zółw");
    }

    #[test]
    fn nothing_to_find_is_no_replacement_and_a_bad_expression_an_error() {
        assert!(Replace::new("", "x", false).unwrap().is_none());
        assert!(Replace::new("", "x", true).unwrap().is_none());
        assert!(Replace::new("(", "x", false).unwrap().is_some());
        let error = Replace::new("(", "x", true).unwrap_err();
        assert!(error.contains("unclosed group"), "{error}");
    }
}
