//! A read-only Markdown preview. Parse off the GTK thread and apply a bounded
//! set of text tags. No HTML renderer, image loads or network requests.
use gtk::{gdk, gio, pango, prelude::*};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::collections::HashMap;
use std::ops::Range;

pub(super) fn matches(mime: &str, name: &std::path::Path) -> bool {
    matches!(mime, "text/markdown" | "text/x-markdown")
        || name.extension().is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Style {
    Heading(u8),
    Bold,
    Italic,
    Strike,
    Code,
    Block,
    Quote,
    Link,
    Table,
}

#[derive(Default)]
pub(super) struct Document {
    text: String,
    chars: i32,
    spans: Vec<(Style, Range<i32>)>,
    links: Vec<(Range<i32>, String)>,
}

impl Document {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.chars += text.chars().count() as i32;
    }

    fn line(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.push("\n");
        }
    }

    fn paragraph(&mut self) {
        self.line();
        if !self.text.is_empty() && !self.text.ends_with("\n\n") {
            self.push("\n");
        }
    }

    fn span(&mut self, style: Style, start: i32) {
        if start < self.chars {
            self.spans.push((style, start..self.chars));
        }
    }

    // Use a single monospace block so wide tables scroll without widening the card.
    fn table<'a>(&mut self, events: &mut impl Iterator<Item = Event<'a>>, columns: usize) -> Option<()> {
        let mut rows = Vec::new();
        let mut row = Vec::new();
        let mut cell = String::new();
        let mut widths = vec![0; columns];
        loop {
            match events.next()? {
                Event::Text(t) | Event::Code(t) => cell.push_str(&t),
                Event::End(TagEnd::TableCell) => {
                    let w = widths.get_mut(row.len())?;
                    *w = (*w).max(cell.chars().count());
                    row.push(std::mem::take(&mut cell));
                }
                Event::End(TagEnd::TableHead | TagEnd::TableRow) => rows.push(std::mem::take(&mut row)),
                Event::End(TagEnd::Table) => break,
                _ => {}
            }
        }
        // Avoid expanding a single long cell into megabytes of padding.
        if widths.iter().sum::<usize>().saturating_mul(rows.len()) > 256 * 1024 {
            return None;
        }
        let start = self.chars;
        for (i, row) in rows.iter().enumerate() {
            if i == 0 && row.iter().all(String::is_empty) {
                continue;
            }
            for (j, value) in row.iter().enumerate() {
                self.push(value);
                if j + 1 < row.len() {
                    self.push(&" ".repeat(widths[j] - value.chars().count() + 3));
                }
            }
            if i == 0 {
                self.span(Style::Bold, start);
            }
            self.push("\n");
        }
        self.span(Style::Table, start);
        Some(())
    }
}

/// Fall back to source for unusually complex input, including deeply nested
/// structures and sparse tables with many implicit cells.
pub(super) fn parse(source: &str) -> Option<Document> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    const EVENT_LIMIT: usize = 32_768;
    let mut count = 0;
    let mut events = Parser::new_ext(source.trim_start_matches('\u{feff}'), options).take(EVENT_LIMIT).inspect(|_| count += 1).peekable();
    let mut doc = Document::default();
    let mut lists = Vec::new();
    let mut open = Vec::new();
    let mut link = None;
    let mut url_bytes = 0;
    while let Some(event) = events.next() {
        if doc.spans.len() >= 4096 || open.len() > 64 || lists.len() > 32 || doc.text.len() > 512 * 1024 {
            return None;
        }
        let start = doc.chars;
        match event {
            Event::Start(tag) => {
                let style = match tag {
                    Tag::Heading { level, .. } => Some(Style::Heading(level as u8)),
                    Tag::Emphasis => Some(Style::Italic),
                    Tag::Strong => Some(Style::Bold),
                    Tag::Strikethrough => Some(Style::Strike),
                    Tag::BlockQuote(_) => Some(Style::Quote),
                    Tag::CodeBlock(_) => Some(Style::Block),
                    Tag::Link { dest_url, .. } => {
                        // One long reference URL can occur thousands of times.
                        url_bytes += dest_url.len();
                        if url_bytes > 512 * 1024 {
                            return None;
                        }
                        link = Some(dest_url.into_string());
                        Some(Style::Link)
                    }
                    Tag::Image { .. } => {
                        doc.push("▧ ");
                        Some(Style::Italic)
                    }
                    Tag::Table(cols) => {
                        doc.table(&mut events, cols.len())?;
                        doc.paragraph();
                        continue;
                    }
                    Tag::List(first) => {
                        doc.line();
                        lists.push(first);
                        None
                    }
                    Tag::Item => {
                        doc.line();
                        doc.push(&"    ".repeat(lists.len().saturating_sub(1)));
                        if let Some(Some(n)) = lists.last_mut() {
                            doc.push(&format!("{n}.  "));
                            *n += 1;
                        } else if !matches!(events.peek(), Some(Event::TaskListMarker(_))) {
                            doc.push("•  ");
                        }
                        None
                    }
                    _ => None,
                };
                open.push((style, start));
            }
            Event::End(tag) => {
                let (style, from) = open.pop()?;
                if let Some(style) = style {
                    doc.span(style, from);
                }
                match tag {
                    TagEnd::Link => doc.links.push((from..doc.chars, link.take()?)),
                    TagEnd::List(_) => {
                        lists.pop();
                        if lists.is_empty() {
                            doc.paragraph();
                        }
                    }
                    TagEnd::Item => doc.line(),
                    TagEnd::Paragraph if !lists.is_empty() => doc.line(),
                    TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::BlockQuote(_) | TagEnd::CodeBlock | TagEnd::HtmlBlock => doc.paragraph(),
                    _ => {}
                }
            }
            Event::Text(t) => doc.push(&t),
            Event::Code(t) => {
                doc.push(&t);
                doc.span(Style::Code, start);
            }
            Event::TaskListMarker(done) => doc.push(if done { "☑  " } else { "☐  " }),
            Event::SoftBreak => doc.push(" "),
            Event::HardBreak => doc.push("\n"),
            Event::Rule => {
                doc.push("────────────");
                doc.paragraph();
            }
            Event::InlineHtml(t) if matches!(t.as_ref(), "<br>" | "<br/>" | "<br />") => doc.line(),
            _ => {}
        }
    }
    if count == EVENT_LIMIT || !open.is_empty() || (doc.text.is_empty() && !source.trim().is_empty()) {
        return None;
    }
    Some(doc)
}

