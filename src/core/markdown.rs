//! Markdown for descriptions: headings, lists, tables, quotes, code, links, bold and italic.
//! Raw HTML is shown as text.

use super::doc_gen::html_escape as esc;

#[derive(Debug, PartialEq)]
pub enum Block {
    Heading(usize, String),
    Para(String),
    Code(String),
    Quote(String),
    /// `(depth, marker, text)`; the marker is empty for bullets.
    List(Vec<(usize, String, String)>),
    Table(Vec<Vec<String>>),
    Rule,
}

#[derive(Debug, PartialEq)]
pub enum Inline {
    Text(String),
    Code(String),
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Link(Vec<Inline>, String),
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    let rest = line.get(level..)?.strip_prefix(' ')?;
    (1..=6).contains(&level).then(|| (level, rest.trim().trim_end_matches('#').trim_end()))
}

fn list_item(line: &str) -> Option<(usize, String, String)> {
    let depth = line.chars().take_while(|c| c.is_whitespace()).map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>() / 2;
    let t = line.trim_start();
    if let Some(rest) = ["- ", "* ", "+ "].iter().find_map(|m| t.strip_prefix(m)) {
        return Some((depth, String::new(), rest.trim().to_string()));
    }
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    let rest = t.get(digits..)?.strip_prefix(['.', ')'])?.strip_prefix(' ')?;
    (1..=9).contains(&digits).then(|| (depth, format!("{}.", &t[..digits]), rest.trim().to_string()))
}

fn is_rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && ['-', '*', '_'].iter().any(|m| t.chars().all(|c| c == *m))
}

fn cells(line: &str) -> Vec<String> {
    line.trim().trim_matches('|').split('|').map(|c| c.trim().to_string()).collect()
}

fn is_table_rule(line: &str) -> bool {
    line.contains('|') && line.contains('-') && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

pub fn blocks(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.is_empty() {
            i += 1;
        } else if let Some(fence) = ["```", "~~~"].into_iter().find(|f| t.starts_with(f)) {
            let end = (i + 1..lines.len()).find(|&j| lines[j].trim().starts_with(fence)).unwrap_or(lines.len());
            out.push(Block::Code(lines[i + 1..end].join("\n")));
            i = end + 1;
        } else if let Some((level, title)) = heading(t) {
            out.push(Block::Heading(level, title.to_string()));
            i += 1;
        } else if is_rule(t) {
            out.push(Block::Rule);
            i += 1;
        } else if t.starts_with('>') {
            let end = (i..lines.len()).find(|&j| !lines[j].trim().starts_with('>')).unwrap_or(lines.len());
            let body: Vec<&str> = lines[i..end].iter().map(|l| l.trim().trim_start_matches('>').trim()).collect();
            out.push(Block::Quote(body.join("\n")));
            i = end;
        } else if t.contains('|') && lines.get(i + 1).is_some_and(|l| is_table_rule(l)) {
            let end = (i + 2..lines.len()).find(|&j| !lines[j].contains('|')).unwrap_or(lines.len());
            let head = cells(t);
            let width = head.len();
            let rows = lines[i + 2..end].iter().map(|l| {
                let mut row = cells(l);
                row.resize(width, String::new());
                row
            });
            out.push(Block::Table(std::iter::once(head.clone()).chain(rows).collect()));
            i = end;
        } else if list_item(line).is_some() {
            let mut items: Vec<(usize, String, String)> = Vec::new();
            while i < lines.len() && !lines[i].trim().is_empty() {
                match list_item(lines[i]) {
                    Some(item) => items.push(item),
                    None => {
                        if let Some(last) = items.last_mut() {
                            last.2.push(' ');
                            last.2.push_str(lines[i].trim());
                        }
                    }
                }
                i += 1;
            }
            out.push(Block::List(items));
        } else {
            let mut para = vec![t];
            i += 1;
            while i < lines.len() {
                let l = lines[i].trim();
                if l.is_empty() || l.starts_with("```") || l.starts_with('>') || heading(l).is_some() || is_rule(l) || list_item(lines[i]).is_some() {
                    break;
                }
                para.push(l);
                i += 1;
            }
            out.push(Block::Para(para.join("\n")));
        }
    }
    out
}

fn safe_url(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    ["https://", "http://", "mailto:"].iter().any(|p| u.starts_with(p))
}

pub fn inlines(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let (node, used) = match c {
            '\\' if rest.chars().nth(1).is_some_and(|n| n.is_ascii_punctuation()) => {
                plain.push_str(&rest[1..2]);
                rest = &rest[2..];
                continue;
            }
            '`' => match rest[1..].find('`') {
                Some(end) if end > 0 => (Some(Inline::Code(rest[1..=end].to_string())), end + 2),
                _ => (None, 1),
            },
            '*' | '_' => {
                let mark: String = rest.chars().take_while(|x| *x == c).take(2).collect();
                let body = &rest[mark.len()..];
                // `snake_case_names` are not emphasis.
                let inside_word = c == '_' && plain.ends_with(char::is_alphanumeric);
                match body.find(&mark) {
                    Some(end) if end > 0 && !inside_word && !body.starts_with(' ') && !body[..end].ends_with(' ') => {
                        let inner = inlines(&body[..end]);
                        let node = if mark.len() == 2 { Inline::Bold(inner) } else { Inline::Italic(inner) };
                        (Some(node), end + 2 * mark.len())
                    }
                    _ => (None, mark.len()),
                }
            }
            '[' => {
                let found = rest.find("](").and_then(|mid| {
                    let end = mid + 2 + rest[mid + 2..].find(')')?;
                    let url = rest[mid + 2..end].split_whitespace().next().unwrap_or_default();
                    safe_url(url).then(|| (Inline::Link(inlines(&rest[1..mid]), url.to_string()), end + 1))
                });
                match found {
                    Some((node, used)) => (Some(node), used),
                    None => (None, 1),
                }
            }
            'h' if rest.starts_with("https://") || rest.starts_with("http://") => {
                let end = rest.find(|x: char| x.is_whitespace() || matches!(x, '<' | '>' | '"' | ')')).unwrap_or(rest.len());
                let url = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
                (Some(Inline::Link(vec![Inline::Text(url.to_string())], url.to_string())), url.len())
            }
            _ => (None, c.len_utf8()),
        };
        match node {
            Some(node) => {
                if !plain.is_empty() {
                    out.push(Inline::Text(std::mem::take(&mut plain)));
                }
                out.push(node);
            }
            None => plain.push_str(&rest[..used]),
        }
        rest = &rest[used..];
    }
    if !plain.is_empty() {
        out.push(Inline::Text(plain));
    }
    out
}

