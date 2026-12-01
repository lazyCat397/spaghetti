//! doc comments, in the Rust style. `///` right above an item documents that item,
//! and `//!` at the top of a file documents the file. both are ordinary line comments
//! for the compiler, so no program changes meaning; the text is markdown, read
//! straight from the source lines.

/// the text of one doc line with `marker` (`///` or `//!`), or None when the line is
/// not one. `////` (four slashes) is an ordinary comment, as in Rust
fn doc_text<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let rest = line.trim_start().strip_prefix(marker)?;
    if marker == "///" && rest.starts_with('/') {
        return None;
    }
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

/// the `///` lines right above the declaration on `decl_line` (1-based), as markdown.
/// a blank line or any other line in between ends the doc, so a comment that is
/// not attached to the item is not shown
pub fn item_doc(text: &str, decl_line: usize) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let above = &lines[..decl_line.saturating_sub(1).min(lines.len())];
    let mut found: Vec<&str> = Vec::new();
    for line in above.iter().rev() {
        match doc_text(line, "///") {
            Some(t) => found.push(t),
            None => break,
        }
    }
    if found.is_empty() {
        return None;
    }
    found.reverse();
    Some(found.join("\n"))
}

/// the `//!` lines at the top of a file, as markdown. blank lines and `#>` directives
/// may come before them; the first line of anything else ends the scan
pub fn file_doc(text: &str) -> Option<String> {
    let mut found: Vec<&str> = Vec::new();
    for line in text.split('\n').map(|l| l.trim_end_matches('\r')) {
        let trimmed = line.trim();
        match doc_text(line, "//!") {
            Some(t) => found.push(t),
            None if found.is_empty() && (trimmed.is_empty() || trimmed.starts_with("#>")) => continue,
            None => break,
        }
    }
    if found.is_empty() {
        None
    } else {
        Some(found.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_doc_collects_the_lines_right_above_the_item() {
        let text = "/// Adds two.\n/// Returns the sum.\nfn add() -> int { return 1 }\n";
        assert_eq!(item_doc(text, 3).as_deref(), Some("Adds two.\nReturns the sum."));
    }

    #[test]
    fn a_blank_line_detaches_the_comment() {
        let text = "/// not for the function\n\nfn f() -> int { return 1 }\n";
        assert_eq!(item_doc(text, 3), None);
    }

    #[test]
    fn four_slashes_are_an_ordinary_comment() {
        let text = "//// just a note\nfn f() -> int { return 1 }\n";
        assert_eq!(item_doc(text, 2), None);
    }

    #[test]
    fn file_doc_reads_the_top_of_the_file_past_directives() {
        let text = "#> safe-party\n\n//! Freight calculator.\n//! Prices by weight.\n\nfn main() -> int { return 1 }\n";
        assert_eq!(file_doc(text).as_deref(), Some("Freight calculator.\nPrices by weight."));
    }

    #[test]
    fn code_before_the_file_doc_means_there_is_none() {
        let text = "let x = 1\n//! too late\n";
        assert_eq!(file_doc(text), None);
    }
}
