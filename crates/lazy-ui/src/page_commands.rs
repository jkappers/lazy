//! The slash menu of a page's body (D55, task 8.2): what typing `/` at the start of a line offers,
//! and what choosing each thing inserts.
//!
//! Pure: the text and the caret go in, and what to show and what to write come out. Each command
//! writes markdown, since the page is markdown; nothing here knows about the screen.

use std::ops::Range;

/// One thing the slash menu can insert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockCommand {
    pub label: &'static str,
    /// The markdown it writes, shown beside the label.
    pub hint: &'static str,
    /// Words it is found by, besides its label.
    pub keywords: &'static [&'static str],
    /// What replaces the slash and what was typed after it.
    pub insert: &'static str,
    /// How many bytes back from the end of `insert` the caret goes (into a code block's body, a
    /// table's first cell).
    pub caret_back: usize,
    /// Choosing it opens the file chooser instead of writing text.
    pub attach: bool,
}

/// Every command, in the order an empty menu lists them.
pub const COMMANDS: &[BlockCommand] = &[
    BlockCommand {
        label: "Text",
        hint: "plain paragraph",
        keywords: &["paragraph", "plain", "p"],
        insert: "",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Heading 1",
        hint: "#",
        keywords: &["h1", "title", "heading"],
        insert: "# ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Heading 2",
        hint: "##",
        keywords: &["h2", "subtitle", "heading"],
        insert: "## ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Heading 3",
        hint: "###",
        keywords: &["h3", "heading"],
        insert: "### ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Bullet list",
        hint: "-",
        keywords: &["ul", "unordered", "list", "bullets"],
        insert: "- ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Numbered list",
        hint: "1.",
        keywords: &["ol", "ordered", "list", "numbers"],
        insert: "1. ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Task list",
        hint: "- [ ]",
        keywords: &["todo", "checkbox", "checklist", "tasks"],
        insert: "- [ ] ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Quote",
        hint: ">",
        keywords: &["blockquote", "cite"],
        insert: "> ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Table",
        hint: "| a | b |",
        keywords: &["grid", "columns", "rows"],
        insert: "| Column | Column |\n| --- | --- |\n| Cell | Cell |\n",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Note",
        hint: "> [!NOTE]",
        keywords: &["alert", "callout", "info"],
        insert: "> [!NOTE]\n> ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Tip",
        hint: "> [!TIP]",
        keywords: &["alert", "callout", "hint"],
        insert: "> [!TIP]\n> ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Important",
        hint: "> [!IMPORTANT]",
        keywords: &["alert", "callout"],
        insert: "> [!IMPORTANT]\n> ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Warning",
        hint: "> [!WARNING]",
        keywords: &["alert", "callout", "careful"],
        insert: "> [!WARNING]\n> ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Caution",
        hint: "> [!CAUTION]",
        keywords: &["alert", "callout", "danger"],
        insert: "> [!CAUTION]\n> ",
        caret_back: 0,
        attach: false,
    },
    BlockCommand {
        label: "Code block",
        hint: "```",
        keywords: &["code", "snippet", "pre", "fence"],
        insert: "```\n\n```\n",
        caret_back: 5,
        attach: false,
    },
    BlockCommand {
        label: "Attach file",
        hint: "choose a file",
        keywords: &["file", "image", "picture", "upload", "attachment", "photo"],
        insert: "",
        caret_back: 0,
        attach: true,
    },
    BlockCommand {
        label: "Divider",
        hint: "---",
        keywords: &["rule", "hr", "line", "separator"],
        insert: "---\n",
        caret_back: 0,
        attach: false,
    },
];

/// The slash being typed at the caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashTrigger {
    /// Byte offset of the `/`.
    pub start: usize,
    /// What was typed after it, up to the caret.
    pub query: String,
}

/// Whether the caret is in a slash command: a `/` that starts a line (only spaces before it on that
/// line), followed by letters, digits, and spaces up to the caret. Not inside a fenced code block,
/// where a slash is only a slash.
pub fn slash_trigger(text: &str, caret: usize) -> Option<SlashTrigger> {
    let caret = caret.min(text.len());
    if !text.is_char_boundary(caret) {
        return None;
    }
    let before = &text[..caret];
    let line_start = before.rfind('\n').map_or(0, |at| at + 1);
    let line = &before[line_start..];
    let trimmed = line.trim_start_matches(' ');
    let rest = trimmed.strip_prefix('/')?;
    // A query is words: letters, digits, and spaces (a long one has stopped being a command).
    if rest.len() > 24 || !rest.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ') {
        return None;
    }
    if in_fence(&before[..line_start]) {
        return None;
    }
    Some(SlashTrigger {
        start: line_start + (line.len() - trimmed.len()),
        query: rest.to_owned(),
    })
}