fn tag(style: Style, ink: &kit::style::Ink, shade: &gdk::RGBA) -> gtk::TextTag {
    let t = gtk::TextTag::builder();
    match style {
        Style::Heading(level) => t.weight(650).scale([1.85, 1.5, 1.28, 1.15, 1.07, 1.0][level as usize - 1]).pixels_above_lines(4),
        Style::Bold => t.weight(700),
        Style::Italic => t.style(pango::Style::Italic),
        Style::Strike => t.strikethrough(true),
        Style::Code => t.family("monospace").scale(0.94).background_rgba(shade),
        Style::Block => t.family("monospace").scale(0.94).paragraph_background_rgba(shade).indent(12).wrap_mode(gtk::WrapMode::None),
        Style::Table => t.family("monospace").scale(0.94).pixels_below_lines(5).wrap_mode(gtk::WrapMode::None),
        Style::Quote => t.foreground(&ink.meta).left_margin(42).style(pango::Style::Italic),
        Style::Link => t.foreground(&ink.accent).underline(pango::Underline::Single),
    }
    .build()
}

pub(super) fn show(view: &gtk::TextView, tools: &gtk::Box, doc: Document, source: String) {
    view.add_css_class("markdown");
    view.set_left_margin(24);
    view.set_right_margin(24);
    view.set_top_margin(20);
    let buffer = view.buffer();
    buffer.set_text(&doc.text);
    let ink = kit::style::ink();
    let mut shade = gdk::RGBA::parse(&ink.main).unwrap_or_else(|_| view.color());
    shade.set_alpha(0.07);
    let mut tags = HashMap::new();
    for (style, range) in doc.spans {
        let tag = tags.entry(style).or_insert_with(|| {
            let tag = tag(style, &ink, &shade);
            buffer.tag_table().add(&tag);
            tag
        });
        buffer.apply_tag(tag, &buffer.iter_at_offset(range.start), &buffer.iter_at_offset(range.end));
    }
    let toggle = gtk::ToggleButton::new();
    toggle.add_css_class("ctl");
    toggle.set_valign(gtk::Align::Center);
    toggle.set_focusable(false);
    toggle.set_tooltip_text(Some("Show Markdown source"));
    toggle.set_child(Some(&kit::ui::sym("code")));
    let weak = view.downgrade();
    let raw = std::cell::OnceCell::new();
    toggle.connect_toggled(move |b| {
        let Some(view) = weak.upgrade() else { return };
        let plain = b.is_active();
        view.set_monospace(plain);
        if plain {
            view.remove_css_class("markdown");
            b.set_tooltip_text(Some("Show preview"));
            let raw = raw.get_or_init(|| {
                let text = gtk::TextBuffer::new(None);
                text.set_text(&source);
                text
            });
            view.set_buffer(Some(raw));
        } else {
            view.add_css_class("markdown");
            b.set_tooltip_text(Some("Show Markdown source"));
            view.set_buffer(Some(&buffer));
        }
    });
    tools.append(&toggle);
    tools.set_visible(true);
    if doc.links.is_empty() {
        return;
    }
    let links = std::rc::Rc::new(doc.links);
    let at = |view: &gtk::TextView, x, y| {
        if !view.has_css_class("markdown") {
            return None;
        }
        let (x, y) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x, y);
        view.iter_at_location(x, y).map(|it| it.offset())
    };
    let urls = links.clone();
    view.set_has_tooltip(true);
    view.connect_query_tooltip(move |v, x, y, keyboard, tip| {
        if keyboard {
            return false;
        }
        let Some(pos) = at(v, x, y) else { return false };
        let Some((_, url)) = urls.iter().find(|(range, _)| range.contains(&pos)) else { return false };
        tip.set_text(Some(url));
        true
    });
    let click = gtk::GestureClick::new();
    click.set_button(1);
    click.connect_released(move |c, _, x, y| {
        let Some(v) = c.widget().and_downcast::<gtk::TextView>() else { return };
        if v.buffer().has_selection() {
            return;
        }
        let Some(pos) = at(&v, x as i32, y as i32) else { return };
        let Some((_, url)) = links.iter().find(|(range, _)| range.contains(&pos)) else { return };
        if (url.starts_with("https://") || url.starts_with("http://")) && !url.chars().any(char::is_control) {
            let _ = gio::AppInfo::launch_default_for_uri(url, gio::AppLaunchContext::NONE);
        }
    });
    view.add_controller(click);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_markdown_without_treating_plain_text_as_markup() {
        assert!(matches("text/plain", "README.MD".as_ref()));
        assert!(matches("application/octet-stream", "doc.markdown".as_ref()));
        assert!(matches("text/x-markdown", "NOTES".as_ref()));
        assert!(!matches("text/plain", "notes.txt".as_ref()));
    }

    #[test]
    fn nested_styles_and_links_use_character_offsets() {
        let doc = parse("# Özet 🍃\n\n**Merhaba *dünya*** ve [bağlantı](https://example.org/).").unwrap();
        let slice = |r: &Range<i32>| doc.text.chars().skip(r.start as usize).take(r.len()).collect::<String>();
        for (style, wanted) in [(Style::Heading(1), "Özet 🍃"), (Style::Bold, "Merhaba dünya"), (Style::Italic, "dünya")] {
            assert!(doc.spans.iter().any(|(s, r)| *s == style && slice(r) == wanted));
        }
        assert_eq!(slice(&doc.links[0].0), "bağlantı");
        assert_eq!(doc.links[0].1, "https://example.org/");
    }

    #[test]
    fn renders_lists_quotes_code_and_tables() {
        let doc = parse("3. Three\n4. Four\n\n- [x] done\n- [ ] later\n\n> *Quote*\n\n```rs\nlet x = \"**plain**\";\n```\n\n| Name | State |\n| --- | --- |\n| One | ok |").unwrap();
        assert!(doc.text.contains("3.  Three\n4.  Four"));
        assert!(doc.text.contains("☑  done\n☐  later"));
        assert!(doc.text.contains("**plain**"));
        assert!(doc.text.contains("Name   State\nOne    ok"));
        for style in [Style::Quote, Style::Block, Style::Table] {
            assert!(doc.spans.iter().any(|(s, _)| *s == style));
        }
    }

    #[test]
    fn previews_do_not_load_html_or_images() {
        let doc = parse("<div>\n\n![Alt text](https://example.org/cover.png)\n\n</div>\n\n`<code>` &amp; **bold**").unwrap();
        assert!(doc.text.contains("Alt text"));
        assert!(doc.text.contains("<code> & bold"));
        assert!(!doc.text.contains("<div>") && doc.links.is_empty());
    }

    #[test]
    fn switching_to_source_and_back_keeps_the_original_and_styled_buffers() {
        if !crate::alone("look::markdown::tests::switching_to_source_and_back_keeps_the_original_and_styled_buffers") || gtk::init().is_err() {
            return;
        }
        let source = "# Başlık\n\n**Hello** 🌱";
        let tools = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let view = gtk::TextView::new();
        show(&view, &tools, parse(source).unwrap(), source.into());
        let rendered = view.buffer();
        assert!(!rendered.start_iter().tags().is_empty());
        let button = tools.first_child().and_downcast::<gtk::ToggleButton>().unwrap();
        button.set_active(true);
        let raw = view.buffer();
        assert_eq!(raw.text(&raw.start_iter(), &raw.end_iter(), false).as_str(), source);
        button.set_active(false);
        assert_eq!(view.buffer(), rendered);
        assert!(!view.is_monospace());
    }

    #[test]
    fn excessive_formatting_falls_back_to_source() {
        assert!(parse(&"**a** ".repeat(5000)).is_none());
    }
}
