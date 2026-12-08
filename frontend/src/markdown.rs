use dioxus::prelude::*;
use pulldown_cmark::{html, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn safe_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
}

fn shift(level: HeadingLevel) -> HeadingLevel {
    match level {
        HeadingLevel::H1 => HeadingLevel::H2,
        HeadingLevel::H2 => HeadingLevel::H3,
        HeadingLevel::H3 => HeadingLevel::H4,
        HeadingLevel::H4 => HeadingLevel::H5,
        _ => HeadingLevel::H6,
    }
}

pub fn render(text: &str) -> String {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events = Parser::new_ext(text, options).map(|event| match event {
        Event::Html(raw) | Event::InlineHtml(raw) => Event::Text(raw),
        Event::Start(Tag::Heading { level, id, classes, attrs }) => Event::Start(Tag::Heading { level: shift(level), id, classes, attrs }),
        Event::End(TagEnd::Heading(level)) => Event::End(TagEnd::Heading(shift(level))),
        Event::Start(Tag::Link { dest_url, .. }) | Event::Start(Tag::Image { dest_url, .. }) => {
            if safe_url(&dest_url) {
                Event::Html(format!("<a href=\"{}\" target=\"_blank\" rel=\"noreferrer noopener\">", escape(&dest_url)).into())
            } else {
                Event::Html("<a>".into())
            }
        }
        Event::End(TagEnd::Link) | Event::End(TagEnd::Image) => Event::Html("</a>".into()),
        Event::Start(Tag::CodeBlock(kind)) => {
            let language = match kind {
                CodeBlockKind::Fenced(lang) => lang.split_whitespace().next().unwrap_or("").to_string(),
                CodeBlockKind::Indented => String::new(),
            };
            let label = if language.is_empty() { "text".to_string() } else { escape(&language) };
            Event::Html(format!("<div class=\"code-block\"><div class=\"code-head\"><span>{label}</span><button type=\"button\" class=\"copy-code\">Copy</button></div><pre><code>").into())
        }
        Event::End(TagEnd::CodeBlock) => Event::Html("</code></pre></div>".into()),
        other => other,
    });
    let mut out = String::new();
    let mut in_table = false;
    let wrapped = events.flat_map(|event| match &event {
        Event::Start(Tag::Table(_)) => {
            in_table = true;
            vec![Event::Html("<div class=\"table-wrap\">".into()), event]
        }
        Event::End(TagEnd::Table) if in_table => {
            in_table = false;
            vec![event, Event::Html("</div>".into())]
        }
        _ => vec![event],
    });
    html::push_html(&mut out, wrapped);
    out
}

#[component]
pub fn Markdown(text: String) -> Element {
    let html = use_memo(use_reactive!(|text| render(&text)));
    rsx! { div { class: "markdown", dangerous_inner_html: "{html}" } }
}
