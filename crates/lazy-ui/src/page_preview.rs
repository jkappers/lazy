//! A page, drawn (D42): its markdown read into blocks by `lazy_domain::page_markdown` and shown
//! as headings, text with marks and links, lists with tasks, tables, alerts, quotes, and code.
//!
//! Drawing only; nothing here changes the page. Pictures are not loaded yet (they need the
//! files work of task 8.6), so one shows as its description in a muted box.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, ElementId, FontFeatures, FontStyle, FontWeight, Hsla, InteractiveText, IntoElement,
    ObjectFit, ParentElement, RenderImage, SharedString, StrikethroughStyle, Styled, StyledText,
    TextRun, UnderlineStyle, div, font, prelude::*, px,
};
use lazy_domain::page_markdown::{self as md, AlertKind, Align, PageDocument};

use crate::fonts::{FAMILY, MONO_FAMILY};
use crate::page_highlight::{self, Token};
use crate::rich_text::{LinkHandler, LinkTarget};
use crate::theme::Theme;

/// How far each level of a list or quote moves in.
const INDENT: f32 = 20.0;
const LINK_UNDERLINE_OPACITY: f32 = 0.6;

/// One run of a line's text and how it is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunSpec {
    pub len: usize,
    pub style: md::Style,
    /// A picture's description, drawn muted in place of the picture.
    pub picture: bool,
    /// The words a note is about, drawn marked.
    pub highlight: bool,
}

/// The text of inline items, with the runs that style it and the places that link.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Flat {
    pub text: String,
    pub runs: Vec<RunSpec>,
    pub links: Vec<(Range<usize>, String)>,
}

/// Lays inline items out as one string with styled runs. Empty runs are left out.
pub(crate) fn flatten(inlines: &[md::Inline]) -> Flat {
    let mut flat = Flat::default();
    let push = |flat: &mut Flat, text: &str, style: md::Style, picture: bool| {
        if text.is_empty() {
            return;
        }
        let start = flat.text.len();
        flat.text.push_str(text);
        if let Some(url) = &style.link {
            match flat.links.last_mut() {
                // One link written as several runs (bold inside it) stays one place to click.
                Some((range, last)) if range.end == start && last == url => {
                    range.end = flat.text.len();
                }
                _ => flat.links.push((start..flat.text.len(), url.clone())),
            }
        }
        flat.runs.push(RunSpec {
            len: text.len(),
            style,
            picture,
            highlight: false,
        });
    };
    for inline in inlines {
        match inline {
            md::Inline::Text { text, style } => push(&mut flat, text, style.clone(), false),
            md::Inline::LineBreak => push(&mut flat, "\n", md::Style::default(), false),
            md::Inline::Image { alt, .. } => {
                let label = if alt.is_empty() {
                    "Image".to_owned()
                } else {
                    format!("Image: {alt}")
                };
                push(&mut flat, &label, md::Style::default(), true);
            }
        }
    }
    flat
}

