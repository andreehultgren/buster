use std::ops::Range;

use gpui::{
    AnyElement, FontStyle, FontWeight, HighlightStyle, SharedString, StrikethroughStyle,
    StyledText, UnderlineStyle, div, prelude::*, px, rgb,
};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::theme::Theme;

#[derive(Clone, Debug, Default)]
struct RichLine {
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    font_overrides: Vec<(Range<usize>, SharedString)>,
}

impl RichLine {
    fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn push_styled(&mut self, fragment: &str, style: Option<HighlightStyle>, monospace: bool) {
        if fragment.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(fragment);
        let end = self.text.len();
        if let Some(highlight) = style {
            self.highlights.push((start..end, highlight));
        }
        if monospace {
            self.font_overrides
                .push((start..end, SharedString::from("Menlo")));
        }
    }

    fn into_styled_text(self) -> StyledText {
        let mut styled = StyledText::new(self.text);
        if !self.highlights.is_empty() {
            styled = styled.with_highlights(self.highlights);
        }
        if !self.font_overrides.is_empty() {
            styled = styled.with_font_family_overrides(self.font_overrides);
        }
        styled
    }
}

#[derive(Clone, Debug)]
struct ListEntry {
    marker: String,
    content: RichLine,
}

#[derive(Clone, Debug)]
enum MarkdownBlock {
    Heading {
        level: u8,
        content: RichLine,
    },
    Paragraph(RichLine),
    List(Vec<ListEntry>),
    CodeBlock {
        language: Option<String>,
        code: String,
    },
    BlockQuote(Vec<RichLine>),
    Table {
        headers: Vec<RichLine>,
        rows: Vec<Vec<RichLine>>,
    },
    HorizontalRule,
}

#[derive(Default)]
struct InlineStyleStack {
    bold_depth: usize,
    italic_depth: usize,
    strike_depth: usize,
    link_depth: usize,
}

impl InlineStyleStack {
    fn current_highlight(&self) -> Option<HighlightStyle> {
        if self.bold_depth == 0
            && self.italic_depth == 0
            && self.strike_depth == 0
            && self.link_depth == 0
        {
            return None;
        }
        let color = if self.link_depth > 0 {
            Some(rgb(0x7aa8e8).into())
        } else if self.bold_depth > 0 {
            Some(Theme::text_primary())
        } else {
            None
        };
        let font_weight = (self.bold_depth > 0).then_some(FontWeight::SEMIBOLD);
        let font_style = (self.italic_depth > 0).then_some(FontStyle::Italic);
        let underline = (self.link_depth > 0).then_some(UnderlineStyle {
            thickness: px(1.0),
            color: Some(rgb(0x7aa8e8).into()),
            wavy: false,
        });
        let strikethrough = (self.strike_depth > 0).then_some(StrikethroughStyle {
            thickness: px(1.0),
            color: None,
        });
        Some(HighlightStyle {
            color,
            font_weight,
            font_style,
            background_color: None,
            underline,
            strikethrough,
            fade_out: None,
        })
    }

    fn code_highlight(&self) -> HighlightStyle {
        HighlightStyle {
            color: Some(rgb(0xe6e6e6).into()),
            font_weight: (self.bold_depth > 0).then_some(FontWeight::SEMIBOLD),
            font_style: None,
            background_color: Some(rgb(0x262626).into()),
            underline: None,
            strikethrough: None,
            fade_out: None,
        }
    }
}

pub fn render_markdown(source: &str) -> impl IntoElement {
    let blocks = parse_markdown_blocks(source);
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .children(blocks.into_iter().map(render_block))
}

