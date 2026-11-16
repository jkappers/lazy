//! The markdown of a page, read into blocks (D55).
//!
//! Pages are written in standard markdown (CommonMark with GitHub's tables, task lists,
//! strikethrough, and alerts), not the Slack-style syntax of messages. [`PageDocument::parse`]
//! never fails: whatever the text, it yields blocks a view can draw. The text stays the truth;
//! the blocks are read from it each time and never written back.
//!
//! Limits keep a hostile or accidental page from costing a view more than it can afford: blocks
//! nested deeper than [`MAX_DEPTH`] are folded into their parent, and reading stops after
//! [`MAX_BLOCKS`] blocks.

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

/// Deepest nesting of quotes, lists, and the like that is kept; deeper content joins its parent.
pub const MAX_DEPTH: usize = 16;
/// Most blocks read from one page, counting nested ones.
pub const MAX_BLOCKS: usize = 20_000;

/// A page, as blocks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PageDocument {
    pub blocks: Vec<Block>,
    /// The page held more than [`MAX_BLOCKS`] blocks and the rest was left out.
    pub truncated: bool,
}

/// One of GitHub's five alert kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

/// How a table column's text is aligned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    /// Levels 1 to 6.
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Quote(Vec<Block>),
    Alert {
        kind: AlertKind,
        blocks: Vec<Block>,
    },
    List {
        /// The number the first item has, for an ordered list.
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    Code {
        language: Option<String>,
        text: String,
    },
    Table {
        align: Vec<Align>,
        head: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Rule,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListItem {
    /// `Some(done)` for a task list item.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

/// How the text of an inline run is drawn.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// Where the run links to, if it does.
    pub link: Option<String>,
}

/// Where a picture sits and how wide it is, kept in the image's address as `#a=right&w=50`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageLayout {
    pub align: ImageAlign,
    /// Percent of the page's width: 25, 50, 75, or 100.
    pub width: u8,
}

impl Default for ImageLayout {
    fn default() -> Self {
        Self {
            align: ImageAlign::Left,
            width: 100,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text {
        text: String,
        style: Style,
    },
    Image {
        url: String,
        alt: String,
        layout: ImageLayout,
    },
    LineBreak,
}

impl ImageLayout {
    /// Splits `#a=...&w=...` off an image address: the address without it, and the layout it
    /// named (the default for what it did not name or named wrongly).
    pub fn split(url: &str) -> (&str, Self) {
        let Some((base, fragment)) = url.split_once('#') else {
            return (url, Self::default());
        };
        let mut layout = Self::default();
        for pair in fragment.split('&') {
            match pair.split_once('=') {
                Some(("a", "left")) => layout.align = ImageAlign::Left,
                Some(("a", "center")) => layout.align = ImageAlign::Center,
                Some(("a", "right")) => layout.align = ImageAlign::Right,
                Some(("w", width)) => {
                    if let Ok(width @ (25 | 50 | 75 | 100)) = width.parse::<u8>() {
                        layout.width = width;
                    }
                }
                _ => {}
            }
        }
        (base, layout)
    }

    /// The fragment that records this layout, empty for the default.
    pub fn fragment(&self) -> String {
        let mut parts = Vec::new();
        match self.align {
            ImageAlign::Left => {}
            ImageAlign::Center => parts.push("a=center".to_owned()),
            ImageAlign::Right => parts.push("a=right".to_owned()),
        }
        if self.width != 100 {
            parts.push(format!("w={}", self.width));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("#{}", parts.join("&"))
        }
    }
}

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_GFM
}

/// A container being filled while its events arrive.
enum Open {
    Quote(Vec<Block>),
    Alert(AlertKind, Vec<Block>),
    List(Option<u64>, Vec<ListItem>),
    Item(ListItem),
    Paragraph(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    Code(Option<String>, String),
    Table(Vec<Align>, Vec<Vec<Inline>>, Vec<Vec<Vec<Inline>>>),
    TableRow(Vec<Vec<Inline>>),
    Cell(Vec<Inline>),
    /// A container left out because it is nested too deeply: its content joins the parent.
    Folded,
}

struct Reader {
    stack: Vec<Open>,
    root: Vec<Block>,
    style: Style,
    /// Active emphasis, so ending one restores what was outside it.
    styles: Vec<Style>,
    /// Alt text of an image being read, with its address.
    image: Option<(String, String)>,
    blocks: usize,
    truncated: bool,
    in_head: bool,
    head: Vec<Vec<Inline>>,
}

impl PageDocument {
    /// Reads `markdown` into blocks. Never fails.
    pub fn parse(markdown: &str) -> Self {
        let mut reader = Reader {
            stack: Vec::new(),
            root: Vec::new(),
            style: Style::default(),
            styles: Vec::new(),
            image: None,
            blocks: 0,
            truncated: false,
            in_head: false,
            head: Vec::new(),
        };
        for event in Parser::new_ext(markdown, options()) {
            if reader.truncated {
                break;
            }
            reader.event(event);
        }
        // Whatever is still open (only if reading stopped early) closes where it is.
        while !reader.stack.is_empty() {
            reader.close();
        }
        Self {
            blocks: reader.root,
            truncated: reader.truncated,
        }
    }

    /// All the words of the page without the markup, one block's text after another, separated
    /// by newlines. What a person sees, so a quote taken from the markdown can be found in it.
    pub fn plain_text(&self) -> String {
        fn inlines(items: &[Inline], out: &mut String) {
            for item in items {
                match item {
                    Inline::Text { text, .. } => out.push_str(text),
                    Inline::Image { alt, .. } => out.push_str(alt),
                    Inline::LineBreak => out.push('\n'),
                }
            }
        }
        fn blocks(items: &[Block], out: &mut Vec<String>) {
            for block in items {
                match block {
                    Block::Paragraph(i) | Block::Heading { inlines: i, .. } => {
                        let mut line = String::new();
                        inlines(i, &mut line);
                        out.push(line);
                    }
                    Block::Quote(inner) | Block::Alert { blocks: inner, .. } => blocks(inner, out),
                    Block::List { items, .. } => {
                        for item in items {
                            blocks(&item.blocks, out);
                        }
                    }
                    Block::Code { text, .. } => out.push(text.clone()),
                    Block::Table { head, rows, .. } => {
                        for row in std::iter::once(head).chain(rows.iter()) {
                            let mut line = String::new();
                            for (n, cell) in row.iter().enumerate() {
                                if n > 0 {
                                    line.push('\t');
                                }
                                inlines(cell, &mut line);
                            }
                            out.push(line);
                        }
                    }
                    Block::Rule => {}
                }
            }
        }
        let mut lines = Vec::new();
        blocks(&self.blocks, &mut lines);
        lines.join("\n")
    }

    /// The text of the first heading or, failing that, the first paragraph, for a title when
    /// the page has none. Empty when there is neither.
    pub fn first_line(&self) -> String {
        fn text(inlines: &[Inline]) -> String {
            inlines
                .iter()
                .map(|inline| match inline {
                    Inline::Text { text, .. } => text.as_str(),
                    Inline::Image { alt, .. } => alt.as_str(),
                    Inline::LineBreak => " ",
                })
                .collect()
        }
        self.blocks
            .iter()
            .find_map(|block| match block {
                Block::Heading { inlines, .. } | Block::Paragraph(inlines) => {
                    Some(text(inlines)).filter(|line| !line.trim().is_empty())
                }
                _ => None,
            })
            .unwrap_or_default()
    }
}

impl Reader {
    fn depth(&self) -> usize {
        self.stack
            .iter()
            .filter(|open| {
                matches!(
                    open,
                    Open::Quote(_) | Open::Alert(..) | Open::List(..) | Open::Item(_)
                )
            })
            .count()
    }

    fn open(&mut self, open: Open) {
        let nests = matches!(
            open,
            Open::Quote(_) | Open::Alert(..) | Open::List(..) | Open::Item(_)
        );
        if nests && self.depth() >= MAX_DEPTH {
            self.stack.push(Open::Folded);
        } else {
            self.stack.push(open);
        }
    }

    /// Adds a finished block to whatever is open, or to the page.
    fn push_block(&mut self, block: Block) {
        self.blocks += 1;
        if self.blocks > MAX_BLOCKS {
            self.truncated = true;
            return;
        }
        let mut target = self.stack.iter_mut().rev();
        loop {
            match target.next() {
                None => {
                    self.root.push(block);
                    return;
                }
                Some(Open::Quote(blocks) | Open::Alert(_, blocks)) => {
                    blocks.push(block);
                    return;
                }
                Some(Open::Item(item)) => {
                    item.blocks.push(block);
                    return;
                }
                // A folded container passes its content to the one around it.
                Some(Open::Folded) => {}
                // A block cannot sit inside the others; keep it from being lost.
                Some(_) => {}
            }
        }
    }

    fn push_inline(&mut self, inline: Inline) {
        match self.stack.iter_mut().rev().find_map(|open| match open {
            Open::Paragraph(inlines) | Open::Heading(_, inlines) | Open::Cell(inlines) => {
                Some(inlines)
            }
            _ => None,
        }) {
            Some(inlines) => inlines.push(inline),
            None => {
                // Text with no paragraph around it (a tight list item): make one.
                self.stack.push(Open::Paragraph(vec![inline]));
            }
        }
    }

    fn text(&mut self, text: &str) {
        if let Some(Open::Code(_, code)) = self.stack.last_mut() {
            code.push_str(text);
            return;
        }
        if let Some((_, alt)) = self.image.as_mut() {
            alt.push_str(text);
            return;
        }
        if text.is_empty() {
            return;
        }
        // Join onto the run before it when it looks the same.
        let style = self.style.clone();
        let target = self.stack.iter_mut().rev().find_map(|open| match open {
            Open::Paragraph(inlines) | Open::Heading(_, inlines) | Open::Cell(inlines) => {
                Some(inlines)
            }
            _ => None,
        });
        if let Some(inlines) = target
            && let Some(Inline::Text {
                text: last,
                style: last_style,
            }) = inlines.last_mut()
            && *last_style == style
        {
            last.push_str(text);
            return;
        }
        self.push_inline(Inline::Text {
            text: text.to_owned(),
            style,
        });
    }

    /// A tight list item's bare text ends with its item, not with a paragraph end.
    fn close_loose_paragraph(&mut self) {
        if matches!(self.stack.last(), Some(Open::Paragraph(_))) {
            self.close();
        }
    }

    fn close(&mut self) {
        let Some(open) = self.stack.pop() else {
            return;
        };
        match open {
            Open::Folded => {}
            Open::Quote(blocks) => self.push_block(Block::Quote(blocks)),
            Open::Alert(kind, blocks) => self.push_block(Block::Alert { kind, blocks }),
            Open::List(start, items) => self.push_block(Block::List { start, items }),
            Open::Item(item) => {
                if let Some(Open::List(_, items)) = self.stack.last_mut() {
                    items.push(item);
                } else {
                    for block in item.blocks {
                        self.push_block(block);
                    }
                }
            }
            Open::Paragraph(inlines) => self.push_block(Block::Paragraph(inlines)),
            Open::Heading(level, inlines) => self.push_block(Block::Heading { level, inlines }),
            Open::Code(language, text) => self.push_block(Block::Code {
                language,
                text: text.strip_suffix('\n').map_or(text.clone(), str::to_owned),
            }),
            Open::Table(align, head, rows) => self.push_block(Block::Table { align, head, rows }),
            Open::TableRow(cells) => {
                if self.in_head {
                    self.head = cells;
                } else if let Some(Open::Table(_, _, rows)) = self.stack.last_mut() {
                    rows.push(cells);
                }
            }
            Open::Cell(inlines) => {
                if let Some(Open::TableRow(cells)) = self.stack.last_mut() {
                    cells.push(inlines);
                }
            }
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text),
            Event::Code(code) => {
                let style = Style {
                    code: true,
                    ..self.style.clone()
                };
                self.push_inline(Inline::Text {
                    text: code.into_string(),
                    style,
                });
            }
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => self.push_inline(Inline::LineBreak),
            Event::Rule => self.push_block(Block::Rule),
            Event::TaskListMarker(done) => {
                if let Some(Open::Item(item)) = self
                    .stack
                    .iter_mut()
                    .rev()
                    .find(|o| matches!(o, Open::Item(_)))
                {
                    item.task = Some(done);
                }
            }
            // Raw HTML, math, footnotes, and the like are not drawn; their text is kept as text.
            Event::Html(text) | Event::InlineHtml(text) => self.text(&text),
            Event::InlineMath(text) | Event::DisplayMath(text) => self.text(&text),
            Event::FootnoteReference(text) => self.text(&text),
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        // A block starting ends the bare text of a tight list item before it, so the two stay in
        // the order they were written.
        if !matches!(
            tag,
            Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. }
                | Tag::TableHead
                | Tag::TableRow
                | Tag::TableCell
        ) {
            self.close_loose_paragraph();
        }
        match tag {
            Tag::Paragraph => self.open(Open::Paragraph(Vec::new())),
            Tag::Heading { level, .. } => {
                let level = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                self.open(Open::Heading(level, Vec::new()));
            }
            Tag::BlockQuote(kind) => match kind {
                Some(kind) => {
                    let kind = match kind {
                        BlockQuoteKind::Note => AlertKind::Note,
                        BlockQuoteKind::Tip => AlertKind::Tip,
                        BlockQuoteKind::Important => AlertKind::Important,
                        BlockQuoteKind::Warning => AlertKind::Warning,
                        BlockQuoteKind::Caution => AlertKind::Caution,
                    };
                    self.open(Open::Alert(kind, Vec::new()));
                }
                None => self.open(Open::Quote(Vec::new())),
            },
            Tag::CodeBlock(kind) => {
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .map(str::to_owned)
                        .filter(|language| !language.is_empty()),
                    CodeBlockKind::Indented => None,
                };
                self.open(Open::Code(language, String::new()));
            }
            Tag::List(start) => self.open(Open::List(start, Vec::new())),
            Tag::Item => self.open(Open::Item(ListItem::default())),
            Tag::Table(align) => {
                let align = align
                    .into_iter()
                    .map(|a| match a {
                        Alignment::Center => Align::Center,
                        Alignment::Right => Align::Right,
                        Alignment::None | Alignment::Left => Align::Left,
                    })
                    .collect();
                self.head = Vec::new();
                self.open(Open::Table(align, Vec::new(), Vec::new()));
            }
            Tag::TableHead => {
                self.in_head = true;
                self.open(Open::TableRow(Vec::new()));
            }
            Tag::TableRow => self.open(Open::TableRow(Vec::new())),
            Tag::TableCell => self.open(Open::Cell(Vec::new())),
            Tag::Emphasis => {
                self.styles.push(self.style.clone());
                self.style.italic = true;
            }
            Tag::Strong => {
                self.styles.push(self.style.clone());
                self.style.bold = true;
            }
            Tag::Strikethrough => {
                self.styles.push(self.style.clone());
                self.style.strike = true;
            }
            Tag::Link { dest_url, .. } => {
                self.styles.push(self.style.clone());
                self.style.link = Some(dest_url.into_string());
            }
            Tag::Image { dest_url, .. } => {
                self.image = Some((dest_url.into_string(), String::new()));
            }
            // Containers the page does not draw: their content joins the parent.
            _ => self.stack.push(Open::Folded),
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link => {
                if let Some(style) = self.styles.pop() {
                    self.style = style;
                }
            }
            TagEnd::Image => {
                if let Some((url, alt)) = self.image.take() {
                    let (base, layout) = ImageLayout::split(&url);
                    self.push_inline(Inline::Image {
                        url: base.to_owned(),
                        alt,
                        layout,
                    });
                }
            }
            TagEnd::TableHead => {
                self.close();
                self.in_head = false;
                let head = std::mem::take(&mut self.head);
                if let Some(Open::Table(_, table_head, _)) = self.stack.last_mut() {
                    *table_head = head;
                }
            }
            TagEnd::Item => {
                self.close_loose_paragraph();
                self.close();
            }
            _ => {
                self.close_loose_paragraph_if_not_paragraph(&tag);
                self.close();
            }
        }
    }

    /// Ending a container closes a bare paragraph left open inside it first.
    fn close_loose_paragraph_if_not_paragraph(&mut self, tag: &TagEnd) {
        if !matches!(tag, TagEnd::Paragraph | TagEnd::Heading(_)) {
            self.close_loose_paragraph();
        }
    }
}

/// How much of a body [`plain_excerpt`] reads: enough for a list's few lines.
const EXCERPT_SOURCE_CHARS: usize = 4_000;

/// The start of a page's body as plain text for a list: no markdown marks, pictures, or rules, a
/// first heading that only repeats the title left out, and whitespace folded into single spaces.
/// At most `max_chars` characters.
pub fn plain_excerpt(title: &str, body: &str, max_chars: usize) -> String {
    let source: String = body.chars().take(EXCERPT_SOURCE_CHARS).collect();
    let document = PageDocument::parse(&source);
    let mut blocks = document.blocks.as_slice();
    if let [Block::Heading { inlines, .. }, rest @ ..] = blocks {
        let mut heading = String::new();
        inline_text(inlines, &mut heading);
        if heading.trim().eq_ignore_ascii_case(title.trim()) {
            blocks = rest;
        }
    }
    let mut text = String::new();
    for block in blocks {
        block_text(block, &mut text);
        if text.chars().count() > max_chars {
            break;
        }
    }
    let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
    folded.chars().take(max_chars).collect()
}

fn block_text(block: &Block, out: &mut String) {
    match block {
        Block::Paragraph(inlines) | Block::Heading { inlines, .. } => inline_text(inlines, out),
        Block::Quote(blocks) | Block::Alert { blocks, .. } => {
            for block in blocks {
                block_text(block, out);
            }
        }
        Block::List { items, .. } => {
            for item in items {
                for block in &item.blocks {
                    block_text(block, out);
                }
            }
        }
        Block::Code { text, .. } => {
            out.push(' ');
            out.push_str(text);
        }
        Block::Table { head, rows, .. } => {
            for cell in head.iter().chain(rows.iter().flatten()) {
                inline_text(cell, out);
            }
        }
        Block::Rule => {}
    }
    out.push(' ');
}

fn inline_text(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::LineBreak => out.push(' '),
            Inline::Image { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn an_excerpt_is_plain_text_without_the_repeated_title() {
        let body = "# Launch checklist\n\n- [ ] Final **QA** pass\n- [x] Tell [support](https://x)\n\n![shot](a.png)\n\n---\n\n> [!NOTE]\n> Be  quick";
        assert_eq!(
            super::plain_excerpt("Launch checklist", body, 160),
            "Final QA pass Tell support Be quick"
        );
        assert_eq!(
            super::plain_excerpt("Other", "# Heading\nText", 160),
            "Heading Text"
        );
        assert_eq!(
            super::plain_excerpt("T", &"word ".repeat(100), 12),
            "word word wo"
        );
        assert_eq!(super::plain_excerpt("T", "", 160), "");
    }
    use super::*;

    fn text(text: &str) -> Inline {
        Inline::Text {
            text: text.to_owned(),
            style: Style::default(),
        }
    }

    fn styled(text: &str, style: Style) -> Inline {
        Inline::Text {
            text: text.to_owned(),
            style,
        }
    }

    fn parse(markdown: &str) -> Vec<Block> {
        PageDocument::parse(markdown).blocks
    }

    #[test]
    fn headings_and_paragraphs() {
        assert_eq!(
            parse("# Plan\n\nShip it.\n\n### Smaller"),
            [
                Block::Heading {
                    level: 1,
                    inlines: vec![text("Plan")]
                },
                Block::Paragraph(vec![text("Ship it.")]),
                Block::Heading {
                    level: 3,
                    inlines: vec![text("Smaller")]
                },
            ]
        );
    }

    #[test]
    fn marks_links_and_code_spans() {
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        let both = Style {
            bold: true,
            italic: true,
            ..Style::default()
        };
        let strike = Style {
            strike: true,
            ..Style::default()
        };
        let code = Style {
            code: true,
            ..Style::default()
        };
        let link = Style {
            link: Some("https://example.com".into()),
            ..Style::default()
        };
        assert_eq!(
            parse("a **b _c_** ~~d~~ `e` [f](https://example.com)"),
            [Block::Paragraph(vec![
                text("a "),
                styled("b ", bold.clone()),
                styled("c", both),
                text(" "),
                styled("d", strike),
                text(" "),
                styled("e", code),
                text(" "),
                styled("f", link),
            ])]
        );
    }

    #[test]
    fn soft_breaks_join_and_hard_breaks_split() {
        assert_eq!(
            parse("one\ntwo  \nthree"),
            [Block::Paragraph(vec![
                text("one two"),
                Inline::LineBreak,
                text("three")
            ])]
        );
    }

    #[test]
    fn lists_nest_and_tasks_carry_their_state() {
        let blocks = parse("- [ ] open\n- [x] done\n  - child\n1. one\n2. two");
        let Block::List { start: None, items } = &blocks[0] else {
            panic!("expected a bullet list, got {blocks:?}");
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].task, Some(false));
        assert_eq!(items[0].blocks, [Block::Paragraph(vec![text("open")])]);
        assert_eq!(items[1].task, Some(true));
        // The item's own text comes before its nested list.
        assert_eq!(items[1].blocks[0], Block::Paragraph(vec![text("done")]));
        let Block::List { items: child, .. } = &items[1].blocks[1] else {
            panic!("expected a nested list, got {:?}", items[1].blocks);
        };
        assert_eq!(child[0].blocks, [Block::Paragraph(vec![text("child")])]);
        let Block::List {
            start: Some(1),
            items,
        } = &blocks[1]
        else {
            panic!("expected an ordered list, got {blocks:?}");
        };
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn tables_keep_alignment_head_and_rows() {
        let blocks = parse("| a | b |\n|:--|--:|\n| 1 | **2** |\n| 3 | 4 |");
        let Block::Table { align, head, rows } = &blocks[0] else {
            panic!("expected a table, got {blocks:?}");
        };
        assert_eq!(align, &[Align::Left, Align::Right]);
        assert_eq!(head, &[vec![text("a")], vec![text("b")]]);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0][1],
            vec![styled(
                "2",
                Style {
                    bold: true,
                    ..Style::default()
                }
            )]
        );
    }

    #[test]
    fn the_five_alerts_and_plain_quotes() {
        for (name, kind) in [
            ("NOTE", AlertKind::Note),
            ("TIP", AlertKind::Tip),
            ("IMPORTANT", AlertKind::Important),
            ("WARNING", AlertKind::Warning),
            ("CAUTION", AlertKind::Caution),
        ] {
            let blocks = parse(&format!("> [!{name}]\n> Careful."));
            assert_eq!(
                blocks,
                [Block::Alert {
                    kind,
                    blocks: vec![Block::Paragraph(vec![text("Careful.")])]
                }],
                "{name}"
            );
        }
        assert_eq!(
            parse("> just a quote"),
            [Block::Quote(vec![Block::Paragraph(vec![text(
                "just a quote"
            )])])]
        );
    }

    #[test]
    fn code_blocks_keep_their_language_and_text() {
        assert_eq!(
            parse("```rust\nfn main() {}\n```\n\n    indented\n"),
            [
                Block::Code {
                    language: Some("rust".into()),
                    text: "fn main() {}".into()
                },
                Block::Code {
                    language: None,
                    text: "indented".into()
                },
            ]
        );
        assert_eq!(
            parse("```\n# not a heading\n```"),
            [Block::Code {
                language: None,
                text: "# not a heading".into()
            }]
        );
    }

    #[test]
    fn rules_and_images() {
        let blocks = parse("---\n\n![a chart](/attachments/x#a=right&w=50)");
        assert_eq!(blocks[0], Block::Rule);
        assert_eq!(
            blocks[1],
            Block::Paragraph(vec![Inline::Image {
                url: "/attachments/x".into(),
                alt: "a chart".into(),
                layout: ImageLayout {
                    align: ImageAlign::Right,
                    width: 50
                }
            }])
        );
    }

    #[test]
    fn image_layout_fragments_round_trip_and_refuse_nonsense() {
        let layout = ImageLayout {
            align: ImageAlign::Center,
            width: 75,
        };
        let url = format!("/a/b{}", layout.fragment());
        assert_eq!(ImageLayout::split(&url), ("/a/b", layout));
        assert_eq!(ImageLayout::default().fragment(), "");
        assert_eq!(
            ImageLayout::split("/a#a=up&w=33&x"),
            ("/a", ImageLayout::default()),
            "unknown values fall back to the default"
        );
        assert_eq!(
            ImageLayout::split("/plain"),
            ("/plain", ImageLayout::default())
        );
    }

    #[test]
    fn raw_html_is_kept_as_text_not_drawn() {
        assert_eq!(
            parse("<script>alert(1)</script>"),
            [Block::Paragraph(vec![text("<script>alert(1)</script>")])]
        );
    }

    #[test]
    fn plain_text_is_the_words_without_the_markup() {
        let doc = PageDocument::parse(
            "# Plan\n\nShip **it** [now](https://x.example).\n\n- one\n- [x] two\n\n| a | b |\n|--|--|\n| 1 | 2 |\n\n```\ncode\n```\n\n---",
        );
        assert_eq!(
            doc.plain_text(),
            "Plan\nShip it now.\none\ntwo\na\tb\n1\t2\ncode"
        );
        assert_eq!(PageDocument::parse("").plain_text(), "");
    }

    #[test]
    fn first_line_prefers_a_heading_and_skips_blanks() {
        assert_eq!(PageDocument::parse("# Plan\n\nbody").first_line(), "Plan");
        assert_eq!(
            PageDocument::parse("\n\n**Bold** start").first_line(),
            "Bold start"
        );
        assert_eq!(PageDocument::parse("---").first_line(), "");
        assert_eq!(PageDocument::parse("").first_line(), "");
    }

    #[test]
    fn deep_nesting_is_folded_not_a_stack_overflow() {
        let quotes = format!("{}deep", "> ".repeat(500));
        let doc = PageDocument::parse(&quotes);
        fn depth(blocks: &[Block]) -> usize {
            blocks
                .iter()
                .map(|block| match block {
                    Block::Quote(inner) | Block::Alert { blocks: inner, .. } => 1 + depth(inner),
                    _ => 0,
                })
                .max()
                .unwrap_or(0)
        }
        assert!(depth(&doc.blocks) <= MAX_DEPTH);
        let lists = format!("{}x", "- ".repeat(200));
        let doc = PageDocument::parse(&lists);
        assert!(!doc.blocks.is_empty());
    }

    #[test]
    fn a_huge_page_stops_at_the_block_limit() {
        let doc = PageDocument::parse(&"para\n\n".repeat(MAX_BLOCKS + 500));
        assert!(doc.truncated);
        assert!(doc.blocks.len() <= MAX_BLOCKS);
        assert!(!PageDocument::parse("small").truncated);
    }

    #[test]
    fn empty_and_whitespace_pages_have_no_blocks() {
        assert!(parse("").is_empty());
        assert!(parse("  \n\n \t\n").is_empty());
    }

    proptest::proptest! {
        #[test]
        fn any_text_reads_without_panicking(text in "\\PC{0,400}") {
            let _ = PageDocument::parse(&text);
        }

        #[test]
        fn markdown_shaped_text_reads_without_panicking(
            text in "[#>*_`~|\\-\\[\\]()!x0-9a-z .\\n]{0,300}"
        ) {
            let _ = PageDocument::parse(&text);
        }
    }
}