fn inline_html(nodes: &[Inline], out: &mut String) {
    for n in nodes {
        match n {
            Inline::Text(t) => out.push_str(&esc(t)),
            Inline::Code(t) => out.push_str(&format!("<code>{}</code>", esc(t))),
            Inline::Bold(n) => {
                out.push_str("<strong>");
                inline_html(n, out);
                out.push_str("</strong>");
            }
            Inline::Italic(n) => {
                out.push_str("<em>");
                inline_html(n, out);
                out.push_str("</em>");
            }
            Inline::Link(n, url) => {
                out.push_str(&format!("<a href=\"{}\" rel=\"noopener noreferrer\" target=\"_blank\">", esc(url)));
                inline_html(n, out);
                out.push_str("</a>");
            }
        }
    }
}

/// The same text as HTML that is safe to publish.
pub fn to_html(text: &str) -> String {
    let line = |t: &str| {
        let mut o = String::new();
        inline_html(&inlines(t), &mut o);
        o
    };
    let mut out = String::new();
    for block in blocks(text) {
        match block {
            Block::Heading(n, t) => {
                // The page has its own first headings.
                let n = (n + 2).min(6);
                out.push_str(&format!("<h{n}>{}</h{n}>", line(&t)));
            }
            Block::Para(t) => out.push_str(&format!("<p>{}</p>", line(&t).replace('\n', "<br>"))),
            Block::Code(t) => out.push_str(&format!("<pre><code>{}</code></pre>", esc(&t))),
            Block::Quote(t) => out.push_str(&format!("<blockquote>{}</blockquote>", line(&t).replace('\n', "<br>"))),
            Block::Rule => out.push_str("<hr>"),
            Block::List(items) => {
                out.push_str("<ul>");
                for (depth, marker, t) in items {
                    let class = if marker.is_empty() { "" } else { " class=\"numbered\"" };
                    let marker = if marker.is_empty() { marker } else { format!("{} ", esc(&marker)) };
                    out.push_str(&format!("<li{class} style=\"margin-left:{}px\">{marker}{}</li>", depth * 18, line(&t)));
                }
                out.push_str("</ul>");
            }
            Block::Table(rows) => {
                out.push_str("<table>");
                for (i, row) in rows.iter().enumerate() {
                    let tag = if i == 0 { "th" } else { "td" };
                    let cells: String = row.iter().map(|c| format!("<{tag}>{}</{tag}>", line(c))).collect();
                    out.push_str(&format!("<tr>{cells}</tr>"));
                }
                out.push_str("</table>");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Inline {
        Inline::Text(t.into())
    }

    #[test]
    fn blocks_are_told_apart() {
        let got = blocks("# API ##\nHello\nthere\n\n- one\n  - two\n1. three\n\n| a | b |\n|---|---|\n| 1 |\n\n> note\n\n```js\nx = 1\n\ny\n```\n---\n#tag");
        assert_eq!(
            got,
            [
                Block::Heading(1, "API".into()),
                Block::Para("Hello\nthere".into()),
                Block::List(vec![
                    (0, String::new(), "one".into()),
                    (1, String::new(), "two".into()),
                    (0, "1.".into(), "three".into()),
                ]),
                Block::Table(vec![vec!["a".into(), "b".into()], vec!["1".into(), String::new()]]),
                Block::Quote("note".into()),
                Block::Code("x = 1\n\ny".into()),
                Block::Rule,
                Block::Para("#tag".into()),
            ]
        );
    }

    #[test]
    fn inline_marks_and_links() {
        assert_eq!(
            inlines("a **b `c`** _d_ [e](https://x.y/z) user_id_x 2 * 3 * 4"),
            [
                text("a "),
                Inline::Bold(vec![text("b "), Inline::Code("c".into())]),
                text(" "),
                Inline::Italic(vec![text("d")]),
                text(" "),
                Inline::Link(vec![text("e")], "https://x.y/z".into()),
                text(" user_id_x 2 * 3 * 4"),
            ]
        );
        assert_eq!(inlines("[x](javascript:alert(1))"), [text("[x](javascript:alert(1))")]);
        assert_eq!(inlines("see https://a.b/c."), [text("see "), Inline::Link(vec![text("https://a.b/c")], "https://a.b/c".into()), text(".")]);
        assert_eq!(inlines("đ **không đóng \\* `"), [text("đ **không đóng * `")]);
    }

    #[test]
    fn html_is_escaped() {
        let h = to_html("# A <b>\n\n**x** and [l](https://a.b/?q=\"1) [bad](javascript:alert(1))\n\n- one\n- two");
        assert!(h.contains("<h3>A &lt;b&gt;</h3>") && h.contains("<strong>x</strong>") && h.contains("<li"), "{h}");
        assert!(!h.contains("<b>") && !h.contains("href=\"javascript"), "{h}");
    }
}