fn render_block(block: MarkdownBlock) -> AnyElement {
    match block {
        MarkdownBlock::Heading { level, content } => {
            let (font_size, line_height) = match level {
                1 => (px(19.0), px(26.0)),
                2 => (px(16.5), px(23.0)),
                _ => (px(15.0), px(21.0)),
            };
            div()
                .w_full()
                .min_w_0()
                .pt(px(4.0))
                .text_size(font_size)
                .line_height(line_height)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Theme::text_primary())
                .child(content.into_styled_text())
                .into_any_element()
        }
        MarkdownBlock::Paragraph(content) => div()
            .w_full()
            .min_w_0()
            .text_size(px(14.0))
            .line_height(px(21.0))
            .text_color(Theme::text_secondary())
            .child(content.into_styled_text())
            .into_any_element(),
        MarkdownBlock::List(entries) => div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .children(entries.into_iter().map(|entry| {
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(8.0))
                    .pl(px(4.0))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(14.0))
                            .line_height(px(21.0))
                            .text_color(Theme::text_muted())
                            .child(entry.marker),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(14.0))
                            .line_height(px(21.0))
                            .text_color(Theme::text_secondary())
                            .child(entry.content.into_styled_text()),
                    )
            }))
            .into_any_element(),
        MarkdownBlock::CodeBlock { language, code } => {
            let trimmed_code = code.trim_end_matches('\n').to_string();
            div()
                .w_full()
                .min_w_0()
                .rounded(px(10.0))
                .bg(rgb(0x1b1b1b))
                .border_1()
                .border_color(Theme::composer_tray_border())
                .flex()
                .flex_col()
                .when_some(language.filter(|lang| !lang.is_empty()), |card, lang| {
                    card.child(
                        div()
                            .w_full()
                            .px(px(12.0))
                            .py(px(6.0))
                            .border_b_1()
                            .border_color(Theme::divider())
                            .text_size(px(11.5))
                            .text_color(Theme::text_muted())
                            .child(lang),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .px(px(12.0))
                        .py(px(10.0))
                        .font_family("Menlo")
                        .text_size(px(12.5))
                        .line_height(px(18.5))
                        .text_color(Theme::text_primary())
                        .child(trimmed_code),
                )
                .into_any_element()
        }
        MarkdownBlock::BlockQuote(lines) => div()
            .w_full()
            .min_w_0()
            .pl(px(12.0))
            .py(px(2.0))
            .border_l_2()
            .border_color(Theme::logo_stroke())
            .flex()
            .flex_col()
            .gap(px(6.0))
            .children(lines.into_iter().map(|line| {
                div()
                    .w_full()
                    .min_w_0()
                    .text_size(px(13.5))
                    .line_height(px(20.0))
                    .text_color(Theme::text_muted())
                    .child(line.into_styled_text())
            }))
            .into_any_element(),
        MarkdownBlock::Table { headers, rows } => div()
            .w_full()
            .min_w_0()
            .rounded(px(9.0))
            .border_1()
            .border_color(Theme::composer_tray_border())
            .bg(rgb(0x1a1a1a))
            .flex()
            .flex_col()
            .when(!headers.is_empty(), |table| {
                table.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .bg(rgb(0x212121))
                        .border_b_1()
                        .border_color(Theme::composer_tray_border())
                        .flex()
                        .flex_row()
                        .children(headers.into_iter().map(|cell| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(10.0))
                                .py(px(7.0))
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Theme::text_primary())
                                .child(cell.into_styled_text())
                        })),
                )
            })
            .children(rows.into_iter().map(|row| {
                div()
                    .w_full()
                    .min_w_0()
                    .border_b_1()
                    .border_color(Theme::divider())
                    .flex()
                    .flex_row()
                    .children(row.into_iter().map(|cell| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(10.0))
                            .py(px(7.0))
                            .text_size(px(12.5))
                            .text_color(Theme::text_secondary())
                            .child(cell.into_styled_text())
                    }))
            }))
            .into_any_element(),
        MarkdownBlock::HorizontalRule => div()
            .w_full()
            .h(px(1.0))
            .my(px(4.0))
            .bg(Theme::divider())
            .into_any_element(),
    }
}

