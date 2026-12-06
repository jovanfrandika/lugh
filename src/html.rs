//! Turning LinkedIn HTML snippets into readable terminal text.

use ego_tree::NodeRef;
use scraper::{ElementRef, Node};

/// Collapse all whitespace runs to single spaces and trim.
pub fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Render an element's contents as plain text, keeping paragraphs, line
/// breaks and bullet lists.
pub fn to_text(el: ElementRef) -> String {
    let mut w = String::new();
    for child in el.children() {
        walk(child, &mut w);
    }
    tidy(&w)
}

fn walk(node: NodeRef<Node>, w: &mut String) {
    match node.value() {
        Node::Text(t) => {
            for c in t.chars() {
                w.push(if c.is_whitespace() { ' ' } else { c });
            }
        }
        Node::Element(e) => {
            let name = e.name();
            match name {
                "br" => w.push('\n'),
                "li" => {
                    ensure_newlines(w, 1);
                    w.push_str("• ");
                    node.children().for_each(|c| walk(c, w));
                    ensure_newlines(w, 1);
                }
                "p" | "div" | "section" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                | "blockquote" => {
                    ensure_newlines(w, 2);
                    node.children().for_each(|c| walk(c, w));
                    ensure_newlines(w, 2);
                }
                "script" | "style" => {}
                _ => node.children().for_each(|c| walk(c, w)),
            }
        }
        _ => {}
    }
}

fn ensure_newlines(w: &mut String, n: usize) {
    while w.ends_with(' ') {
        w.pop();
    }
    if w.is_empty() {
        return;
    }
    let have = w.chars().rev().take_while(|&c| c == '\n').count();
    for _ in have..n {
        w.push('\n');
    }
}

fn tidy(s: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in s.lines() {
        let line = squash(line);
        if line.is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::{Html, Selector};

    #[test]
    fn renders_lists_and_breaks() {
        let doc = Html::parse_fragment(
            "<div id=x><h3>About</h3>Line one<br/>Line   two<ol><li> a </li><li>b</li></ol></div>",
        );
        let el = doc.select(&Selector::parse("#x").unwrap()).next().unwrap();
        assert_eq!(to_text(el), "About\n\nLine one\nLine two\n\n• a\n• b");
    }
}
