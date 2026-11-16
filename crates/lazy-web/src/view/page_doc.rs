//! A page's markdown drawn as HTML (D55): the read view, the preview, and a version's text.
//!
//! The blocks come from [`lazy_domain::page_markdown`], the same reading the server's excerpts and
//! the desktop use. Everything is escaped. The page's content security policy allows no inline
//! styles and no pictures from elsewhere, so a picture's place and width are classes, and a
//! picture that is not one of the workspace's files is shown as a link to it.

use lazy_domain::page::{parse_file_link, parse_page_link};
use lazy_domain::page_markdown::{
    AlertKind, Align, Block, ImageAlign, ImageLayout, Inline, ListItem, PageDocument, Style,
};
use lazy_protocol::api::paths;

use super::html::{esc, push};

/// The whole page as HTML. `title` is left out when the first heading only repeats it.
pub(crate) fn document(title: &str, markdown: &str) -> String {
    let document = PageDocument::parse(markdown);
    let mut blocks = document.blocks.as_slice();
    if let [Block::Heading { level: 1, inlines }, rest @ ..] = blocks
        && plain(inlines).trim().eq_ignore_ascii_case(title.trim())
    {
        blocks = rest;
    }
    let mut out = String::new();
    for block in blocks {
        block_html(&mut out, block);
    }
    if document.truncated {
        out.push_str("<p class=\"muted\">The rest of this page is too long to show.</p>");
    }
    out
}

fn plain(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::LineBreak => out.push(' '),
            Inline::Image { alt, .. } => out.push_str(alt),
        }
    }
    out
}

fn block_html(out: &mut String, block: &Block) {
    match block {
        Block::Paragraph(inlines) => {
            out.push_str("<p>");
            inlines_html(out, inlines);
            out.push_str("</p>");
        }
        Block::Heading { level, inlines } => {
            // The page's title is the only h1: headings in the page start at h2.
            let level = (*level).clamp(1, 5) + 1;
            push!(out, "<h{level}>");
            inlines_html(out, inlines);
            push!(out, "</h{level}>");
        }
        Block::Quote(blocks) => {
            out.push_str("<blockquote>");
            for block in blocks {
                block_html(out, block);
            }
            out.push_str("</blockquote>");
        }
        Block::Alert { kind, blocks } => {
            let (class, label) = match kind {
                AlertKind::Note => ("note", "Note"),
                AlertKind::Tip => ("tip", "Tip"),
                AlertKind::Important => ("important", "Important"),
                AlertKind::Warning => ("warning", "Warning"),
                AlertKind::Caution => ("caution", "Caution"),
            };
            push!(
                out,
                "<div class=\"alert {class}\" role=\"note\"><p class=\"alert-label\">{label}</p>"
            );
            for block in blocks {
                block_html(out, block);
            }
            out.push_str("</div>");
        }
        Block::List { start, items } => {
            let tasks = items.iter().any(|item| item.task.is_some());
            match start {
                Some(1) => out.push_str("<ol>"),
                Some(n) => push!(out, "<ol start=\"{n}\">"),
                None if tasks => out.push_str("<ul class=\"tasks\">"),
                None => out.push_str("<ul>"),
            }
            for item in items {
                list_item(out, item);
            }
            out.push_str(if start.is_some() { "</ol>" } else { "</ul>" });
        }
        Block::Code { language, text } => {
            let language = language.as_deref().unwrap_or("");
            push!(
                out,
                "<div class=\"code-block\"><div class=\"code-bar\"><span class=\"code-lang\">{}</span><button type=\"button\" class=\"small\" data-action=\"copy-code\">Copy</button></div><pre><code>{}</code></pre></div>",
                esc(language),
                esc(text)
            );
        }
        Block::Table { align, head, rows } => {
            out.push_str("<div class=\"table-wrap\"><table><thead><tr>");
            for (index, cell) in head.iter().enumerate() {
                push!(out, "<th{}>", align_class(align.get(index)));
                inlines_html(out, cell);
                out.push_str("</th>");
            }
            out.push_str("</tr></thead><tbody>");
            for row in rows {
                out.push_str("<tr>");
                for (index, cell) in row.iter().enumerate() {
                    push!(out, "<td{}>", align_class(align.get(index)));
                    inlines_html(out, cell);
                    out.push_str("</td>");
                }
                out.push_str("</tr>");
            }
            out.push_str("</tbody></table></div>");
        }
        Block::Rule => out.push_str("<hr>"),
    }
}

fn align_class(align: Option<&Align>) -> &'static str {
    match align {
        Some(Align::Center) => " class=\"center\"",
        Some(Align::Right) => " class=\"right\"",
        _ => "",
    }
}

fn list_item(out: &mut String, item: &ListItem) {
    match item.task {
        Some(done) => push!(
            out,
            "<li class=\"task{}\"><span class=\"box\" aria-hidden=\"true\"></span><span class=\"sr\">{}</span>",
            if done { " done" } else { "" },
            if done { "Done: " } else { "To do: " }
        ),
        None => out.push_str("<li>"),
    }
    // A task's box sits beside its words, which are one element so they wrap as one.
    if item.task.is_some() {
        out.push_str("<div class=\"task-body\">");
    }
    // A tight list item is one paragraph: drawn without the paragraph's margins.
    match item.blocks.as_slice() {
        [Block::Paragraph(inlines)] => inlines_html(out, inlines),
        blocks => {
            for block in blocks {
                block_html(out, block);
            }
        }
    }
    if item.task.is_some() {
        out.push_str("</div>");
    }
    out.push_str("</li>");
}

/// Where a link may go: the web, mail, a place on this server, a page, or a page's file.
enum Target {
    External(String),
    Local(String),
    Page(lazy_domain::PageId),
    File(lazy_domain::AttachmentId),
}