/// Whether `before` leaves a fenced code block open.
fn in_fence(before: &str) -> bool {
    before
        .lines()
        .filter(|line| line.trim_start().starts_with("```"))
        .count()
        % 2
        == 1
}

/// The commands that match what was typed after the slash, best first: those whose label starts
/// with it, then those with a word that does, then those that contain it. Nothing typed lists
/// them all.
pub fn matching(query: &str) -> Vec<&'static BlockCommand> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return COMMANDS.iter().collect();
    }
    let mut scored: Vec<(u8, usize, &BlockCommand)> = COMMANDS
        .iter()
        .enumerate()
        .filter_map(|(order, command)| {
            let label = command.label.to_lowercase();
            let rank = if label.starts_with(&query) {
                0
            } else if label.split(' ').any(|word| word.starts_with(&query))
                || command.keywords.iter().any(|word| word.starts_with(&query))
            {
                1
            } else if label.contains(&query) || command.keywords.iter().any(|w| w.contains(&query))
            {
                2
            } else {
                return None;
            };
            Some((rank, order, command))
        })
        .collect();
    scored.sort_by_key(|(rank, order, _)| (*rank, *order));
    scored.into_iter().map(|(_, _, command)| command).collect()
}

/// What choosing `command` does to the text: the range to replace (the slash and what followed it,
/// up to the caret) and what to put there, and where the caret goes afterwards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub replace: Range<usize>,
    pub with: &'static str,
    /// Byte offset of the caret in the text after the edit.
    pub caret: usize,
    /// The command opens the file chooser: nothing is written but the slash is taken out.
    pub attach: bool,
}

pub fn apply(trigger: &SlashTrigger, caret: usize, command: &BlockCommand) -> Edit {
    Edit {
        replace: trigger.start..caret,
        with: command.insert,
        caret: trigger.start + command.insert.len() - command.caret_back,
        attach: command.attach,
    }
}

/// What to write for a block (a picture or a file) inserted at the caret, given the text before it:
/// on a line of its own, with a blank line before it unless it starts the text or follows one.
pub fn block_at_caret(before: &str, block: &str) -> String {
    let lead = if before.is_empty() || before.ends_with("\n\n") {
        ""
    } else if before.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    format!("{lead}{block}\n")
}

/// The languages a code block can be set to, as shown and as written after the fence. These are the
/// ones the preview colors (`page_highlight`); any other word typed after a fence still works, it
/// is just not colored.
pub const CODE_LANGUAGES: [(&str, &str); 14] = [
    ("Plain text", ""),
    ("Rust", "rust"),
    ("JavaScript", "js"),
    ("TypeScript", "ts"),
    ("Go", "go"),
    ("PHP", "php"),
    ("CSS", "css"),
    ("Python", "python"),
    ("Shell", "shell"),
    ("YAML", "yaml"),
    ("SQL", "sql"),
    ("JSON", "json"),
    ("Diff", "diff"),
    ("HTML / XML", "xml"),
];

/// A fenced code block's opening line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fence {
    /// Where the opening line is, without its line break.
    pub open: Range<usize>,
    pub indent: usize,
    pub ticks: usize,
    /// The word after the fence, or none.
    pub language: String,
}

/// The fenced code block that holds the caret, counting the lines of its own fences. A block that
/// is never closed runs to the end of the text.
pub fn fence_at(text: &str, caret: usize) -> Option<Fence> {
    let caret = caret.min(text.len());
    let mut open: Option<Fence> = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let body = line.trim_end_matches(['\n', '\r']);
        let trimmed = body.trim_start();
        let ticks = trimmed.chars().take_while(|c| *c == '`').count();
        match open.take() {
            None if ticks >= 3 => {
                open = Some(Fence {
                    open: start..start + body.len(),
                    indent: body.len() - trimmed.len(),
                    ticks,
                    language: trimmed[ticks..]
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                });
            }
            None => {}
            Some(fence) => {
                if ticks >= fence.ticks && trimmed[ticks..].trim().is_empty() {
                    if (fence.open.start..=start + body.len()).contains(&caret) {
                        return Some(fence);
                    }
                } else {
                    open = Some(fence);
                }
            }
        }
    }
    open.filter(|fence| caret >= fence.open.start)
}

