//! The slash menu of a page's body (D42, task 8.2): what typing `/` at the start of a line offers,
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
}

/// Every command, in the order an empty menu lists them.
pub const COMMANDS: &[BlockCommand] = &[
    BlockCommand {
        label: "Text",
        hint: "plain paragraph",
        keywords: &["paragraph", "plain", "p"],
        insert: "",
        caret_back: 0,
    },
    BlockCommand {
        label: "Heading 1",
        hint: "#",
        keywords: &["h1", "title", "heading"],
        insert: "# ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Heading 2",
        hint: "##",
        keywords: &["h2", "subtitle", "heading"],
        insert: "## ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Heading 3",
        hint: "###",
        keywords: &["h3", "heading"],
        insert: "### ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Bullet list",
        hint: "-",
        keywords: &["ul", "unordered", "list", "bullets"],
        insert: "- ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Numbered list",
        hint: "1.",
        keywords: &["ol", "ordered", "list", "numbers"],
        insert: "1. ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Task list",
        hint: "- [ ]",
        keywords: &["todo", "checkbox", "checklist", "tasks"],
        insert: "- [ ] ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Quote",
        hint: ">",
        keywords: &["blockquote", "cite"],
        insert: "> ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Table",
        hint: "| a | b |",
        keywords: &["grid", "columns", "rows"],
        insert: "| Column | Column |\n| --- | --- |\n| Cell | Cell |\n",
        caret_back: 0,
    },
    BlockCommand {
        label: "Note",
        hint: "> [!NOTE]",
        keywords: &["alert", "callout", "info"],
        insert: "> [!NOTE]\n> ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Tip",
        hint: "> [!TIP]",
        keywords: &["alert", "callout", "hint"],
        insert: "> [!TIP]\n> ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Important",
        hint: "> [!IMPORTANT]",
        keywords: &["alert", "callout"],
        insert: "> [!IMPORTANT]\n> ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Warning",
        hint: "> [!WARNING]",
        keywords: &["alert", "callout", "careful"],
        insert: "> [!WARNING]\n> ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Caution",
        hint: "> [!CAUTION]",
        keywords: &["alert", "callout", "danger"],
        insert: "> [!CAUTION]\n> ",
        caret_back: 0,
    },
    BlockCommand {
        label: "Code block",
        hint: "```",
        keywords: &["code", "snippet", "pre", "fence"],
        insert: "```\n\n```\n",
        caret_back: 5,
    },
    BlockCommand {
        label: "Divider",
        hint: "---",
        keywords: &["rule", "hr", "line", "separator"],
        insert: "---\n",
        caret_back: 0,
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
}

pub fn apply(trigger: &SlashTrigger, caret: usize, command: &BlockCommand) -> Edit {
    Edit {
        replace: trigger.start..caret,
        with: command.insert,
        caret: trigger.start + command.insert.len() - command.caret_back,
    }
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
}
