//! Lightweight pure-Rust HTML DOM builder, text extractor, and RSS/Atom scanner.
//!
//! Keeps HARU free of `html5ever`/`quick-xml` C/proc-macro dependency bloat while
//! preserving inline word integrity (`<b>select</b>!` -> `select!`), block-boundary
//! whitespace separation, ancestor visibility filtering, and entity decoding.

use std::collections::HashMap;
use std::io::Read;

/// Decodes response bytes into UTF-8 text, transparently decompressing gzip bodies
/// (for APIs like StackExchange that always gzip responses even when unrequested).
pub fn decode_body_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = flate2::read::GzDecoder::new(bytes);
        let mut decompressed = Vec::with_capacity(bytes.len().saturating_mul(2).min(1024 * 1024));
        if decoder.read_to_end(&mut decompressed).is_ok() && !decompressed.is_empty() {
            return String::from_utf8_lossy(&decompressed).into_owned();
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

#[derive(Debug, Clone)]
pub struct HtmlElement {
    pub tag: String,
    pub attrs: HashMap<String, String>,
    pub children: Vec<usize>,
    pub parent: Option<usize>,
}

#[derive(Debug, Clone)]
pub enum HtmlNode {
    Root { children: Vec<usize> },
    Element(HtmlElement),
    Text(String),
}

#[derive(Debug, Clone)]
pub struct HtmlDoc {
    pub nodes: Vec<HtmlNode>,
}

const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

const RAW_TEXT_TAGS: &[&str] = &["script", "style", "noscript", "template", "textarea"];

const INVISIBLE_TAGS: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "canvas", "iframe", "object", "embed",
];

const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "dd",
    "div",
    "dl",
    "dt",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "td",
    "th",
    "tr",
    "ul",
];