impl Flat {
    /// Marks the first place each of `needles` is found. Overlapping places are joined, and a
    /// run that a place starts or ends inside is split there. A needle that is not found marks
    /// nothing.
    pub(crate) fn highlight(&mut self, needles: &[String]) {
        let mut places: Vec<Range<usize>> = needles
            .iter()
            .filter(|needle| !needle.is_empty())
            .filter_map(|needle| {
                self.text
                    .find(needle.as_str())
                    .map(|start| start..start + needle.len())
            })
            .collect();
        if places.is_empty() {
            return;
        }
        places.sort_by_key(|place| place.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for place in places {
            match merged.last_mut() {
                Some(last) if place.start <= last.end => last.end = last.end.max(place.end),
                _ => merged.push(place),
            }
        }
        let mut runs = Vec::with_capacity(self.runs.len() + merged.len() * 2);
        let mut at = 0;
        for run in std::mem::take(&mut self.runs) {
            let (start, end) = (at, at + run.len);
            at = end;
            let mut cursor = start;
            for place in &merged {
                if place.end <= cursor || place.start >= end {
                    continue;
                }
                let (from, to) = (place.start.max(cursor), place.end.min(end));
                if from > cursor {
                    runs.push(RunSpec {
                        len: from - cursor,
                        ..run.clone()
                    });
                }
                runs.push(RunSpec {
                    len: to - from,
                    highlight: true,
                    ..run.clone()
                });
                cursor = to;
            }
            if cursor < end {
                runs.push(RunSpec {
                    len: end - cursor,
                    ..run.clone()
                });
            }
        }
        self.runs = runs;
    }
}

/// The pieces of `code` as (range, token), covering all of it in order: a marked stretch has its
/// token and the code between them has none.
pub(crate) fn code_segments(
    code: &str,
    tokens: &[(Range<usize>, Token)],
) -> Vec<(Range<usize>, Option<Token>)> {
    let mut out = Vec::new();
    let mut at = 0;
    for (range, token) in tokens {
        if range.start > at {
            out.push((at..range.start, None));
        }
        if range.end > range.start {
            out.push((range.clone(), Some(*token)));
        }
        at = at.max(range.end);
    }
    if at < code.len() {
        out.push((at..code.len(), None));
    }
    out
}

fn code_runs(code: &str, tokens: &[(Range<usize>, Token)], theme: &Theme) -> Vec<TextRun> {
    let colors = theme.colors;
    let mut face = font(MONO_FAMILY);
    face.features = FontFeatures::disable_ligatures();
    code_segments(code, tokens)
        .into_iter()
        .map(|(range, token)| {
            let color = match token {
                None => colors.text,
                Some(Token::Keyword) => colors.accent,
                Some(Token::String | Token::Added) => colors.success,
                Some(Token::Comment) => colors.text_faint,
                Some(Token::Number) => colors.warning,
                Some(Token::Removed) => colors.danger,
                Some(Token::Marker) => colors.mention_text,
            };
            TextRun {
                len: range.len(),
                font: face.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }
        })
        .collect()
}

fn text_runs(flat: &Flat, theme: &Theme, color: Hsla, bold_all: bool) -> Vec<TextRun> {
    flat.runs
        .iter()
        .map(|run| {
            let style = &run.style;
            let mut face = font(if style.code { MONO_FAMILY } else { FAMILY });
            if style.code {
                face.features = FontFeatures::disable_ligatures();
            }
            face.weight = if style.bold || bold_all {
                if style.code {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                }
            } else {
                FontWeight::NORMAL
            };
            face.style = if style.italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            };
            let color = if style.link.is_some() {
                theme.colors.accent
            } else if run.picture {
                theme.colors.text_muted
            } else {
                color
            };
            TextRun {
                len: run.len,
                font: face,
                color,
                background_color: if run.highlight {
                    Some(theme.colors.highlight)
                } else {
                    (style.code || run.picture).then_some(theme.colors.code_surface)
                },
                underline: style.link.is_some().then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(color.opacity(LINK_UNDERLINE_OPACITY)),
                    wavy: false,
                }),
                strikethrough: style.strike.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(color),
                }),
            }
        })
        .collect()
}

/// Called with text to put on the clipboard.
pub type CopyHandler = Rc<dyn Fn(String, &mut gpui::Window, &mut gpui::App)>;

/// Called when a link to a page is clicked.
pub type PageLinkHandler = Rc<dyn Fn(lazy_domain::PageId, &mut gpui::Window, &mut gpui::App)>;

/// A picture on the page, as far as it has got.
#[derive(Clone)]
pub enum PreviewImage {
    Loading,
    Failed,
    /// Decoded, with its size in pixels.
    Ready(Arc<RenderImage>, u32, u32),
}

/// Called when a link to a file of the page is clicked.
pub type FileLinkHandler = Rc<dyn Fn(lazy_domain::AttachmentId, &mut gpui::Window, &mut gpui::App)>;

/// The files a page's pictures and links name (`lazy-file:`), so a view can fetch what it needs
/// before drawing.
pub fn file_images(document: &PageDocument) -> Vec<lazy_domain::AttachmentId> {
    fn inlines(items: &[md::Inline], out: &mut Vec<lazy_domain::AttachmentId>) {
        for item in items {
            if let md::Inline::Image { url, .. } = item
                && let Some(id) = lazy_domain::page::parse_file_link(url)
                && !out.contains(&id)
            {
                out.push(id);
            }
        }
    }
    fn blocks(items: &[md::Block], out: &mut Vec<lazy_domain::AttachmentId>) {
        for block in items {
            match block {
                md::Block::Paragraph(i) | md::Block::Heading { inlines: i, .. } => inlines(i, out),
                md::Block::Quote(inner) | md::Block::Alert { blocks: inner, .. } => {
                    blocks(inner, out)
                }
                md::Block::List { items, .. } => {
                    for item in items {
                        blocks(&item.blocks, out);
                    }
                }
                md::Block::Table { head, rows, .. } => {
                    for cell in head.iter().chain(rows.iter().flatten()) {
                        inlines(cell, out);
                    }
                }
                md::Block::Code { .. } | md::Block::Rule => {}
            }
        }
    }
    let mut out = Vec::new();
    blocks(&document.blocks, &mut out);
    out
}