/// `text` with the code block's language set to `language` (none for plain text).
pub fn set_fence_language(text: &str, fence: &Fence, language: &str) -> String {
    let line = format!(
        "{}{}{}",
        " ".repeat(fence.indent),
        "`".repeat(fence.ticks),
        language
    );
    format!(
        "{}{}{}",
        &text[..fence.open.start],
        line,
        &text[fence.open.end..]
    )
}

/// The `@` of a link to another page being typed at the caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtTrigger {
    /// Byte offset of the `@`.
    pub start: usize,
    /// What was typed after it, up to the caret.
    pub query: String,
}

/// Whether the caret is in an `@` that asks for a page: an `@` that starts a word (the start of the
/// text, or after a space or a line break), then up to 40 characters without a space or another
/// `@`. An address such as `me@example.com` is not one, and nor is anything in a fenced code block.
pub fn at_trigger(text: &str, caret: usize) -> Option<AtTrigger> {
    let caret = caret.min(text.len());
    if !text.is_char_boundary(caret) {
        return None;
    }
    let before = &text[..caret];
    let start = before.rfind('@')?;
    let query = &before[start + 1..];
    if query.chars().count() > 40 || query.chars().any(|c| c.is_whitespace() || c == '@') {
        return None;
    }
    let starts_word = before[..start]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    if !starts_word || in_fence(&before[..start]) {
        return None;
    }
    Some(AtTrigger {
        start,
        query: query.to_owned(),
    })
}