fn parse_markdown_blocks(source: &str) -> Vec<MarkdownBlock> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);

    let parser = Parser::new_ext(source, options);
    let mut blocks = Vec::new();
    let mut inline_style = InlineStyleStack::default();
    let mut current_line = RichLine::default();

    let mut heading_level: Option<u8> = None;
    let mut in_code_block = false;
    let mut code_language: Option<String> = None;
    let mut code_buffer = String::new();

    let mut list_ordered_next: Option<u64> = None;
    let mut list_entries: Vec<ListEntry> = Vec::new();
    let mut in_list_item = false;
    let mut current_list_marker = String::new();

    let mut in_blockquote = false;
    let mut blockquote_lines: Vec<RichLine> = Vec::new();

    let mut in_table = false;
    let mut in_table_head = false;
    let mut table_headers: Vec<RichLine> = Vec::new();
    let mut table_rows: Vec<Vec<RichLine>> = Vec::new();
    let mut current_table_row: Vec<RichLine> = Vec::new();

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    current_line = RichLine::default();
                    heading_level = Some(heading_level_number(level));
                }
                Tag::Paragraph => {
                    if !in_list_item && !in_blockquote {
                        current_line = RichLine::default();
                    } else if !current_line.is_empty() && in_list_item {
                        current_line.push_styled("\n", None, false);
                    }
                }
                Tag::List(first_number) => {
                    list_ordered_next = first_number;
                    list_entries.clear();
                }
                Tag::Item => {
                    in_list_item = true;
                    current_line = RichLine::default();
                    current_list_marker = match list_ordered_next {
                        Some(number) => {
                            list_ordered_next = Some(number + 1);
                            format!("{number}.")
                        }
                        None => "•".to_string(),
                    };
                }
                Tag::CodeBlock(kind) => {
                    in_code_block = true;
                    code_buffer.clear();
                    code_language = match kind {
                        CodeBlockKind::Fenced(info) => {
                            let first_token = info.split_whitespace().next().unwrap_or("");
                            (!first_token.is_empty()).then(|| first_token.to_string())
                        }
                        CodeBlockKind::Indented => None,
                    };
                }
                Tag::BlockQuote(_) => {
                    in_blockquote = true;
                    blockquote_lines.clear();
                    current_line = RichLine::default();
                }
                Tag::Table(_) => {
                    in_table = true;
                    table_headers.clear();
                    table_rows.clear();
                }
                Tag::TableHead => {
                    in_table_head = true;
                    current_table_row.clear();
                }
                Tag::TableRow => {
                    current_table_row.clear();
                }
                Tag::TableCell => {
                    current_line = RichLine::default();
                }
                Tag::Strong => inline_style.bold_depth += 1,
                Tag::Emphasis => inline_style.italic_depth += 1,
                Tag::Strikethrough => inline_style.strike_depth += 1,
                Tag::Link { .. } => inline_style.link_depth += 1,
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => {
                    let level = heading_level.take().unwrap_or(2);
                    let content = std::mem::take(&mut current_line);
                    if !content.is_empty() {
                        blocks.push(MarkdownBlock::Heading { level, content });
                    }
                }
                TagEnd::Paragraph => {
                    if in_blockquote {
                        let line = std::mem::take(&mut current_line);
                        if !line.is_empty() {
                            blockquote_lines.push(line);
                        }
                    } else if !in_list_item && !in_table {
                        let content = std::mem::take(&mut current_line);
                        if !content.is_empty() {
                            blocks.push(MarkdownBlock::Paragraph(content));
                        }
                    }
                }
                TagEnd::Item => {
                    in_list_item = false;
                    let content = std::mem::take(&mut current_line);
                    let marker = std::mem::take(&mut current_list_marker);
                    list_entries.push(ListEntry { marker, content });
                }
                TagEnd::List(_) => {
                    let entries = std::mem::take(&mut list_entries);
                    list_ordered_next = None;
                    if !entries.is_empty() {
                        blocks.push(MarkdownBlock::List(entries));
                    }
                }
                TagEnd::CodeBlock => {
                    in_code_block = false;
                    let code = std::mem::take(&mut code_buffer);
                    let language = code_language.take();
                    blocks.push(MarkdownBlock::CodeBlock { language, code });
                }
                TagEnd::BlockQuote(_) => {
                    in_blockquote = false;
                    let leftover = std::mem::take(&mut current_line);
                    if !leftover.is_empty() {
                        blockquote_lines.push(leftover);
                    }
                    let lines = std::mem::take(&mut blockquote_lines);
                    if !lines.is_empty() {
                        blocks.push(MarkdownBlock::BlockQuote(lines));
                    }
                }
                TagEnd::TableCell => {
                    current_table_row.push(std::mem::take(&mut current_line));
                }
                TagEnd::TableHead => {
                    in_table_head = false;
                    table_headers = std::mem::take(&mut current_table_row);
                }
                TagEnd::TableRow => {
                    let row = std::mem::take(&mut current_table_row);
                    if !in_table_head && !row.is_empty() {
                        table_rows.push(row);
                    }
                }
                TagEnd::Table => {
                    in_table = false;
                    blocks.push(MarkdownBlock::Table {
                        headers: std::mem::take(&mut table_headers),
                        rows: std::mem::take(&mut table_rows),
                    });
                }
                TagEnd::Strong => {
                    inline_style.bold_depth = inline_style.bold_depth.saturating_sub(1);
                }
                TagEnd::Emphasis => {
                    inline_style.italic_depth = inline_style.italic_depth.saturating_sub(1);
                }
                TagEnd::Strikethrough => {
                    inline_style.strike_depth = inline_style.strike_depth.saturating_sub(1);
                }
                TagEnd::Link => {
                    inline_style.link_depth = inline_style.link_depth.saturating_sub(1);
                }
                _ => {}
            },
            Event::Text(text) => {
                if in_code_block {
                    code_buffer.push_str(&text);
                } else {
                    current_line.push_styled(&text, inline_style.current_highlight(), false);
                }
            }
            Event::Code(code_span) => {
                let padded = format!(" {code_span} ");
                current_line.push_styled(&padded, Some(inline_style.code_highlight()), true);
            }
            Event::SoftBreak => {
                if in_code_block {
                    code_buffer.push('\n');
                } else {
                    current_line.push_styled(" ", None, false);
                }
            }
            Event::HardBreak => {
                if in_code_block {
                    code_buffer.push('\n');
                } else {
                    current_line.push_styled("\n", None, false);
                }
            }
            Event::Rule => {
                blocks.push(MarkdownBlock::HorizontalRule);
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                current_line.push_styled(marker, None, true);
            }
            _ => {}
        }
    }

    if in_code_block && !code_buffer.is_empty() {
        blocks.push(MarkdownBlock::CodeBlock {
            language: code_language,
            code: code_buffer,
        });
    } else if !current_line.is_empty() {
        blocks.push(MarkdownBlock::Paragraph(current_line));
    }

    blocks
}