/// What a view hands the drawing: where to send a link that was clicked, and ids that keep one
/// page's elements apart from another's.
#[derive(Clone)]
pub struct PreviewProps {
    pub on_link: LinkHandler,
    /// Called when a link to another page (`lazy-page:`) is clicked.
    pub on_page: PageLinkHandler,
    /// Called with a code block's text when its Copy button is pressed.
    pub on_copy: CopyHandler,
    /// Called when a link to a file of the page is clicked.
    pub on_file: FileLinkHandler,
    /// The pictures of the page that are known, by file.
    pub images: Rc<HashMap<lazy_domain::AttachmentId, PreviewImage>>,
    pub id: SharedString,
    /// Words to mark where they are found: what the page's notes are about.
    pub highlights: Vec<String>,
}

struct Ctx<'a> {
    theme: &'a Theme,
    props: &'a PreviewProps,
    next: std::cell::Cell<usize>,
    /// Code blocks drawn so far, to tell their buttons apart.
    code: std::cell::Cell<usize>,
}

impl Ctx<'_> {
    fn id(&self, what: &str) -> ElementId {
        let n = self.next.get();
        self.next.set(n + 1);
        ElementId::Name(format!("{}-{what}-{n}", self.props.id).into())
    }
}

/// Draws a page's blocks, one under another.
pub fn render_page(document: &PageDocument, theme: &Theme, props: &PreviewProps) -> AnyElement {
    let ctx = Ctx {
        theme,
        props,
        next: std::cell::Cell::new(0),
        code: std::cell::Cell::new(0),
    };
    let mut column = div().flex().flex_col().gap_3().w_full().min_w_0();
    for block in &document.blocks {
        column = column.child(block_el(block, &ctx, 0));
    }
    if document.truncated {
        column = column.child(
            div()
                .text_size(theme.type_scale.small)
                .text_color(theme.colors.text_muted)
                .child("This page is too long to show in full."),
        );
    }
    column.into_any_element()
}

fn text_el(
    inlines: &[md::Inline],
    ctx: &Ctx<'_>,
    color: Hsla,
    bold_all: bool,
    what: &str,
) -> AnyElement {
    let mut flat = flatten(inlines);
    flat.highlight(&ctx.props.highlights);
    let styled =
        StyledText::new(flat.text.clone()).with_runs(text_runs(&flat, ctx.theme, color, bold_all));
    if flat.links.is_empty() {
        return styled.into_any_element();
    }
    let (ranges, urls): (Vec<_>, Vec<_>) = flat.links.into_iter().unzip();
    let on_link = Rc::clone(&ctx.props.on_link);
    let on_page = Rc::clone(&ctx.props.on_page);
    let on_file = Rc::clone(&ctx.props.on_file);
    InteractiveText::new(ctx.id(what), styled)
        .on_click(ranges, move |index, window, cx| {
            if let Some(page) = lazy_domain::page::parse_page_link(&urls[index]) {
                on_page(page, window, cx);
            } else if let Some(file) = lazy_domain::page::parse_file_link(&urls[index]) {
                on_file(file, window, cx);
            } else if let Some(target) = LinkTarget::classify(&urls[index]) {
                on_link(target, window, cx);
            }
        })
        .into_any_element()
}

/// A picture of the page: the image at its place and width, or a quiet box saying what is missing.
fn picture(
    theme: &Theme,
    alt: &str,
    layout: &md::ImageLayout,
    shown: Option<PreviewImage>,
) -> AnyElement {
    let colors = theme.colors;
    let row = div().w_full().flex().map(|row| match layout.align {
        md::ImageAlign::Left => row.justify_start(),
        md::ImageAlign::Center => row.justify_center(),
        md::ImageAlign::Right => row.justify_end(),
    });
    let width = gpui::relative(f32::from(layout.width) / 100.0);
    match shown {
        Some(PreviewImage::Ready(image, w, h)) => row
            .child(
                div()
                    .debug_selector(|| "page-picture".into())
                    .w(width)
                    .max_w(px(w as f32))
                    .child(
                        gpui::img(image)
                            .w_full()
                            .h_auto()
                            .max_h(px(h as f32))
                            .object_fit(ObjectFit::Contain)
                            .rounded(theme.radii.medium),
                    ),
            )
            .into_any_element(),
        other => row
            .child(
                div()
                    .debug_selector(|| "page-picture-missing".into())
                    .px_3()
                    .py_2()
                    .rounded(theme.radii.medium)
                    .bg(colors.code_surface)
                    .text_size(theme.type_scale.small)
                    .text_color(colors.text_muted)
                    .child(match other {
                        Some(PreviewImage::Failed) => {
                            format!("The picture didn't load{}", name_after(alt))
                        }
                        _ => format!("Loading the picture{}", name_after(alt)),
                    }),
            )
            .into_any_element(),
    }
}