/// Decodes common HTML/XML entities and strips CDATA wrappers.
pub fn decode_entities(input: &str) -> String {
    let s = input
        .trim()
        .strip_prefix("<![CDATA[")
        .and_then(|rest| rest.strip_suffix("]]>"))
        .unwrap_or(input);

    if !s.contains('&') {
        return s.to_string();
    }

    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];
        if let Some(semi) = after.find(';').filter(|&pos| pos <= 12) {
            let entity = &after[1..semi];
            if let Some(decoded) = decode_single_entity(entity) {
                out.push_str(&decoded);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

fn decode_single_entity(entity: &str) -> Option<String> {
    if let Some(hex) = entity
        .strip_prefix("#x")
        .or_else(|| entity.strip_prefix("#X"))
    {
        let code = u32::from_str_radix(hex, 16).ok()?;
        let ch = char::from_u32(code)?;
        return Some(ch.to_string());
    }
    if let Some(dec) = entity.strip_prefix('#') {
        let code = dec.parse::<u32>().ok()?;
        let ch = char::from_u32(code)?;
        return Some(ch.to_string());
    }
    let ch = match entity {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "rsquo" => "’",
        "lsquo" => "‘",
        "rdquo" => "”",
        "ldquo" => "“",
        "middot" => "·",
        "bull" => "•",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "laquo" => "«",
        "raquo" => "»",
        "times" => "×",
        "divide" => "÷",
        _ => return None,
    };
    Some(ch.to_string())
}

/// Strips inline HTML tags and collapses whitespace.
pub fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in decode_entities(input).chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl HtmlDoc {
    /// Parses HTML into an arena DOM tree tolerant of unclosed table/list/p tags.
    pub fn parse(html: &str) -> Self {
        let mut nodes = vec![HtmlNode::Root {
            children: Vec::new(),
        }];
        let mut stack: Vec<usize> = vec![0];
        let bytes = html.as_bytes();
        let len = bytes.len();
        let mut i = 0;

        while i < len {
            let current = *stack.last().unwrap_or(&0);
            let cur_tag = match &nodes[current] {
                HtmlNode::Element(el) => Some(el.tag.as_str()),
                _ => None,
            };

            // Inside <script>/<style>/<noscript>/<template>/<textarea>, consume until </tag>.
            if let Some(raw_tag) = cur_tag.filter(|t| RAW_TEXT_TAGS.contains(t)) {
                let close_pat = format!("</{}", raw_tag);
                if let Some(rel) = find_ascii_case_insensitive(&html[i..], &close_pat) {
                    let end = i + rel;
                    if end > i {
                        let txt = decode_entities(&html[i..end]);
                        push_text(&mut nodes, current, txt);
                    }
                    if let Some(gt) = html[end..].find('>') {
                        i = end + gt + 1;
                    } else {
                        i = len;
                    }
                    if stack.len() > 1 {
                        stack.pop();
                    }
                    continue;
                } else {
                    break;
                }
            }

            let Some(rel_lt) = html[i..].find('<') else {
                let tail = decode_entities(&html[i..]);
                push_text(&mut nodes, current, tail);
                break;
            };

            if rel_lt > 0 {
                let txt = decode_entities(&html[i..i + rel_lt]);
                push_text(&mut nodes, current, txt);
                i += rel_lt;
            }

            // Comment `<!-- ... -->`
            if html[i..].starts_with("<!--") {
                if let Some(rel_end) = html[i + 4..].find("-->") {
                    i += 4 + rel_end + 3;
                } else {
                    break;
                }
                continue;
            }

            // CDATA or DOCTYPE/processing instruction
            if html[i..].starts_with("<![CDATA[") {
                if let Some(rel_end) = html[i + 9..].find("]]>") {
                    let txt = &html[i + 9..i + 9 + rel_end];
                    push_text(&mut nodes, current, txt.to_string());
                    i += 9 + rel_end + 3;
                } else {
                    break;
                }
                continue;
            }
            if html[i..].starts_with("<!") || html[i..].starts_with("<?") {
                if let Some(rel_gt) = find_tag_close(&html[i..]) {
                    i += rel_gt + 1;
                } else {
                    i += 1;
                }
                continue;
            }

            let Some(rel_gt) = find_tag_close(&html[i..]) else {
                let tail = decode_entities(&html[i..]);
                push_text(&mut nodes, current, tail);
                break;
            };

            let tag_inner = &html[i + 1..i + rel_gt];
            i += rel_gt + 1;

            let trimmed = tag_inner.trim();
            if trimmed.is_empty() {
                continue;
            }

            if let Some(close_name) = trimmed.strip_prefix('/') {
                let close_tag = close_name
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if let Some(pos) = stack.iter().rposition(
                    |&nid| matches!(&nodes[nid], HtmlNode::Element(el) if el.tag == close_tag),
                ) {
                    if pos > 0 {
                        stack.truncate(pos);
                    }
                }
                continue;
            }

            let self_closing = trimmed.ends_with('/');
            let tag_spec = trimmed.trim_end_matches('/').trim();
            let (tag_name, attrs) = parse_tag_and_attrs(tag_spec);
            if tag_name.is_empty() {
                continue;
            }

            // Auto-close optional sibling elements so malformed SERPs don't nest forever.
            auto_close_optional(&mut stack, &nodes, &tag_name);
            let parent = *stack.last().unwrap_or(&0);
            let new_id = nodes.len();
            nodes.push(HtmlNode::Element(HtmlElement {
                tag: tag_name.clone(),
                attrs,
                children: Vec::new(),
                parent: Some(parent),
            }));
            add_child(&mut nodes, parent, new_id);

            if !self_closing && !VOID_TAGS.contains(&tag_name.as_str()) {
                stack.push(new_id);
            }
        }

        Self { nodes }
    }

    pub fn element(&self, id: usize) -> Option<&HtmlElement> {
        match self.nodes.get(id) {
            Some(HtmlNode::Element(el)) => Some(el),
            _ => None,
        }
    }

    pub fn attr(&self, id: usize, name: &str) -> Option<&str> {
        self.element(id)
            .and_then(|el| el.attrs.get(&name.to_ascii_lowercase()).map(String::as_str))
    }

    pub fn has_class(&self, id: usize, class_name: &str) -> bool {
        self.attr(id, "class")
            .is_some_and(|c| c.split_ascii_whitespace().any(|tok| tok == class_name))
    }

    pub fn ancestors(&self, id: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut cur = self.element(id).and_then(|el| el.parent);
        while let Some(p) = cur {
            if p == 0 {
                break;
            }
            out.push(p);
            cur = self.element(p).and_then(|el| el.parent);
        }
        out
    }

    /// Depth-first pre-order descendant element IDs inside `root_id` (excluding `root_id`).
    pub fn descendants(&self, root_id: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack: Vec<usize> = self.children(root_id).iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            if matches!(self.nodes.get(id), Some(HtmlNode::Element(_))) {
                out.push(id);
                for &child in self.children(id).iter().rev() {
                    stack.push(child);
                }
            }
        }
        out
    }

    pub fn children(&self, id: usize) -> &[usize] {
        match self.nodes.get(id) {
            Some(HtmlNode::Root { children }) => children.as_slice(),
            Some(HtmlNode::Element(el)) => el.children.as_slice(),
            _ => &[],
        }
    }

    /// Selects elements matching `predicate` in document order within `scope` (`0` = full document).
    pub fn select_all<F>(&self, scope: usize, mut predicate: F) -> Vec<usize>
    where
        F: FnMut(usize, &HtmlElement) -> bool,
    {
        let mut out = Vec::new();
        for id in self.descendants(scope) {
            if let Some(el) = self.element(id) {
                if predicate(id, el) {
                    out.push(id);
                }
            }
        }
        out
    }

    pub fn select_first<F>(&self, scope: usize, mut predicate: F) -> Option<usize>
    where
        F: FnMut(usize, &HtmlElement) -> bool,
    {
        for id in self.descendants(scope) {
            if let Some(el) = self.element(id) {
                if predicate(id, el) {
                    return Some(id);
                }
            }
        }
        None
    }

    /// Visible text of `el_id`: inline tags preserve contiguous words (`<b>select</b>!`
    /// -> `select!`), block tags insert word separation, invisible tags are skipped.
    pub fn text(&self, el_id: usize) -> String {
        enum Step {
            Visit(usize),
            Gap,
        }
        let mut buf = String::new();
        let mut stack: Vec<Step> = self
            .children(el_id)
            .iter()
            .rev()
            .copied()
            .map(Step::Visit)
            .collect();
        while let Some(step) = stack.pop() {
            match step {
                Step::Gap => buf.push(' '),
                Step::Visit(nid) => match self.nodes.get(nid) {
                    Some(HtmlNode::Text(t)) => buf.push_str(t),
                    Some(HtmlNode::Element(el)) => {
                        if INVISIBLE_TAGS.contains(&el.tag.as_str()) {
                            continue;
                        }
                        let block = BLOCK_TAGS.contains(&el.tag.as_str());
                        if block {
                            stack.push(Step::Gap);
                        }
                        for &c in el.children.iter().rev() {
                            stack.push(Step::Visit(c));
                        }
                        if block {
                            stack.push(Step::Gap);
                        }
                    }
                    _ => {}
                },
            }
        }
        buf.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

fn push_text(nodes: &mut Vec<HtmlNode>, parent: usize, text: String) {
    if text.is_empty() {
        return;
    }
    let tid = nodes.len();
    nodes.push(HtmlNode::Text(text));
    add_child(nodes, parent, tid);
}

fn add_child(nodes: &mut [HtmlNode], parent: usize, child: usize) {
    match nodes.get_mut(parent) {
        Some(HtmlNode::Root { children }) => children.push(child),
        Some(HtmlNode::Element(el)) => el.children.push(child),
        _ => {}
    }
}

fn auto_close_optional(stack: &mut Vec<usize>, nodes: &[HtmlNode], next_tag: &str) {
    let close_set: &[&str] = match next_tag {
        "li" => &["li"],
        "dt" | "dd" => &["dt", "dd"],
        "p" => &["p"],
        "tr" => &["tr", "td", "th"],
        "td" | "th" => &["td", "th"],
        _ => return,
    };
    while stack.len() > 1 {
        let top = *stack.last().unwrap();
        let Some(HtmlNode::Element(el)) = nodes.get(top) else {
            break;
        };
        if close_set.contains(&el.tag.as_str()) {
            stack.pop();
        } else {
            break;
        }
    }
}

fn find_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    for i in 0..=h.len() - n.len() {
        if h[i..i + n.len()]
            .iter()
            .zip(n.iter())
            .all(|(a, b)| a.to_ascii_lowercase() == *b)
        {
            return Some(i);
        }
    }
    None
}

fn find_tag_close(s: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (idx, ch) in s.char_indices() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else {
            match ch {
                '"' | '\'' => quote = Some(ch),
                '>' => return Some(idx),
                _ => {}
            }
        }
    }
    None
}

fn parse_tag_and_attrs(spec: &str) -> (String, HashMap<String, String>) {
    let mut attrs = HashMap::new();
    let mut idx = 0;
    let bytes = spec.as_bytes();
    let len = bytes.len();

    while idx < len && bytes[idx].is_ascii_whitespace() {
        idx += 1;
    }
    let name_start = idx;
    while idx < len && !bytes[idx].is_ascii_whitespace() {
        idx += 1;
    }
    let tag = spec[name_start..idx].to_ascii_lowercase();

    while idx < len {
        while idx < len && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= len {
            break;
        }
        let k_start = idx;
        while idx < len && !bytes[idx].is_ascii_whitespace() && bytes[idx] != b'=' {
            idx += 1;
        }
        let key = spec[k_start..idx].to_ascii_lowercase();
        if key.is_empty() {
            idx += 1;
            continue;
        }
        while idx < len && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx < len && bytes[idx] == b'=' {
            idx += 1;
            while idx < len && bytes[idx].is_ascii_whitespace() {
                idx += 1;
            }
            if idx < len && (bytes[idx] == b'"' || bytes[idx] == b'\'') {
                let q = bytes[idx];
                idx += 1;
                let v_start = idx;
                while idx < len && bytes[idx] != q {
                    idx += 1;
                }
                let val = decode_entities(&spec[v_start..idx]);
                attrs.insert(key, val);
                if idx < len {
                    idx += 1;
                }
            } else {
                let v_start = idx;
                while idx < len && !bytes[idx].is_ascii_whitespace() {
                    idx += 1;
                }
                let val = decode_entities(&spec[v_start..idx]);
                attrs.insert(key, val);
            }
        } else {
            attrs.insert(key, String::new());
        }
    }

    (tag, attrs)
}

/// Raw item parsed from RSS 2.0 or Atom feeds.
#[derive(Debug, Clone)]
pub struct FeedItem {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub published: Option<String>,
}

/// Parses RSS 2.0 `<item>` and Atom `<entry>` feeds into clean records.
pub fn parse_rss_or_atom(body: &str) -> Vec<FeedItem> {
    let mut out = Vec::new();
    for item in rss_blocks(body) {
        let title = tag_inner(item, &["title"]).unwrap_or_default();
        let url = tag_inner(item, &["link"])
            .filter(|u| u.starts_with("http"))
            .or_else(|| atom_link_href(item))
            .or_else(|| tag_inner(item, &["id"]).filter(|u| u.starts_with("http")))
            .unwrap_or_default();
        let snippet = tag_inner(item, &["description", "summary", "content"]).unwrap_or_default();
        let published =
            tag_inner(item, &["pubDate", "published", "updated"]).and_then(|d| parse_date_iso(&d));
        let clean_title = strip_html_tags(&title);
        if !url.starts_with("http") || clean_title.trim().is_empty() {
            continue;
        }
        let clean_snippet: String = strip_html_tags(&snippet).chars().take(420).collect();
        out.push(FeedItem {
            title: clean_title,
            url,
            snippet: clean_snippet,
            published,
        });
    }
    out
}

pub fn parse_date_iso(date: &str) -> Option<String> {
    let trimmed = date.trim();
    let bytes = trimmed.as_bytes();
    // Prove every byte of `YYYY-MM-DD` is ASCII before slicing by index: a
    // multi-byte character at bytes 8..10 would otherwise be split in half.
    if bytes.len() >= 10
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return Some(trimmed[..10].to_string());
    }
    // RFC-822: "Thu, 31 Jul 2026 07:00:00 GMT" -> "2026-07-31"
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if parts.len() < 4 {
        return None;
    }
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|m| parts[2].starts_with(m))?;
    let day = parts[1].parse::<u32>().ok()?;
    let year = parts[3].parse::<u32>().ok()?;
    Some(format!("{year:04}-{:02}-{day:02}", month + 1))
}