fn target(address: &str) -> Option<Target> {
    if let Some(page) = parse_page_link(address) {
        return Some(Target::Page(page));
    }
    if let Some(file) = parse_file_link(address) {
        return Some(Target::File(file));
    }
    let lower = address.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
    {
        return Some(Target::External(address.to_owned()));
    }
    if address.starts_with('/') && !address.starts_with("//") {
        return Some(Target::Local(address.to_owned()));
    }
    None
}

fn open_link(out: &mut String, address: &str) -> bool {
    match target(address) {
        Some(Target::External(href)) => push!(
            out,
            "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer nofollow\">",
            esc(&href)
        ),
        Some(Target::Local(href)) => push!(out, "<a href=\"{}\">", esc(&href)),
        Some(Target::Page(page)) => push!(
            out,
            "<a href=\"#\" class=\"page-link\" data-action=\"open-page\" data-page=\"{page}\">"
        ),
        Some(Target::File(file)) => push!(
            out,
            "<a href=\"{}\" target=\"_blank\" rel=\"noopener\">",
            esc(&paths::attachment(file))
        ),
        None => return false,
    }
    true
}

fn inlines_html(out: &mut String, inlines: &[Inline]) {
    for inline in inlines {
        match inline {
            Inline::Text { text, style } => text_html(out, text, style),
            Inline::LineBreak => out.push_str("<br>"),
            Inline::Image { url, alt, layout } => image_html(out, url, alt, *layout),
        }
    }
}

fn text_html(out: &mut String, text: &str, style: &Style) {
    let linked = style
        .link
        .as_deref()
        .is_some_and(|link| open_link(out, link));
    let tags: [(bool, &str); 4] = [
        (style.bold, "strong"),
        (style.italic, "em"),
        (style.strike, "s"),
        (style.code, "code"),
    ];
    for (on, tag) in tags {
        if on {
            push!(out, "<{tag}>");
        }
    }
    out.push_str(&esc(text));
    for (on, tag) in tags.iter().rev() {
        if *on {
            push!(out, "</{tag}>");
        }
    }
    if linked {
        out.push_str("</a>");
    }
}

fn image_html(out: &mut String, url: &str, alt: &str, layout: ImageLayout) {
    let (address, _) = ImageLayout::split(url);
    let align = match layout.align {
        ImageAlign::Left => "left",
        ImageAlign::Center => "center",
        ImageAlign::Right => "right",
    };
    match parse_file_link(address) {
        Some(file) => push!(
            out,
            "<img class=\"pic al-{align} w{}\" src=\"{}\" alt=\"{}\" loading=\"lazy\">",
            layout.width,
            esc(&paths::attachment(file)),
            esc(alt)
        ),
        // Pictures from elsewhere are not loaded (the page's policy, and the reader's privacy).
        None => match target(address) {
            Some(Target::External(href)) => push!(
                out,
                "<a class=\"pic-link\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer nofollow\">{}</a>",
                esc(&href),
                esc(if alt.is_empty() { "Picture" } else { alt })
            ),
            _ => out.push_str(&esc(alt)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::document;

    #[test]
    fn headings_lists_tasks_and_marks() {
        let html = document(
            "Launch",
            "# Launch\n\nSome **bold** and _it_ and ~~gone~~ and `code`.\n\n## Steps\n\n- [ ] QA\n- [x] Ship\n\n1. one\n2. two",
        );
        assert!(
            !html.contains("<h2>Launch</h2>"),
            "the repeated title is left out"
        );
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<em>it</em>"));
        assert!(html.contains("<s>gone</s>"));
        assert!(html.contains("<code>code</code>"));
        assert!(html.contains("<h3>Steps</h3>"));
        assert!(html.contains("<ul class=\"tasks\"><li class=\"task\">"));
        assert!(html.contains("<li class=\"task done\">"));
        assert!(html.contains("<ol><li>one</li>"));
    }

    #[test]
    fn everything_is_escaped_and_only_safe_links_are_links() {
        let html = document(
            "T",
            "<script>x</script>\n\n[a](javascript:alert(1)) [b](https://x.test/?a=1&b=2) [c](/web/w)",
        );
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("href=\"javascript"));
        assert!(html.contains("href=\"https://x.test/?a=1&amp;b=2\""));
        assert!(html.contains("href=\"/web/w\""));
    }

    #[test]
    fn page_and_file_links_and_pictures() {
        let page = lazy_domain::PageId::generate();
        let file = lazy_domain::AttachmentId::generate();
        let html = document(
            "T",
            &format!(
                "[Plan](lazy-page:{page}) [doc](lazy-file:{file})\n\n![shot](lazy-file:{file}#a=right&w=50)\n\n![far](https://x.test/a.png)"
            ),
        );
        assert!(html.contains(&format!("data-action=\"open-page\" data-page=\"{page}\"")));
        assert!(html.contains(&format!("href=\"/v1/attachments/{file}\"")));
        assert!(html.contains("class=\"pic al-right w50\""));
        assert!(
            !html.contains("src=\"https://"),
            "pictures from elsewhere are links"
        );
        assert!(html.contains("class=\"pic-link\""));
    }

    #[test]
    fn alerts_code_and_tables() {
        let html = document(
            "T",
            "> [!WARNING]\n> Careful\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|:-:|--:|\n| 1 | 2 |",
        );
        assert!(html.contains("<div class=\"alert warning\""));
        assert!(html.contains("<span class=\"code-lang\">rust</span>"));
        assert!(html.contains("fn main() {}"));
        assert!(html.contains("<th class=\"center\">a</th>"));
        assert!(html.contains("<td class=\"right\">2</td>"));
    }
}