fn name_after(alt: &str) -> String {
    if alt.is_empty() {
        String::new()
    } else {
        format!(": {alt}")
    }
}

fn blocks_el(blocks: &[md::Block], ctx: &Ctx<'_>, depth: usize) -> AnyElement {
    let mut column = div().flex().flex_col().gap_2().min_w_0();
    for block in blocks {
        column = column.child(block_el(block, ctx, depth));
    }
    column.into_any_element()
}

fn block_el(block: &md::Block, ctx: &Ctx<'_>, depth: usize) -> AnyElement {
    let theme = ctx.theme;
    let colors = theme.colors;
    let body = div()
        .min_w_0()
        .text_size(theme.type_scale.body)
        .line_height(theme.type_scale.line_height_body)
        .text_color(colors.text);
    match block {
        // A paragraph that is only a picture of the page's own is drawn as the picture.
        md::Block::Paragraph(inlines)
            if matches!(
                &inlines[..],
                [md::Inline::Image { url, .. }] if lazy_domain::page::parse_file_link(url).is_some()
            ) =>
        {
            let md::Inline::Image { url, alt, layout } = &inlines[0] else {
                return div().into_any_element();
            };
            let id = lazy_domain::page::parse_file_link(url);
            let shown = id.and_then(|id| ctx.props.images.get(&id).cloned());
            picture(theme, alt, layout, shown)
        }
        md::Block::Paragraph(inlines) => body
            .child(text_el(inlines, ctx, colors.text, false, "p"))
            .into_any_element(),
        md::Block::Heading { level, inlines } => {
            let size = match level {
                1 => theme.type_scale.title * 1.25,
                2 => theme.type_scale.title,
                3 => theme.type_scale.heading,
                _ => theme.type_scale.body,
            };
            crate::fonts::heading(div())
                .min_w_0()
                .mt_2()
                .text_size(size)
                .line_height(size * 1.3)
                .text_color(colors.text)
                .child(text_el(inlines, ctx, colors.text, true, "h"))
                .into_any_element()
        }
        md::Block::Quote(blocks) => div()
            .flex()
            .gap_3()
            .child(
                div()
                    .flex_none()
                    .w(px(3.))
                    .rounded(px(2.))
                    .bg(colors.quote_bar),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(colors.text_muted)
                    .child(blocks_el(blocks, ctx, depth + 1)),
            )
            .into_any_element(),
        md::Block::Alert { kind, blocks } => {
            let (label, accent, wash) = match kind {
                AlertKind::Note => ("Note", colors.accent, colors.accent_surface),
                AlertKind::Tip => ("Tip", colors.success, colors.accent_surface),
                AlertKind::Important => ("Important", colors.accent, colors.accent_surface),
                AlertKind::Warning => ("Warning", colors.warning, colors.warning_surface),
                AlertKind::Caution => ("Caution", colors.danger, colors.danger_surface),
            };
            div()
                .flex()
                .gap_3()
                .p_3()
                .rounded(theme.radii.medium)
                .bg(wash)
                .child(div().flex_none().w(px(3.)).rounded(px(2.)).bg(accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(accent)
                                .child(label),
                        )
                        .child(blocks_el(blocks, ctx, depth + 1)),
                )
                .into_any_element()
        }
        md::Block::List { start, items } => {
            let mut list = div().flex().flex_col().gap_1().min_w_0();
            for (index, item) in items.iter().enumerate() {
                let marker = match (item.task, start) {
                    (Some(true), _) => "☑".to_owned(),
                    (Some(false), _) => "☐".to_owned(),
                    (None, Some(first)) => format!("{}.", first + index as u64),
                    (None, None) => "•".to_owned(),
                };
                list = list.child(
                    div()
                        .flex()
                        .gap_2()
                        .pl(px(INDENT * (depth.min(4) as f32 + 0.0)))
                        .child(
                            div()
                                .flex_none()
                                .min_w(px(18.))
                                .text_color(colors.text_muted)
                                .child(marker),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when(item.task == Some(true), |d| d.text_color(colors.text_muted))
                                .child(blocks_el(&item.blocks, ctx, depth + 1)),
                        ),
                );
            }
            list.into_any_element()
        }
        md::Block::Code { language, text } => {
            let index = ctx.code.get();
            ctx.code.set(index + 1);
            let tokens = page_highlight::highlight(language.as_deref(), text);
            let styled = StyledText::new(text.clone()).with_runs(code_runs(text, &tokens, theme));
            let on_copy = Rc::clone(&ctx.props.on_copy);
            let copied = text.clone();
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded(theme.radii.medium)
                .bg(colors.code_surface)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(theme.type_scale.small)
                                .text_color(colors.text_muted)
                                .child(language.clone().unwrap_or_default()),
                        )
                        .child(
                            div()
                                .id(ElementId::Name(
                                    format!("{}-copy-{index}", ctx.props.id).into(),
                                ))
                                .debug_selector(move || format!("page-code-copy-{index}"))
                                .role(gpui::Role::Button)
                                .aria_label("Copy the code")
                                .flex_none()
                                .px_2()
                                .rounded(theme.radii.small)
                                .border_1()
                                .border_color(colors.border_strong)
                                .text_size(theme.type_scale.small)
                                .text_color(colors.text)
                                .cursor_pointer()
                                .hover(move |s| s.bg(colors.surface_hover))
                                .on_click(move |_, window, cx| on_copy(copied.clone(), window, cx))
                                .child("Copy"),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .font_family(MONO_FAMILY)
                        .text_size(theme.type_scale.code)
                        .line_height(theme.type_scale.line_height_code)
                        .text_color(colors.text)
                        .child(styled),
                )
                .into_any_element()
        }
        md::Block::Table { align, head, rows } => {
            let cell = |inlines: &[md::Inline], column: usize, header: bool| {
                let mut cell = div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(colors.border)
                    .when(header, |d| d.bg(colors.surface_raised));
                cell = match align.get(column) {
                    Some(Align::Center) => cell.text_center(),
                    Some(Align::Right) => cell.text_right(),
                    _ => cell,
                };
                cell.child(text_el(inlines, ctx, colors.text, header, "c"))
            };
            let mut table = div().flex().flex_col().min_w_0();
            table = table.child(
                div()
                    .flex()
                    .children(head.iter().enumerate().map(|(i, c)| cell(c, i, true))),
            );
            for row in rows {
                table = table.child(
                    div()
                        .flex()
                        .children(row.iter().enumerate().map(|(i, c)| cell(c, i, false))),
                );
            }
            body.child(table).into_any_element()
        }
        md::Block::Rule => div()
            .h(px(1.))
            .w_full()
            .my_2()
            .bg(colors.border_strong)
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lazy_domain::page_markdown::{Inline, Style};

    fn text(text: &str, style: Style) -> Inline {
        Inline::Text {
            text: text.to_owned(),
            style,
        }
    }

    #[test]
    fn flatten_joins_text_and_keeps_run_lengths() {
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        let flat = flatten(&[
            text("a ", Style::default()),
            text("bé", bold.clone()),
            text("", Style::default()),
        ]);
        assert_eq!(flat.text, "a bé");
        assert_eq!(
            flat.runs,
            [
                RunSpec {
                    len: 2,
                    style: Style::default(),
                    picture: false,
                    highlight: false
                },
                RunSpec {
                    len: 3,
                    style: bold,
                    picture: false,
                    highlight: false
                },
            ],
            "lengths are bytes: é is two"
        );
        assert_eq!(
            flat.runs.iter().map(|r| r.len).sum::<usize>(),
            flat.text.len()
        );
    }

    #[test]
    fn a_link_written_as_several_runs_is_one_place_to_click() {
        let link = Style {
            link: Some("https://example.com".into()),
            ..Style::default()
        };
        let bold_link = Style {
            bold: true,
            ..link.clone()
        };
        let flat = flatten(&[
            text("see ", Style::default()),
            text("the ", link.clone()),
            text("docs", bold_link),
            text(" and ", Style::default()),
            text(
                "more",
                Style {
                    link: Some("https://other.example".into()),
                    ..Style::default()
                },
            ),
        ]);
        assert_eq!(flat.text, "see the docs and more");
        assert_eq!(
            flat.links,
            [
                (4..12, "https://example.com".to_owned()),
                (17..21, "https://other.example".to_owned())
            ]
        );
    }

    #[test]
    fn breaks_and_pictures_become_text() {
        let flat = flatten(&[
            text("a", Style::default()),
            Inline::LineBreak,
            Inline::Image {
                url: "/x".into(),
                alt: "a chart".into(),
                layout: md::ImageLayout::default(),
            },
            Inline::Image {
                url: "/y".into(),
                alt: String::new(),
                layout: md::ImageLayout::default(),
            },
        ]);
        assert_eq!(flat.text, "a\nImage: a chartImage");
        assert!(flat.runs[2].picture && flat.runs[3].picture && !flat.runs[0].picture);
    }

    #[test]
    fn highlights_split_runs_where_the_words_are_found() {
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        let mut flat = flatten(&[
            text("Ship ", Style::default()),
            text("it now", bold),
            text(" please", Style::default()),
        ]);
        // "p it n" starts in the first run and ends in the second.
        flat.highlight(&["p it n".to_owned()]);
        assert_eq!(flat.text, "Ship it now please");
        let marked: Vec<(usize, bool, bool)> = flat
            .runs
            .iter()
            .map(|r| (r.len, r.highlight, r.style.bold))
            .collect();
        assert_eq!(
            marked,
            // "Shi", then "p " marked (the end of the first run), "it n" marked (the start of the
            // bold run), "ow" bold, and " please".
            [
                (3, false, false),
                (2, true, false),
                (4, true, true),
                (2, false, true),
                (7, false, false)
            ]
        );
        assert_eq!(
            flat.runs.iter().map(|r| r.len).sum::<usize>(),
            flat.text.len()
        );
    }

    #[test]
    fn highlights_join_overlaps_skip_misses_and_respect_characters() {
        let mut flat = flatten(&[text("Ship it, é now", Style::default())]);
        flat.highlight(&[
            "Ship it".to_owned(),
            "it, é".to_owned(),
            "nowhere".to_owned(),
            String::new(),
        ]);
        let marked: Vec<(usize, bool)> = flat.runs.iter().map(|r| (r.len, r.highlight)).collect();
        // "Ship it, é" is one marked place (the two overlap); " now" is not.
        assert_eq!(marked, [(11, true), (4, false)]);

        let mut none = flatten(&[text("nothing here", Style::default())]);
        let before = none.clone();
        none.highlight(&["absent".to_owned()]);
        assert_eq!(none, before);
    }

    #[test]
    fn code_is_covered_in_order_by_marked_and_plain_pieces() {
        let code = "let x = 1; // done";
        let tokens = page_highlight::highlight(Some("rust"), code);
        let pieces = code_segments(code, &tokens);
        assert_eq!(
            pieces.iter().map(|(r, _)| r.len()).sum::<usize>(),
            code.len()
        );
        assert!(pieces.windows(2).all(|w| w[0].0.end == w[1].0.start));
        assert_eq!(&code[pieces[0].0.clone()], "let");
        assert_eq!(pieces[0].1, Some(Token::Keyword));
        assert_eq!(pieces[1].1, None);
        // Nothing marked is one plain piece; nothing at all is no pieces.
        assert_eq!(code_segments("plain", &[]), [(0..5, None)]);
        assert_eq!(code_segments("", &[]), []);
    }

    #[test]
    fn the_files_a_page_names_are_found_wherever_they_are() {
        let a = lazy_domain::AttachmentId::generate();
        let b = lazy_domain::AttachmentId::generate();
        let doc = PageDocument::parse(&format!(
            "![one]({})\n\n- item ![two]({})\n\n> ![again]({})\n\n| h |\n|---|\n| ![cell]({}) |\n\n![web](https://example.com/x.png) [file]({})",
            lazy_domain::page::file_link(a),
            lazy_domain::page::file_link(b),
            lazy_domain::page::file_link(a),
            lazy_domain::page::file_link(b),
            lazy_domain::page::file_link(a),
        ));
        // Pictures only (a link to a file is not fetched to draw), each once, in order.
        assert_eq!(file_images(&doc), [a, b]);
        assert!(file_images(&PageDocument::parse("plain")).is_empty());
    }
}