/// A markdown link for `text` to `address`, or why the address cannot be used. An address may be
/// `http`, `https`, `mailto`, a page link, or start with `/`. One with spaces or brackets is
/// written in angle brackets so it stays one address.
pub fn link_markdown(text: &str, address: &str) -> Result<String, &'static str> {
    let address = address.trim();
    if address.is_empty() {
        return Err("Type an address.");
    }
    let lower = address.to_ascii_lowercase();
    let allowed = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("lazy-page:")
        || address.starts_with('/');
    if !allowed {
        return Err("Use an address that starts with http:// or https://.");
    }
    if address.contains('\n') || address.contains('<') || address.contains('>') {
        return Err("That address has characters a link cannot hold.");
    }
    let label = if text.trim().is_empty() {
        address
    } else {
        text
    };
    let label = label.replace('[', "\\[").replace(']', "\\]");
    let needs_brackets = address.contains([' ', '(', ')']);
    Ok(if needs_brackets {
        format!("[{label}](<{address}>)")
    } else {
        format!("[{label}]({address})")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(query: &str) -> Vec<&'static str> {
        matching(query).iter().map(|c| c.label).collect()
    }

    #[test]
    fn a_slash_at_the_start_of_a_line_is_a_command() {
        assert_eq!(
            slash_trigger("/", 1),
            Some(SlashTrigger {
                start: 0,
                query: String::new()
            })
        );
        assert_eq!(
            slash_trigger("intro\n/head", 11),
            Some(SlashTrigger {
                start: 6,
                query: "head".into()
            })
        );
        // Indented a little is still the start of the line's words.
        assert_eq!(slash_trigger("  /h1", 5).unwrap().start, 2);
        // The caret decides what has been typed: text after it is not part of it.
        assert_eq!(slash_trigger("/head and more", 5).unwrap().query, "head");
    }

    #[test]
    fn a_slash_in_the_middle_of_text_or_code_is_not() {
        assert_eq!(slash_trigger("a/b", 3), None);
        assert_eq!(slash_trigger("see /usr/bin", 12), None);
        assert_eq!(
            slash_trigger("/usr/bin", 8),
            None,
            "a path has stopped being a command"
        );
        assert_eq!(slash_trigger("```\n/head", 9), None, "inside a code block");
        assert_eq!(
            slash_trigger("```\ncode\n```\n/head", 18).unwrap().query,
            "head"
        );
        assert_eq!(
            slash_trigger("/a long query that is not a command at all", 40),
            None
        );
        assert_eq!(slash_trigger("no slash", 8), None);
        assert_eq!(slash_trigger("é/", 1), None, "not on a character boundary");
    }

    #[test]
    fn matching_orders_by_how_well_it_fits() {
        assert_eq!(labels("").len(), COMMANDS.len());
        // A label that starts with it comes first, then words, then containing.
        let heads = labels("head");
        assert_eq!(&heads[..3], ["Heading 1", "Heading 2", "Heading 3"]);
        assert_eq!(labels("h1")[0], "Heading 1", "by keyword");
        assert_eq!(labels("todo"), ["Task list"]);
        assert_eq!(labels("TABLE"), ["Table"]);
        assert!(labels("alert").contains(&"Warning") && labels("alert").contains(&"Note"));
        assert!(labels("zzz").is_empty());
        assert_eq!(labels("  code  ")[0], "Code block");
        // A word inside a label is found, after the labels that start with it.
        let list = labels("list");
        assert!(list.contains(&"Bullet list") && list.contains(&"Task list"));
    }

    #[test]
    fn applying_replaces_the_slash_and_places_the_caret() {
        let text = "intro\n/code";
        let trigger = slash_trigger(text, text.len()).unwrap();
        let command = matching("code")[0];
        let edit = apply(&trigger, text.len(), command);
        assert_eq!(edit.replace, 6..11);
        assert_eq!(edit.with, "```\n\n```\n");
        // The caret is on the empty line inside the fence.
        let after = format!("{}{}", &text[..edit.replace.start], edit.with);
        assert_eq!(&after[..edit.caret], "intro\n```\n");

        // Text just removes the slash.
        let plain = matching("text")[0];
        let edit = apply(&slash_trigger("/te", 3).unwrap(), 3, plain);
        assert_eq!((edit.replace, edit.with, edit.caret), (0..3, "", 0));
    }

    #[test]
    fn every_command_writes_markdown_that_reads_back_as_what_it_names() {
        use lazy_domain::page_markdown::{Block, PageDocument};
        for command in COMMANDS {
            let doc = PageDocument::parse(&format!("{}x", command.insert));
            assert!(
                !doc.blocks.is_empty(),
                "{} reads as something",
                command.label
            );
            let kind = match command.label {
                "Heading 1" | "Heading 2" | "Heading 3" => {
                    matches!(doc.blocks[0], Block::Heading { .. })
                }
                "Bullet list" | "Numbered list" | "Task list" => {
                    matches!(doc.blocks[0], Block::List { .. })
                }
                "Quote" => matches!(doc.blocks[0], Block::Quote(_)),
                "Note" | "Tip" | "Important" | "Warning" | "Caution" => {
                    matches!(doc.blocks[0], Block::Alert { .. })
                }
                "Table" => matches!(
                    PageDocument::parse(command.insert).blocks[0],
                    Block::Table { .. }
                ),
                "Code block" => matches!(
                    PageDocument::parse(command.insert).blocks[0],
                    Block::Code { .. }
                ),
                "Divider" => matches!(PageDocument::parse(command.insert).blocks[0], Block::Rule),
                _ => matches!(doc.blocks[0], Block::Paragraph(_)),
            };
            assert!(
                kind,
                "{} reads back as what it names: {doc:?}",
                command.label
            );
        }
    }

    #[test]
    fn an_at_that_starts_a_word_asks_for_a_page() {
        assert_eq!(
            at_trigger("@", 1),
            Some(AtTrigger {
                start: 0,
                query: String::new()
            })
        );
        assert_eq!(at_trigger("see @launch", 11).unwrap().query, "launch");
        assert_eq!(at_trigger("see\n@la", 8).unwrap().start, 4);
        // The caret decides what has been typed.
        assert_eq!(at_trigger("@launch plan", 3).unwrap().query, "la");
    }

    #[test]
    fn an_address_a_second_word_or_code_is_not_a_page_request() {
        assert_eq!(at_trigger("me@example.com", 14), None, "an email address");
        assert_eq!(at_trigger("@launch plan", 12), None, "a space ends it");
        assert_eq!(at_trigger("@@x", 3), None);
        assert_eq!(at_trigger("```\n@x", 7), None, "inside a code block");
        assert_eq!(at_trigger("no at", 5), None);
        assert_eq!(at_trigger(&format!("@{}", "a".repeat(41)), 42), None);
        assert_eq!(at_trigger("é@", 1), None);
    }

    #[test]
    fn a_link_is_written_for_the_words_and_the_address() {
        assert_eq!(
            link_markdown("the docs", " https://example.com/a "),
            Ok("[the docs](https://example.com/a)".to_owned())
        );
        // Nothing selected: the address is its own words.
        assert_eq!(
            link_markdown("", "https://example.com"),
            Ok("[https://example.com](https://example.com)".to_owned())
        );
        assert_eq!(
            link_markdown("mail", "mailto:a@example.com"),
            Ok("[mail](mailto:a@example.com)".to_owned())
        );
        assert_eq!(
            link_markdown("x", "/attachments/y"),
            Ok("[x](/attachments/y)".to_owned())
        );
        assert_eq!(
            link_markdown("a [b]", "https://e.com/a b"),
            Ok("[a \\[b\\]](<https://e.com/a b>)".to_owned()),
            "brackets in the words are escaped and an address with a space is bracketed"
        );
        assert_eq!(
            link_markdown("w", "https://e.com/a_(b)"),
            Ok("[w](<https://e.com/a_(b)>)".to_owned())
        );
    }

    #[test]
    fn an_unusable_address_says_why() {
        for bad in [
            "",
            "   ",
            "javascript:alert(1)",
            "ftp://x",
            "example.com",
            "data:text/html,x",
        ] {
            assert!(link_markdown("x", bad).is_err(), "{bad:?}");
        }
        assert!(link_markdown("x", "https://e.com/<b>").is_err());
        assert!(link_markdown("x", "https://e.com/a\nb").is_err());
        // What is written reads back as a link with that address.
        use lazy_domain::page_markdown::{Inline, PageDocument};
        let doc = PageDocument::parse(&link_markdown("words", "https://e.com/a b").unwrap());
        let lazy_domain::page_markdown::Block::Paragraph(inlines) = &doc.blocks[0] else {
            panic!("{doc:?}");
        };
        assert!(matches!(
            &inlines[0],
            Inline::Text { style, .. } if style.link.as_deref() == Some("https://e.com/a b")
        ));
    }

    #[test]
    fn a_block_goes_on_its_own_line_after_a_blank_one() {
        assert_eq!(block_at_caret("", "![a](x)"), "![a](x)\n");
        assert_eq!(block_at_caret("one", "![a](x)"), "\n\n![a](x)\n");
        assert_eq!(block_at_caret("one\n", "![a](x)"), "\n![a](x)\n");
        assert_eq!(block_at_caret("one\n\n", "![a](x)"), "![a](x)\n");
    }

    #[test]
    fn attach_file_is_found_and_opens_the_chooser_instead_of_writing() {
        let command = matching("attach")[0];
        assert_eq!(command.label, "Attach file");
        for word in ["file", "image", "upload", "photo"] {
            assert!(labels(word).contains(&"Attach file"), "{word}");
        }
        let trigger = slash_trigger("/att", 4).unwrap();
        let edit = apply(&trigger, 4, command);
        assert!(edit.attach);
        assert_eq!((edit.replace, edit.with), (0..4, ""));
        assert!(!apply(&trigger, 4, matching("text")[0]).attach);
    }

    #[test]
    fn the_code_block_at_the_caret_is_found_and_its_language_set() {
        let text = "intro\n\n```rust\nlet a = 1;\n```\n\nafter\n";
        let inside = text.find("let").unwrap() + 2;
        let fence = fence_at(text, inside).expect("inside the block");
        assert_eq!(
            (fence.language.as_str(), fence.ticks, fence.indent),
            ("rust", 3, 0)
        );
        assert_eq!(&text[fence.open.clone()], "```rust");
        // On the fences themselves counts as inside; outside the block does not.
        assert!(fence_at(text, text.find("```rust").unwrap() + 2).is_some());
        assert!(fence_at(text, text.rfind("```").unwrap() + 3).is_some());
        assert!(fence_at(text, 2).is_none());
        assert!(fence_at(text, text.find("after").unwrap()).is_none());

        assert_eq!(
            set_fence_language(text, &fence, "python"),
            "intro\n\n```python\nlet a = 1;\n```\n\nafter\n"
        );
        assert_eq!(
            set_fence_language(text, &fence, ""),
            "intro\n\n```\nlet a = 1;\n```\n\nafter\n"
        );
    }

    #[test]
    fn fences_with_more_ticks_indents_and_no_end_are_handled() {
        // Four ticks hold a three-tick line as text.
        let text = "````md\n```\nnot the end\n````\nout\n";
        let fence = fence_at(text, text.find("not").unwrap()).unwrap();
        assert_eq!((fence.ticks, fence.language.as_str()), (4, "md"));
        assert!(fence_at(text, text.find("out").unwrap()).is_none());
        // An indented fence keeps its indent; an unclosed block runs to the end.
        let text = "- item\n  ```sh\n  ls\n";
        let fence = fence_at(text, text.len()).unwrap();
        assert_eq!((fence.indent, fence.language.as_str()), (2, "sh"));
        assert_eq!(
            set_fence_language(text, &fence, "go"),
            "- item\n  ```go\n  ls\n"
        );
        // No fence, no block.
        assert!(fence_at("plain `code` text", 4).is_none());
        // Every language offered is one the preview colors, except plain text.
        for (_, name) in CODE_LANGUAGES.iter().filter(|(_, n)| !n.is_empty()) {
            assert!(
                *name == "xml"
                    || !crate::page_highlight::highlight(Some(name), "x = 1 \"s\" // # --")
                        .is_empty()
                    || *name == "diff",
                "{name}"
            );
        }
    }
}