fn heading_level_number(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lists_bold_inline_code_and_code_blocks() {
        let sample = "I have four tools:\n\n- **read**: reads `Cargo.toml`\n- **bash**: runs `rg` and *tests*\n\n```rust\nfn main() {}\n```";
        let blocks = parse_markdown_blocks(sample);
        assert_eq!(blocks.len(), 3);
        assert!(matches!(blocks[0], MarkdownBlock::Paragraph(_)));
        match &blocks[1] {
            MarkdownBlock::List(entries) => {
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[0].marker, "•");
                assert!(entries[0].content.text.contains("read"));
                assert!(entries[0].content.text.contains("Cargo.toml"));
                assert!(!entries[0].content.highlights.is_empty());
                assert!(!entries[0].content.font_overrides.is_empty());
            }
            other => panic!("expected list block, got {other:?}"),
        }
        match &blocks[2] {
            MarkdownBlock::CodeBlock { language, code } => {
                assert_eq!(language.as_deref(), Some("rust"));
                assert_eq!(code.trim(), "fn main() {}");
            }
            other => panic!("expected code block, got {other:?}"),
        }
    }

    #[test]
    fn highlights_are_sorted_and_non_overlapping() {
        let sample = "Mix **bold _and italic_** with `code` and [a **link**](https://example.com) and ~~old~~.";
        let blocks = parse_markdown_blocks(sample);
        let MarkdownBlock::Paragraph(line) = &blocks[0] else {
            panic!("expected paragraph");
        };
        for pair in line.highlights.windows(2) {
            assert!(pair[0].0.end <= pair[1].0.start);
        }
        for (range, _) in &line.highlights {
            assert!(line.text.is_char_boundary(range.start));
            assert!(line.text.is_char_boundary(range.end));
        }
    }
}