fn rss_blocks(body: &str) -> Vec<&str> {
    let mut items = Vec::new();
    for tag in ["item", "entry"] {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let mut from = 0;
        while let Some(rel) = body[from..].find(&open) {
            let start = from + rel;
            let Some(rel_end) = body[start..].find(&close) else {
                break;
            };
            items.push(&body[start..start + rel_end]);
            from = start + rel_end + close.len();
        }
    }
    items
}

pub fn tag_inner(block: &str, names: &[&str]) -> Option<String> {
    for name in names {
        let open = format!("<{name}");
        let Some(pos) = block.find(&open) else {
            continue;
        };
        let after = &block[pos + open.len()..];
        let Some(gt) = after.find('>') else {
            continue;
        };
        let attr_part = &after[..gt];
        if !attr_part.is_empty() && !attr_part.starts_with(|c: char| c.is_ascii_whitespace()) {
            continue;
        }
        let body = &after[gt + 1..];
        let close = format!("</{name}>");
        let Some(end) = body.find(&close) else {
            continue;
        };
        return Some(decode_entities(&body[..end]));
    }
    None
}

fn atom_link_href(block: &str) -> Option<String> {
    let mut rest = block;
    while let Some(pos) = rest.find("<link") {
        let after = &rest[pos + 5..];
        let gt = after.find('>')?;
        let attrs_raw = &after[..gt];
        let (_, attrs) = parse_tag_and_attrs(&format!("link {attrs_raw}"));
        let rel = attrs.get("rel").map(String::as_str).unwrap_or("alternate");
        if rel == "alternate" || !attrs.contains_key("rel") {
            if let Some(href) = attrs.get("href").filter(|h| h.starts_with("http")) {
                return Some(href.clone());
            }
        }
        rest = &after[gt + 1..];
    }
    None
}

#[cfg(test)]
mod tests {
    use super::parse_date_iso;

    #[test]
    fn parses_iso_and_rfc822_dates() {
        assert_eq!(
            parse_date_iso("2026-12-03T10:00:00Z").as_deref(),
            Some("2026-12-03")
        );
        assert_eq!(
            parse_date_iso(" 2026-12-03 ").as_deref(),
            Some("2026-12-03")
        );
        assert_eq!(
            parse_date_iso("Thu, 31 Jul 2026 07:00:00 GMT").as_deref(),
            Some("2026-07-31")
        );
    }

    /// `trimmed[..4]` / `trimmed[..10]` used to be checked for ASCII only after
    /// slicing. A multi-byte character in that window must be rejected, not
    /// split.
    #[test]
    fn a_multi_byte_date_never_panics() {
        // `é` occupies the bytes the old code sliced at 8..10.
        assert_eq!(parse_date_iso("2026-12-é and more"), None);
        // Short multi-byte strings must not be indexed into at all.
        assert_eq!(parse_date_iso("éééééé"), None);
        assert_eq!(parse_date_iso("2026-12-é"), None);
    }
}
