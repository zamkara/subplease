//! Parser and formatter for message catalogs.
//!
//! Format (UTF-8, one entry per line):
//!
//! ```text
//! # comment
//! key = single-line value with {placeholder}
//! long_key =
//!     | first line of a multi-line value
//!     | second line
//! ```
//!
//! Escapes inside values: `\n` (newline), `\t` (tab), `\\` (backslash).
//! Literal braces are written `{{` and `}}`. Leading and trailing spaces of
//! single-line values are trimmed; use a continuation block to keep
//! significant leading spaces.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A parsed catalog: message key to raw template.
#[derive(Debug, Default, Clone)]
pub struct Catalog {
    entries: BTreeMap<String, String>,
}

/// A problem found while parsing a catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogIssue {
    pub line: usize,
    pub problem: IssueKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueKind {
    MissingSeparator,
    InvalidKey(String),
    DuplicateKey(String),
    OrphanContinuation,
    EmptyValue(String),
    BadEscape(String),
    BadPlaceholder(String),
}

impl fmt::Display for CatalogIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {:?}", self.line, self.problem)
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.')
}

fn unescape(raw: &str) -> Result<String, String> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            other => return Err(format!("\\{}", other.map(String::from).unwrap_or_default())),
        }
    }
    Ok(out)
}

/// A template segment.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment<'a> {
    Text(&'a str),
    Brace(char),
    Placeholder(&'a str),
}

/// Split a template into literal text and `{name}` placeholders.
fn segments(template: &str) -> Result<Vec<Segment<'_>>, String> {
    let mut out = Vec::new();
    let mut rest = template;
    while !rest.is_empty() {
        let Some(pos) = rest.find(['{', '}']) else {
            out.push(Segment::Text(rest));
            break;
        };
        let (text, tail) = rest.split_at(pos);
        if !text.is_empty() {
            out.push(Segment::Text(text));
        }
        if let Some(after) = tail.strip_prefix("{{") {
            out.push(Segment::Brace('{'));
            rest = after;
        } else if let Some(after) = tail.strip_prefix("}}") {
            out.push(Segment::Brace('}'));
            rest = after;
        } else if let Some(after) = tail.strip_prefix('{') {
            let end = after.find('}').ok_or_else(|| tail.to_owned())?;
            let name = &after[..end];
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            {
                return Err(format!("{{{name}}}"));
            }
            out.push(Segment::Placeholder(name));
            rest = &after[end + 1..];
        } else {
            return Err(tail.chars().take(8).collect());
        }
    }
    Ok(out)
}

/// The placeholder names used by a template.
pub fn placeholders(template: &str) -> BTreeSet<String> {
    segments(template)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| match s {
            Segment::Placeholder(n) => Some(n.to_owned()),
            _ => None,
        })
        .collect()
}

/// Substitute named arguments. Unknown placeholders are kept verbatim so a
/// missing argument is visible instead of silently dropped.
pub fn render(template: &str, args: &[(&str, &dyn fmt::Display)]) -> String {
    let Ok(parts) = segments(template) else {
        return template.to_owned();
    };
    let mut out = String::with_capacity(template.len() + 16);
    for part in parts {
        match part {
            Segment::Text(t) => out.push_str(t),
            Segment::Brace(c) => out.push(c),
            Segment::Placeholder(name) => match args.iter().find(|(k, _)| *k == name) {
                Some((_, value)) => out.push_str(&value.to_string()),
                None => {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                }
            },
        }
    }
    out
}

impl Catalog {
    /// Parse leniently: valid entries are kept, and every problem is
    /// returned so tests and contributors can see it.
    pub fn parse(source: &str) -> (Self, Vec<CatalogIssue>) {
        let mut catalog = Self::default();
        let mut issues = Vec::new();
        let mut open: Option<(String, Vec<String>, usize)> = None;
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);

        let finish = |open: &mut Option<(String, Vec<String>, usize)>,
                      catalog: &mut Catalog,
                      issues: &mut Vec<CatalogIssue>| {
            if let Some((key, lines, line)) = open.take() {
                if lines.is_empty() {
                    issues.push(CatalogIssue {
                        line,
                        problem: IssueKind::EmptyValue(key),
                    });
                } else {
                    catalog.insert(key, &lines.join("\n"), line, issues);
                }
            }
        };

