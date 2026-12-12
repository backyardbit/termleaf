use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};

use crate::browser::WebAddress;

pub fn render(source: &str) -> String {
    let mut page = String::from("<html><head><meta charset=\"utf-8\"></head><body>");
    let mut links = Vec::new();
    let events = Parser::new_ext(source, Options::ENABLE_TABLES).filter(|event| match event {
        Event::Start(Tag::Link { dest_url, .. }) => {
            let clickable = WebAddress::try_from(dest_url.as_ref()).is_ok();
            links.push(clickable);
            clickable
        }
        Event::End(TagEnd::Link) => links.pop().unwrap_or(false),
        Event::Html(_)
        | Event::InlineHtml(_)
        | Event::Start(Tag::Image { .. })
        | Event::End(TagEnd::Image) => false,
        _ => true,
    });
    html::push_html(&mut page, events);
    page.push_str("</body></html>");
    page
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn pipe_tables_distinguish_headers_from_data() {
        let html = render("| Name | Count |\n| --- | --- |\n| Apples | 5 |");
        assert!(html.contains("<table>"));
        assert!(html.contains("<th>Name</th>"));
        assert!(html.contains("<td>5</td>"));
    }

    #[test]
    fn only_web_links_are_clickable_and_other_labels_stay_visible() {
        let html = render(
            "[**script**](JaVaScript:alert) [local](file:///tmp/doc) [data](data:text/plain,bad) [path](../doc) [site](https://example.org/?a=1&b=2)",
        );
        assert!(html.contains("<strong>script</strong> local data path"));
        assert_eq!(html.matches("</a>").count(), 1);
        assert!(html.contains(r#"<a href="https://example.org/?a=1&amp;b=2">site</a>"#));
    }

    #[test]
    fn only_literal_code_displays_html_and_images_keep_their_descriptions() {
        let html = render(
            "<script>bad()</script>\n\nA <img src='local'> ![diagram](https://example.com/pic) ![file](pic.png)\n\n> `<em>`\n\n```html\n<img> &\n```",
        );
        assert!(!html.contains("bad()"));
        assert!(!html.contains("<img"));
        assert!(!html.contains("pic"));
        assert!(html.contains("diagram file"));
        assert!(html.contains("<blockquote>"));
        assert!(html.contains("<code>&lt;em&gt;</code>"));
        assert!(html.contains("&lt;img&gt; &amp;"));
    }

    #[test]
    fn headings_and_lists_keep_inline_formatting() {
        let html = render("# Notes\n\n- **bold** and *italic*\n\n1. next");
        assert!(html.contains("<h1>Notes</h1>"));
        assert!(html.contains("<ul>"));
        assert!(html.contains("<li><strong>bold</strong> and <em>italic</em></li>"));
        assert!(html.contains("<ol>"));
        assert!(html.contains("<li>next</li>"));
    }
}
