//! doc comments, in the Rust style. `///` right above an item documents that item,
//! and `//!` at the top of a file documents the file. a block works too: `/** .. */`
//! above an item and `/*! .. */` at the top of the file, the same as their line forms.
//! all of these are ordinary comments for the compiler, so no program changes meaning;
//! the text is markdown, read straight from the source lines.

/// the text of one doc line with `marker` (`///` or `//!`), or None when the line is
/// not one. `////` (four slashes) is an ordinary comment, as in Rust
fn doc_text<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let rest = line.trim_start().strip_prefix(marker)?;
    if marker == "///" && rest.starts_with('/') {
        return None;
    }
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

/// true when the line opens a doc block with `opener` (`/**` or `/*!`). `/***` and `/**/`
/// are ordinary comments, as in Rust
fn opens_doc_block(line: &str, opener: &str) -> bool {
    let t = line.trim_start();
    t.starts_with(opener) && !t.starts_with("/***") && !t.starts_with("/**/") && !(opener == "/*!" && t.starts_with("/*!*"))
}

/// the markdown of a whole doc block: `raw` runs from the opening `/**` (or `/*!`) to the
/// closing `*/`. the opener and the closer go, and so does a leading `*` on each line, the
/// way doc blocks are usually written. blank lines at the ends are dropped
fn block_markdown(raw: &str, opener: &str) -> String {
    let s = raw.trim_start().strip_prefix(opener).unwrap_or(raw);
    let s = s.trim_end();
    let s = s.strip_suffix("*/").unwrap_or(s);
    let mut lines: Vec<&str> = s
        .split('\n')
        .map(|l| {
            let t = l.trim_start();
            match t.strip_prefix('*') {
                Some(rest) => rest.strip_prefix(' ').unwrap_or(rest),
                None => t,
            }
        })
        .collect();
    while lines.first().map_or(false, |l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().map_or(false, |l| l.trim().is_empty()) {
        lines.pop();
    }
    lines.join("\n").trim_end().to_string()
}

/// the doc of the declaration on `decl_line` (1-based), as markdown: the `/** .. */` block that
/// closes on the line right above it, or else the `///` lines right above. a blank line or any
/// other line in between ends the doc, so a comment that is not attached to the item is not shown
pub fn item_doc(text: &str, decl_line: usize) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let above_end = decl_line.saturating_sub(1).min(lines.len());
    if above_end == 0 {
        return None;
    }
    let last = above_end - 1;
    // a `/** .. */` block closing right above the item: its opener is the nearest `/*` line above
    if lines[last].trim_end().ends_with("*/") {
        let opener = (0..=last).rev().find(|&j| lines[j].trim_start().starts_with("/*"))?;
        if !opens_doc_block(lines[opener], "/**") {
            return None;
        }
        let md = block_markdown(&lines[opener..=last].join("\n"), "/**");
        return if md.is_empty() { None } else { Some(md) };
    }
    let mut found: Vec<&str> = Vec::new();
    for line in lines[..above_end].iter().rev() {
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

/// the doc of the file, as markdown: the `//!` lines at the top, or one `/*! .. */` block there.
/// blank lines and `#>` directives may come before them; the first line of anything else ends the scan
pub fn file_doc(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let mut found: Vec<&str> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if found.is_empty() && opens_doc_block(line, "/*!") {
            // the block runs to the first line that closes it
            let end = (i..lines.len()).find(|&k| {
                let part = if k == i { lines[k].trim_start().strip_prefix("/*!").unwrap_or("") } else { lines[k] };
                part.contains("*/")
            })?;
            let md = block_markdown(&lines[i..=end].join("\n"), "/*!");
            return if md.is_empty() { None } else { Some(md) };
        }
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

    #[test]
    fn a_doc_block_above_an_item_is_its_markdown() {
        let text = "/**\n * Adds two.\n *\n * - returns the sum\n */\nfn add() -> int { return 1 }\n";
        assert_eq!(item_doc(text, 6).as_deref(), Some("Adds two.\n\n- returns the sum"));
    }

    #[test]
    fn a_one_line_doc_block_works() {
        let text = "/** Adds two. */\nfn add() -> int { return 1 }\n";
        assert_eq!(item_doc(text, 2).as_deref(), Some("Adds two."));
    }

    #[test]
    fn an_ordinary_block_comment_is_not_a_doc() {
        let text = "/*\n * just a note\n */\nfn f() -> int { return 1 }\n";
        assert_eq!(item_doc(text, 4), None);
        let stars = "/***\n * not a doc\n */\nfn f() -> int { return 1 }\n";
        assert_eq!(item_doc(stars, 4), None);
    }

    #[test]
    fn a_block_doc_detaches_on_a_blank_line_like_the_line_form() {
        let text = "/** not for the function */\n\nfn f() -> int { return 1 }\n";
        assert_eq!(item_doc(text, 3), None);
    }

    #[test]
    fn file_doc_block_is_the_file_description() {
        let text = "#> safe-party\n\n/*!\n * Freight calculator.\n *\n * Prices by weight.\n */\n\nfn main() -> int { return 1 }\n";
        assert_eq!(file_doc(text).as_deref(), Some("Freight calculator.\n\nPrices by weight."));
    }

    #[test]
    fn an_ordinary_block_at_the_top_is_not_the_file_doc() {
        let text = "/*\n * a note\n */\nfn main() -> int { return 1 }\n";
        assert_eq!(file_doc(text), None);
    }
}