        for (index, raw) in source.lines().enumerate() {
            let line_no = index + 1;
            let trimmed = raw.trim_start();
            if let Some(cont) = trimmed.strip_prefix('|') {
                match open.as_mut() {
                    Some((_, lines, _)) => {
                        lines.push(cont.strip_prefix(' ').unwrap_or(cont).to_owned())
                    }
                    None => issues.push(CatalogIssue {
                        line: line_no,
                        problem: IssueKind::OrphanContinuation,
                    }),
                }
                continue;
            }
            finish(&mut open, &mut catalog, &mut issues);
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((key, value)) = raw.split_once('=') else {
                issues.push(CatalogIssue {
                    line: line_no,
                    problem: IssueKind::MissingSeparator,
                });
                continue;
            };
            let key = key.trim();
            if !valid_key(key) {
                issues.push(CatalogIssue {
                    line: line_no,
                    problem: IssueKind::InvalidKey(key.to_owned()),
                });
                continue;
            }
            let value = value.trim();
            if value.is_empty() {
                open = Some((key.to_owned(), Vec::new(), line_no));
            } else {
                catalog.insert(key.to_owned(), value, line_no, &mut issues);
            }
        }
        finish(&mut open, &mut catalog, &mut issues);
        (catalog, issues)
    }

    fn insert(&mut self, key: String, raw: &str, line: usize, issues: &mut Vec<CatalogIssue>) {
        let value = match unescape(raw) {
            Ok(v) => v,
            Err(bad) => {
                issues.push(CatalogIssue {
                    line,
                    problem: IssueKind::BadEscape(bad),
                });
                return;
            }
        };
        if let Err(bad) = segments(&value) {
            issues.push(CatalogIssue {
                line,
                problem: IssueKind::BadPlaceholder(bad),
            });
            return;
        }
        if self.entries.contains_key(&key) {
            issues.push(CatalogIssue {
                line,
                problem: IssueKind::DuplicateKey(key),
            });
            return;
        }
        self.entries.insert(key, value);
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_and_multiline_values() {
        let (c, issues) = Catalog::parse(
            "# comment\n\nhello = Hello, {name}!\nhelp =\n    | Usage:\n    |   subplease <path>\nnext = a\\nb \\\\ c\n",
        );
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(c.get("hello"), Some("Hello, {name}!"));
        assert_eq!(c.get("help"), Some("Usage:\n  subplease <path>"));
        assert_eq!(c.get("next"), Some("a\nb \\ c"));
    }

    #[test]
    fn reports_malformed_lines() {
        let (c, issues) = Catalog::parse(
            "no separator\nBad Key = x\nok = 1\nok = 2\n| orphan?\nesc = \\q\nph = {unclosed\nempty =\nbrace = }x\n",
        );
        assert_eq!(c.get("ok"), Some("1"));
        let kinds: Vec<_> = issues.iter().map(|i| (i.line, i.problem.clone())).collect();
        assert!(kinds.contains(&(1, IssueKind::MissingSeparator)));
        assert!(kinds.contains(&(2, IssueKind::InvalidKey("Bad Key".into()))));
        assert!(kinds.contains(&(4, IssueKind::DuplicateKey("ok".into()))));
        assert!(kinds.iter().any(|k| matches!(k.1, IssueKind::BadEscape(_))));
        assert!(
            kinds
                .iter()
                .any(|k| matches!(k.1, IssueKind::BadPlaceholder(_)))
        );
        assert!(
            kinds
                .iter()
                .any(|k| matches!(k.1, IssueKind::EmptyValue(_)))
        );
        assert_eq!(issues.len(), 8, "{issues:?}");
    }

    #[test]
    fn renders_placeholders_and_braces() {
        let n = 3;
        let s = render(
            "{{literal}} {count} files in {dir}",
            &[("count", &n), ("dir", &"a b")],
        );
        assert_eq!(s, "{literal} 3 files in a b");
        // Missing arguments stay visible rather than vanishing.
        assert_eq!(render("x {missing} y", &[]), "x {missing} y");
        // Argument values are never reinterpreted as templates.
        assert_eq!(render("{a}", &[("a", &"{b}")]), "{b}");
    }

    #[test]
    fn extracts_placeholders() {
        let names: Vec<_> = placeholders("{a} {{b}} {c_1}").into_iter().collect();
        assert_eq!(names, ["a", "c_1"]);
    }
}
