//! Emmet abbreviations, expanded in-house for Tab in HTML, JSX / TSX and
//! CSS. Markup supports elements, `#id`, `.class`, `[attr=value]`,
//! `{text}`, the `>` `+` `^` operators, `(groups)`, `*N` and `$`
//! numbering (`$$`, `$@-`, `$@3`); `!` is the HTML5 page. CSS supports
//! the common property abbreviations (`m10`, `p10-20`, `w100p`, `dib`,
//! `c#fff`, `m10!`).
//!
//! The result is a snippet body (see [`crate::snippets::expand`]): empty
//! attribute values and empty elements become tab stops.

/// What kind of file the abbreviation is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    Html,
    /// JSX / TSX: `className`, `htmlFor`, self-closing void elements.
    Jsx,
    Css,
}

/// Most elements one abbreviation may produce (`div*100000` is a typo).
const MAX_ELEMENTS: usize = 1000;

/// The abbreviation that ends at the caret and its expansion: (length in
/// bytes of the abbreviation before the caret, snippet body). `before` is
/// the document text up to the caret; `indent` one indentation level.
/// `None` when the text before the caret is not an abbreviation worth
/// expanding there (Tab then does what it normally does).
pub fn expand_at(before: &str, syntax: Syntax, indent: &str) -> Option<(usize, String)> {
    let line = before.rsplit('\n').next().unwrap_or(before);
    match syntax {
        Syntax::Css => {
            let start = css_start(line)?;
            if css_depth(before) == 0 {
                return None;
            }
            let body = expand_css(&line[start..])?;
            Some((line.len() - start, body))
        }
        Syntax::Html | Syntax::Jsx => {
            let start = markup_start(line)?;
            let prefix = &line[..start];
            if inside_tag(prefix) {
                return None;
            }
            if syntax == Syntax::Jsx && !jsx_context(prefix) {
                return None;
            }
            let body = expand_markup(&line[start..], syntax, indent)?;
            Some((line.len() - start, body))
        }
    }
}

// ----- Markup: extraction ------------------------------------------------------

fn is_abbreviation_char(c: char) -> bool {
    c.is_alphanumeric() || "-_.#+^*$@!:>".contains(c)
}

/// Byte start of the abbreviation at the end of `line`, scanning back over
/// abbreviation characters, `[…]`, `{…}` and balanced `(…)`.
fn markup_start(line: &str) -> Option<usize> {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let (mut brace, mut bracket, mut paren) = (0usize, 0usize, 0usize);
    let mut i = chars.len();
    while i > 0 {
        let (pos, c) = chars[i - 1];
        if brace > 0 || bracket > 0 {
            match c {
                '}' if brace > 0 => brace += 1,
                '{' if brace > 0 => brace -= 1,
                ']' if bracket > 0 => bracket += 1,
                '[' if bracket > 0 => bracket -= 1,
                '\n' => return None,
                _ => {}
            }
            i -= 1;
            continue;
        }
        match c {
            '}' => brace += 1,
            ']' => bracket += 1,
            ')' => paren += 1,
            '(' if paren == 0 => break,
            '(' => paren -= 1,
            // The end of an HTML tag (`<div>ul`) is not an operator.
            '>' if inside_tag(&line[..pos]) => break,
            c if is_abbreviation_char(c) => {}
            _ => break,
        }
        i -= 1;
    }
    if brace > 0 || bracket > 0 || paren > 0 {
        return None;
    }
    let start = chars.get(i).map_or(line.len(), |(p, _)| *p);
    let abbreviation = &line[start..];
    let first = abbreviation.chars().next()?;
    (!matches!(first, '>' | '+' | '^' | '*' | ')')).then_some(start)
}

/// Whether `prefix` ends inside an unclosed `<tag …`.
fn inside_tag(prefix: &str) -> bool {
    prefix
        .rfind('<')
        .is_some_and(|lt| prefix.rfind('>').is_none_or(|gt| gt < lt))
}

/// JSX only expands where markup can start: at the start of a line, after
/// a tag, `(`, `?`, `:`, `&&`, `||` or `return`.
fn jsx_context(prefix: &str) -> bool {
    let prefix = prefix.trim_end();
    prefix.is_empty()
        || ['>', '(', '?', ':'].iter().any(|c| prefix.ends_with(*c))
        || ["&&", "||"].iter().any(|s| prefix.ends_with(s))
        || prefix
            .strip_suffix("return")
            .is_some_and(|rest| !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
}

// ----- Markup: parsing -----------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
struct Element {
    name: String,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, Option<String>)>,
    text: Option<String>,
    repeat: usize,
    children: Vec<Node>,
}

impl Element {
    /// `{text}` alone: a text node.
    fn is_text(&self) -> bool {
        self.name.is_empty()
            && self.id.is_none()
            && self.classes.is_empty()
            && self.attrs.is_empty()
            && self.text.is_some()
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Element(Element),
    Group { nodes: Vec<Node>, repeat: usize },
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn parse(abbreviation: &str) -> Option<Vec<Node>> {
        let mut parser = Parser {
            chars: abbreviation.chars().collect(),
            pos: 0,
        };
        let nodes = parser.abbreviation()?;
        (parser.pos == parser.chars.len()).then_some(nodes)
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.pos += 1;
        }
        found
    }

    /// A whole abbreviation (or a group's inside): `^` past this level
    /// keeps adding siblings here.
    fn abbreviation(&mut self) -> Option<Vec<Node>> {
        let mut out = Vec::new();
        loop {
            let (nodes, climbs) = self.sequence()?;
            out.extend(nodes);
            if climbs == 0 {
                return Some(out);
            }
        }
    }

    /// Siblings joined by `+`; `>` nests the next ones in the last. Returns
    /// how many levels a trailing `^` climbs (the next item belongs there).
    fn sequence(&mut self) -> Option<(Vec<Node>, usize)> {
        let mut nodes = Vec::new();
        loop {
            nodes.push(self.item()?);
            match self.peek() {
                Some('+') => self.pos += 1,
                Some('>') => {
                    self.pos += 1;
                    let (children, climbs) = self.sequence()?;
                    match nodes.last_mut()? {
                        Node::Element(element) => element.children.extend(children),
                        Node::Group { .. } => return None,
                    }
                    match climbs {
                        0 => return Some((nodes, 0)),
                        1 => {}
                        n => return Some((nodes, n - 1)),
                    }
                }
                Some('^') => {
                    let mut climbs = 0;
                    while self.eat('^') {
                        climbs += 1;
                    }
                    return Some((nodes, climbs));
                }
                _ => return Some((nodes, 0)),
            }
        }
    }

    fn item(&mut self) -> Option<Node> {
        if self.eat('(') {
            let nodes = self.abbreviation()?;
            if !self.eat(')') {
                return None;
            }
            let repeat = self.repeat()?;
            return Some(Node::Group { nodes, repeat });
        }
        let mut element = Element {
            name: self.take_while(|c| c.is_alphanumeric() || "-_:$@!".contains(c)),
            ..Element::default()
        };
        loop {
            match self.peek() {
                Some('#') => {
                    self.pos += 1;
                    element.id = Some(self.selector_name()?);
                }
                Some('.') => {
                    self.pos += 1;
                    let class = self.selector_name()?;
                    element.classes.push(class);
                }
                Some('[') => {
                    self.pos += 1;
                    self.attributes(&mut element.attrs)?;
                }
                Some('{') => {
                    self.pos += 1;
                    element.text = Some(self.text()?);
                }
                _ => break,
            }
        }
        element.repeat = self.repeat()?;
        let empty = element.name.is_empty()
            && element.id.is_none()
            && element.classes.is_empty()
            && element.attrs.is_empty()
            && element.text.is_none();
        (!empty).then_some(Node::Element(element))
    }

    fn take_while(&mut self, keep: impl Fn(char) -> bool) -> String {
        let start = self.pos;
        while self.peek().is_some_and(&keep) {
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    fn selector_name(&mut self) -> Option<String> {
        let name = self.take_while(|c| c.is_alphanumeric() || "-_:$@".contains(c));
        (!name.is_empty()).then_some(name)
    }

    /// `*N` (1 without one).
    fn repeat(&mut self) -> Option<usize> {
        if !self.eat('*') {
            return Some(1);
        }
        let digits = self.take_while(|c| c.is_ascii_digit());
        digits.parse().ok().filter(|n| *n >= 1)
    }

    /// The inside of `[…]` after the `[`: `a`, `a=b`, `a="b c"`, `a='b'`.
    fn attributes(&mut self, attrs: &mut Vec<(String, Option<String>)>) -> Option<()> {
        loop {
            while self.eat(' ') {}
            if self.eat(']') {
                return Some(());
            }
            let name = self.take_while(|c| !matches!(c, '=' | ' ' | ']' | '"' | '\''));
            if name.is_empty() {
                return None;
            }
            let value = if self.eat('=') {
                Some(match self.peek()? {
                    quote @ ('"' | '\'') => {
                        self.pos += 1;
                        let value = self.take_while(|c| c != quote);
                        if !self.eat(quote) {
                            return None;
                        }
                        value
                    }
                    _ => self.take_while(|c| !matches!(c, ' ' | ']')),
                })
            } else {
                None
            };
            attrs.push((name, value));
        }
    }

    /// The inside of `{…}` after the `{` (nested braces kept).
    fn text(&mut self) -> Option<String> {
        let mut depth = 1;
        let mut text = String::new();
        loop {
            let c = self.peek()?;
            self.pos += 1;
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(text);
                    }
                }
                _ => {}
            }
            text.push(c);
        }
    }
}

// ----- Markup: expansion -----------------------------------------------------------

/// An element after repeating and numbering.
#[derive(Debug, Clone, PartialEq)]
enum Out {
    Tag {
        name: String,
        attrs: Vec<(String, Option<String>)>,
        text: Option<String>,
        children: Vec<Out>,
    },
    Text(String),
}

/// Which copy of the nearest repeated element or group this is.
#[derive(Debug, Clone, Copy)]
struct Repeat {
    index: usize,
    count: usize,
}

/// Replaces `$` runs with the copy number: `$$` pads to two digits,
/// `$@-` counts down, `$@3` starts at 3.
fn number(text: &str, repeat: Repeat) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let mut width = 0;
        while chars.get(i) == Some(&'$') {
            width += 1;
            i += 1;
        }
        let (mut reverse, mut base) = (false, 1);
        if chars.get(i) == Some(&'@') {
            i += 1;
            if chars.get(i) == Some(&'-') {
                reverse = true;
                i += 1;
            }
            let start = i;
            while chars.get(i).is_some_and(char::is_ascii_digit) {
                i += 1;
            }
            if i > start {
                base = chars[start..i]
                    .iter()
                    .collect::<String>()
                    .parse()
                    .unwrap_or(1);
            }
        }
        let value = if reverse {
            base + repeat.count - repeat.index
        } else {
            base + repeat.index - 1
        };
        out.push_str(&format!("{value:0width$}"));
    }
    out
}

/// The tag `.class` stands for inside `parent`.
fn implicit_name(parent: &str) -> &'static str {
    match parent {
        "ul" | "ol" => "li",
        "table" | "tbody" | "thead" | "tfoot" => "tr",
        "tr" => "td",
        "select" | "optgroup" => "option",
        "audio" | "video" => "source",
        p if is_inline(p) => "span",
        _ => "div",
    }
}

/// Attributes an element gets by default (value `None` = a tab stop).
fn default_attrs(name: &str) -> Vec<(String, Option<String>)> {
    let attr = |n: &str, v: Option<&str>| (n.to_string(), v.map(str::to_string));
    if let Some(kind) = name.strip_prefix("input:") {
        return vec![attr("type", Some(kind)), attr("name", None)];
    }
    match name {
        "a" => vec![attr("href", None)],
        "img" => vec![attr("src", None), attr("alt", None)],
        "input" => vec![attr("type", Some("text"))],
        "link" => vec![attr("rel", Some("stylesheet")), attr("href", None)],
        "form" => vec![attr("action", None)],
        "label" => vec![attr("for", None)],
        "iframe" | "video" | "audio" | "source" | "embed" => vec![attr("src", None)],
        "option" => vec![attr("value", None)],
        "meta" => vec![attr("name", None), attr("content", None)],
        _ => Vec::new(),
    }
}

fn expand_nodes(nodes: &[Node], repeat: Repeat, parent: &str, out: &mut Vec<Out>) -> Option<()> {
    for node in nodes {
        match node {
            Node::Element(element) => {
                for index in 1..=element.repeat {
                    let here = if element.repeat > 1 {
                        Repeat {
                            index,
                            count: element.repeat,
                        }
                    } else {
                        repeat
                    };
                    out.push(expand_element(element, here, parent)?);
                    if out.len() > MAX_ELEMENTS {
                        return None;
                    }
                }
            }
            Node::Group {
                nodes,
                repeat: count,
            } => {
                for index in 1..=*count {
                    let here = if *count > 1 {
                        Repeat {
                            index,
                            count: *count,
                        }
                    } else {
                        repeat
                    };
                    expand_nodes(nodes, here, parent, out)?;
                    if out.len() > MAX_ELEMENTS {
                        return None;
                    }
                }
            }
        }
    }
    Some(())
}

fn expand_element(element: &Element, repeat: Repeat, parent: &str) -> Option<Out> {
    if element.is_text() {
        return Some(Out::Text(number(element.text.as_deref()?, repeat)));
    }
    let written = number(&element.name, repeat);
    let name = if written.is_empty() {
        implicit_name(parent).to_string()
    } else {
        written
    };
    let mut attrs = default_attrs(&name);
    let tag = name.split(':').next().unwrap_or(&name).to_string();
    let set =
        |attrs: &mut Vec<(String, Option<String>)>, key: String, value: Option<String>| match attrs
            .iter_mut()
            .find(|(k, _)| *k == key)
        {
            Some(slot) => slot.1 = value,
            None => attrs.push((key, value)),
        };
    if let Some(id) = &element.id {
        set(&mut attrs, "id".into(), Some(number(id, repeat)));
    }
    if !element.classes.is_empty() {
        let classes: Vec<String> = element.classes.iter().map(|c| number(c, repeat)).collect();
        set(&mut attrs, "class".into(), Some(classes.join(" ")));
    }
    for (key, value) in &element.attrs {
        set(
            &mut attrs,
            number(key, repeat),
            value.as_deref().map(|v| number(v, repeat)),
        );
    }
    let mut children = Vec::new();
    expand_nodes(&element.children, repeat, &tag, &mut children)?;
    Some(Out::Tag {
        name: tag,
        attrs,
        text: element.text.as_deref().map(|t| number(t, repeat)),
        children,
    })
}

// ----- Markup: output --------------------------------------------------------------

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

const INLINE: &[&str] = &[
    "a", "abbr", "acronym", "b", "bdi", "bdo", "big", "br", "button", "cite", "code", "data",
    "del", "dfn", "em", "i", "img", "input", "ins", "kbd", "label", "mark", "q", "s", "samp",
    "select", "small", "span", "strike", "strong", "sub", "sup", "textarea", "time", "tt", "u",
    "var",
];

const TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "menu",
    "meta",
    "meter",
    "nav",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "picture",
    "pre",
    "progress",
    "q",
    "s",
    "samp",
    "script",
    "section",
    "select",
    "slot",
    "small",
    "source",
    "span",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "svg",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];

fn is_inline(name: &str) -> bool {
    INLINE.contains(&name)
}

/// Whether a written element name may be expanded: a known HTML tag, a
/// custom element (`my-card`), or in JSX a component (`Button`).
fn is_valid_name(name: &str, syntax: Syntax) -> bool {
    let base = name.split(':').next().unwrap_or(name);
    // Numbered names (`h$`) are checked as written.
    let base: String = base.chars().filter(|c| *c != '$' && *c != '@').collect();
    TAGS.contains(&base.as_str())
        || (base.contains('-') && base.starts_with(|c: char| c.is_ascii_lowercase()))
        || (syntax == Syntax::Jsx && base.starts_with(|c: char| c.is_ascii_uppercase()))
        || name.starts_with("h$")
}

fn names_valid(nodes: &[Node], syntax: Syntax) -> bool {
    nodes.iter().all(|node| match node {
        Node::Element(element) => {
            (element.name.is_empty() || is_valid_name(&element.name, syntax))
                && names_valid(&element.children, syntax)
        }
        Node::Group { nodes, .. } => names_valid(nodes, syntax),
    })
}

/// Escapes text for a snippet body.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '$' | '}' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

struct Writer<'a> {
    syntax: Syntax,
    indent: &'a str,
    stops: u32,
}

impl Writer<'_> {
    fn stop(&mut self) -> String {
        self.stops += 1;
        format!("${}", self.stops)
    }

    fn is_inline(out: &Out) -> bool {
        match out {
            Out::Text(_) => true,
            Out::Tag { name, .. } => is_inline(name),
        }
    }

    /// `nodes` one after another: on one line when all are inline, else
    /// one per line at `depth`.
    fn list(&mut self, nodes: &[Out], depth: usize) -> String {
        if nodes.iter().all(Self::is_inline) {
            return nodes.iter().map(|n| self.node(n, depth)).collect();
        }
        let pad = self.indent.repeat(depth);
        nodes
            .iter()
            .map(|n| self.node(n, depth))
            .collect::<Vec<_>>()
            .join(&format!("\n{pad}"))
    }

    /// One node; its first line has no indentation, later lines are
    /// indented for `depth`.
    fn node(&mut self, node: &Out, depth: usize) -> String {
        let (name, attrs, text, children) = match node {
            Out::Text(text) => return escape(text),
            Out::Tag {
                name,
                attrs,
                text,
                children,
            } => (name, attrs, text, children),
        };
        let mut out = format!("<{name}");
        for (key, value) in attrs {
            let key = match (self.syntax, key.as_str()) {
                (Syntax::Jsx, "class") => "className",
                (Syntax::Jsx, "for") => "htmlFor",
                _ => key.as_str(),
            };
            let value = match value.as_deref() {
                Some(v) if !v.is_empty() => escape(v).replace('"', "&quot;"),
                _ => self.stop(),
            };
            out.push_str(&format!(" {key}=\"{value}\""));
        }
        if VOID.contains(&name.as_str()) && children.is_empty() && text.is_none() {
            out.push_str(if self.syntax == Syntax::Jsx {
                " />"
            } else {
                ">"
            });
            return out;
        }
        out.push('>');
        let text = text.as_deref().map(escape);
        if children.is_empty() {
            let content = text.unwrap_or_else(|| self.stop());
            out.push_str(&content);
        } else if children.iter().all(Self::is_inline) {
            out.push_str(text.as_deref().unwrap_or_default());
            out.push_str(&self.list(children, depth));
        } else {
            let inner = self.indent.repeat(depth + 1);
            out.push('\n');
            if let Some(text) = text {
                out.push_str(&format!("{inner}{text}\n"));
            }
            out.push_str(&inner);
            out.push_str(&self.list(children, depth + 1));
            out.push('\n');
            out.push_str(&self.indent.repeat(depth));
        }
        out.push_str(&format!("</{name}>"));
        out
    }
}

fn html_page(indent: &str) -> String {
    [
        "<!DOCTYPE html>",
        "<html lang=\"en\">",
        "<head>",
        &format!("{indent}<meta charset=\"UTF-8\">"),
        &format!(
            "{indent}<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">"
        ),
        &format!("{indent}<title>${{1:Document}}</title>"),
        "</head>",
        "<body>",
        &format!("{indent}$2"),
        "</body>",
        "</html>",
    ]
    .join("\n")
}

/// Expands a markup abbreviation to a snippet body; `None` when it does
/// not parse or names something that isn't an element.
pub fn expand_markup(abbreviation: &str, syntax: Syntax, indent: &str) -> Option<String> {
    if matches!(abbreviation, "!" | "html:5") {
        return (syntax == Syntax::Html).then(|| html_page(indent));
    }
    let nodes = Parser::parse(abbreviation)?;
    let text_only = nodes
        .iter()
        .all(|n| matches!(n, Node::Element(e) if e.is_text()));
    if text_only || !names_valid(&nodes, syntax) {
        return None;
    }
    let mut out = Vec::new();
    expand_nodes(&nodes, Repeat { index: 1, count: 1 }, "", &mut out)?;
    let mut writer = Writer {
        syntax,
        indent,
        stops: 0,
    };
    Some(writer.list(&out, 0))
}

// ----- CSS -----------------------------------------------------------------------

/// Byte start of a CSS abbreviation at the end of `line`: a word of
/// `[a-z0-9.#%!-]` starting with a letter, at the start of a declaration.
fn css_start(line: &str) -> Option<usize> {
    let start = line
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_alphanumeric() || ".#%!-".contains(*c))
        .last()
        .map(|(i, _)| i)?;
    let word = &line[start..];
    if !word.starts_with(|c: char| c.is_ascii_lowercase()) {
        return None;
    }
    let prefix = line[..start].trim_end();
    (prefix.is_empty() || prefix.ends_with('{') || prefix.ends_with(';')).then_some(start)
}

/// Rule nesting depth at the end of `text` (comments and strings skipped).
fn css_depth(text: &str) -> usize {
    let mut depth = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            quote @ ('"' | '\'') => {
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        chars.next();
                    } else if c == quote || c == '\n' {
                        break;
                    }
                }
            }
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

/// Abbreviations that stand for a whole declaration.
const CSS_KEYWORDS: &[(&str, &str)] = &[
    ("d", "display: block"),
    ("db", "display: block"),
    ("di", "display: inline"),
    ("dib", "display: inline-block"),
    ("df", "display: flex"),
    ("dif", "display: inline-flex"),
    ("dg", "display: grid"),
    ("dig", "display: inline-grid"),
    ("dn", "display: none"),
    ("dt", "display: table"),
    ("dtc", "display: table-cell"),
    ("poa", "position: absolute"),
    ("por", "position: relative"),
    ("pof", "position: fixed"),
    ("pos", "position: static"),
    ("poss", "position: sticky"),
    ("fl", "float: left"),
    ("fr", "float: right"),
    ("fn", "float: none"),
    ("cb", "clear: both"),
    ("tac", "text-align: center"),
    ("tal", "text-align: left"),
    ("tar", "text-align: right"),
    ("taj", "text-align: justify"),
    ("tdn", "text-decoration: none"),
    ("tdu", "text-decoration: underline"),
    ("ttu", "text-transform: uppercase"),
    ("ttl", "text-transform: lowercase"),
    ("ttc", "text-transform: capitalize"),
    ("fwb", "font-weight: bold"),
    ("fwn", "font-weight: normal"),
    ("fsi", "font-style: italic"),
    ("fsn", "font-style: normal"),
    ("ovh", "overflow: hidden"),
    ("ova", "overflow: auto"),
    ("ovs", "overflow: scroll"),
    ("ovv", "overflow: visible"),
    ("curp", "cursor: pointer"),
    ("cud", "cursor: default"),
    ("bxz", "box-sizing: border-box"),
    ("bdn", "border: none"),
    ("lsn", "list-style: none"),
    ("wsnw", "white-space: nowrap"),
    ("vh", "visibility: hidden"),
    ("vv", "visibility: visible"),
    ("fdc", "flex-direction: column"),
    ("fdr", "flex-direction: row"),
    ("fww", "flex-wrap: wrap"),
    ("fwnw", "flex-wrap: nowrap"),
    ("jcc", "justify-content: center"),
    ("jcsb", "justify-content: space-between"),
    ("jcsa", "justify-content: space-around"),
    ("jcse", "justify-content: space-evenly"),
    ("jcfs", "justify-content: flex-start"),
    ("jcfe", "justify-content: flex-end"),
    ("aic", "align-items: center"),
    ("ais", "align-items: stretch"),
    ("aifs", "align-items: flex-start"),
    ("aife", "align-items: flex-end"),
    ("aib", "align-items: baseline"),
    ("asc", "align-self: center"),
    ("m0a", "margin: 0 auto"),
    ("usn", "user-select: none"),
    ("pen", "pointer-events: none"),
];

/// Property abbreviations that take values.
const CSS_PROPERTIES: &[(&str, &str)] = &[
    ("m", "margin"),
    ("mt", "margin-top"),
    ("mr", "margin-right"),
    ("mb", "margin-bottom"),
    ("ml", "margin-left"),
    ("p", "padding"),
    ("pt", "padding-top"),
    ("pr", "padding-right"),
    ("pb", "padding-bottom"),
    ("pl", "padding-left"),
    ("w", "width"),
    ("h", "height"),
    ("maw", "max-width"),
    ("mah", "max-height"),
    ("miw", "min-width"),
    ("mih", "min-height"),
    ("t", "top"),
    ("r", "right"),
    ("b", "bottom"),
    ("l", "left"),
    ("fz", "font-size"),
    ("fw", "font-weight"),
    ("lh", "line-height"),
    ("z", "z-index"),
    ("zi", "z-index"),
    ("op", "opacity"),
    ("bdrs", "border-radius"),
    ("bdw", "border-width"),
    ("g", "gap"),
    ("gap", "gap"),
    ("rg", "row-gap"),
    ("cg", "column-gap"),
    ("lts", "letter-spacing"),
    ("ti", "text-indent"),
    ("fx", "flex"),
    ("fg", "flex-grow"),
    ("fsh", "flex-shrink"),
    ("fb", "flex-basis"),
    ("ord", "order"),
    ("c", "color"),
    ("bgc", "background-color"),
    ("bg", "background"),
    ("bdc", "border-color"),
    ("olc", "outline-color"),
];

/// Properties whose bare numbers take no unit.
const UNITLESS: &[&str] = &[
    "z-index",
    "opacity",
    "font-weight",
    "flex",
    "flex-grow",
    "flex-shrink",
    "order",
];

const COLOR_PROPERTIES: &[&str] = &[
    "color",
    "background-color",
    "background",
    "border-color",
    "outline-color",
];

/// One value: `10` → `10px`, `1.5` → `1.5em`, `100p` → `100%`, `2r` →
/// `2rem`, `0` → `0`, `a` → `auto`.
fn css_value(token: &str, negative: bool, property: &str) -> Option<String> {
    if token == "a" || token == "auto" {
        return (!negative).then(|| "auto".to_string());
    }
    let digits = token
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(token.len());
    let (number, unit) = token.split_at(digits);
    if number.is_empty() || number.parse::<f64>().is_err() {
        return None;
    }
    let float = number.contains('.');
    let unit = match unit {
        "" if number.parse::<f64>() == Ok(0.0) => "",
        "" if UNITLESS.contains(&property) => "",
        "" if property == "line-height" && float => "",
        "" if float => "em",
        "" => "px",
        "p" => "%",
        "e" => "em",
        "r" => "rem",
        "x" => "ex",
        u @ ("px" | "em" | "rem" | "ex" | "vh" | "vw" | "vmin" | "vmax" | "%" | "pt" | "ch"
        | "fr" | "s" | "ms" | "deg") => u,
        _ => return None,
    };
    let sign = if negative { "-" } else { "" };
    Some(format!("{sign}{number}{unit}"))
}

/// `10-20`, `-10`, `10--5`, `0-a` → `["10px", "20px"]`, …
fn css_values(text: &str, property: &str) -> Option<Vec<String>> {
    let mut values = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let negative = rest.starts_with('-');
        if negative {
            rest = &rest[1..];
        }
        let end = rest.find('-').unwrap_or(rest.len());
        values.push(css_value(&rest[..end], negative, property)?);
        rest = &rest[end..];
        if let Some(next) = rest.strip_prefix('-') {
            if next.is_empty() {
                return None;
            }
            rest = next;
        }
    }
    (!values.is_empty() && values.len() <= 4).then_some(values)
}

fn hex_color(hex: &str) -> Option<String> {
    if hex.is_empty() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(match hex.len() {
        1 => hex.repeat(6),
        2 => hex.repeat(3),
        3 | 4 | 6 | 8 => hex.to_string(),
        _ => return None,
    })
}

/// Expands a CSS abbreviation to a declaration (`margin: 10px 20px;`).
pub fn expand_css(abbreviation: &str) -> Option<String> {
    let (abbreviation, important) = match abbreviation.strip_suffix('!') {
        Some(rest) => (rest, " !important"),
        None => (abbreviation, ""),
    };
    // `h1` is a selector, not `height: 1px`.
    if TAGS.contains(&abbreviation) {
        return None;
    }
    if let Some((_, declaration)) = CSS_KEYWORDS.iter().find(|(k, _)| *k == abbreviation) {
        return Some(escape(&format!("{declaration}{important};")));
    }
    let split = abbreviation
        .find(|c: char| !c.is_ascii_lowercase())
        .unwrap_or(abbreviation.len());
    let (alias, value) = abbreviation.split_at(split);
    let (_, property) = CSS_PROPERTIES.iter().find(|(k, _)| *k == alias)?;
    let value = if let Some(hex) = value.strip_prefix('#') {
        if !COLOR_PROPERTIES.contains(property) {
            return None;
        }
        format!("#{}", hex_color(hex)?)
    } else {
        css_values(value, property)?.join(" ")
    };
    Some(escape(&format!("{property}: {value}{important};")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(abbreviation: &str) -> String {
        expand_markup(abbreviation, Syntax::Html, "\t").unwrap_or_else(|| panic!("{abbreviation}"))
    }

    fn jsx(abbreviation: &str) -> String {
        expand_markup(abbreviation, Syntax::Jsx, "  ").unwrap_or_else(|| panic!("{abbreviation}"))
    }

    #[test]
    fn elements_ids_classes_and_default_attributes() {
        assert_eq!(html("div"), "<div>$1</div>");
        assert_eq!(html("div#main"), "<div id=\"main\">$1</div>");
        assert_eq!(html("p.lead.big"), "<p class=\"lead big\">$1</p>");
        assert_eq!(html(".box"), "<div class=\"box\">$1</div>");
        assert_eq!(html("#app"), "<div id=\"app\">$1</div>");
        assert_eq!(html("a"), "<a href=\"$1\">$2</a>");
        assert_eq!(html("img"), "<img src=\"$1\" alt=\"$2\">");
        assert_eq!(html("br"), "<br>");
        assert_eq!(html("input"), "<input type=\"text\">");
        assert_eq!(html("input:email"), "<input type=\"email\" name=\"$1\">");
        assert_eq!(html("my-card"), "<my-card>$1</my-card>");
    }

    #[test]
    fn attributes_and_text() {
        assert_eq!(
            html("a[href=/home title=\"Go home\"]{Home}"),
            "<a href=\"/home\" title=\"Go home\">Home</a>"
        );
        assert_eq!(
            html("td[colspan=2 data-x='a b']"),
            "<td colspan=\"2\" data-x=\"a b\">$1</td>"
        );
        assert_eq!(
            html("button[disabled]"),
            "<button disabled=\"$1\">$2</button>"
        );
        assert_eq!(html("p{Total {ok}}"), "<p>Total {ok\\}</p>");
        // Text alone is not an abbreviation (in JSX it is an expression).
        assert_eq!(expand_markup("{hello}", Syntax::Html, "\t"), None);
    }

    #[test]
    fn child_sibling_and_climb_operators() {
        assert_eq!(html("ul>li"), "<ul>\n\t<li>$1</li>\n</ul>");
        assert_eq!(html("h1+p"), "<h1>$1</h1>\n<p>$2</p>");
        assert_eq!(
            html("div>p>span"),
            "<div>\n\t<p><span>$1</span></p>\n</div>"
        );
        assert_eq!(
            html("div>ul>li^p"),
            "<div>\n\t<ul>\n\t\t<li>$1</li>\n\t</ul>\n\t<p>$2</p>\n</div>"
        );
        assert_eq!(
            html("div>section>p^^footer"),
            "<div>\n\t<section>\n\t\t<p>$1</p>\n\t</section>\n</div>\n<footer>$2</footer>"
        );
        // Climbing past the top stays at the top.
        assert_eq!(html("p>b^^^i"), "<p><b>$1</b></p>\n<i>$2</i>");
        assert_eq!(html("b>i^u"), "<b><i>$1</i></b><u>$2</u>");
        // Inline children stay on one line.
        assert_eq!(html("p>span+em"), "<p><span>$1</span><em>$2</em></p>");
        assert_eq!(html("div{Hi}>p"), "<div>\n\tHi\n\t<p>$1</p>\n</div>");
    }

    #[test]
    fn multiplication_and_numbering() {
        assert_eq!(
            html("ul>li.item$*3"),
            "<ul>\n\t<li class=\"item1\">$1</li>\n\t<li class=\"item2\">$2</li>\n\t<li class=\"item3\">$3</li>\n</ul>"
        );
        assert_eq!(html("li{Item $$}*2"), "<li>Item 01</li>\n<li>Item 02</li>");
        assert_eq!(
            html("li.n$@-*3"),
            "<li class=\"n3\">$1</li>\n<li class=\"n2\">$2</li>\n<li class=\"n1\">$3</li>"
        );
        assert_eq!(
            html("li#x$@5*2"),
            "<li id=\"x5\">$1</li>\n<li id=\"x6\">$2</li>"
        );
        assert_eq!(html("h$*2"), "<h1>$1</h1>\n<h2>$2</h2>");
        // Children see the nearest repeat's number.
        assert_eq!(
            html("ul>li*2>a{Link $}"),
            "<ul>\n\t<li><a href=\"$1\">Link 1</a></li>\n\t<li><a href=\"$2\">Link 2</a></li>\n</ul>"
        );
        assert_eq!(expand_markup("div*0", Syntax::Html, "\t"), None);
        assert_eq!(expand_markup("div*100000", Syntax::Html, "\t"), None);
    }

    #[test]
    fn groups() {
        assert_eq!(
            html("(header>nav)+main"),
            "<header>\n\t<nav>$1</nav>\n</header>\n<main>$2</main>"
        );
        assert_eq!(
            html("dl>(dt+dd)*2"),
            "<dl>\n\t<dt>$1</dt>\n\t<dd>$2</dd>\n\t<dt>$3</dt>\n\t<dd>$4</dd>\n</dl>"
        );
    }

    #[test]
    fn implicit_tag_names() {
        assert_eq!(
            html("ul>.item"),
            "<ul>\n\t<li class=\"item\">$1</li>\n</ul>"
        );
        assert_eq!(
            html("table>.row>.cell"),
            "<table>\n\t<tr class=\"row\">\n\t\t<td class=\"cell\">$1</td>\n\t</tr>\n</table>"
        );
        assert_eq!(html("span>.x"), "<span><span class=\"x\">$1</span></span>");
        assert_eq!(
            html("select>.o*2"),
            "<select>\n\t<option value=\"$1\" class=\"o\">$2</option>\n\t<option value=\"$3\" class=\"o\">$4</option>\n</select>"
        );
    }

    #[test]
    fn jsx_output() {
        assert_eq!(jsx("div.card"), "<div className=\"card\">$1</div>");
        assert_eq!(jsx("label[for=name]"), "<label htmlFor=\"name\">$1</label>");
        assert_eq!(jsx("img"), "<img src=\"$1\" alt=\"$2\" />");
        assert_eq!(jsx("Card>Button"), "<Card>\n  <Button>$1</Button>\n</Card>");
        assert_eq!(expand_markup("Card", Syntax::Html, "\t"), None);
        assert_eq!(expand_markup("!", Syntax::Jsx, "\t"), None);
    }

    #[test]
    fn invalid_abbreviations() {
        for bad in [
            "",
            "foo",
            "console.log",
            "div+",
            "div>",
            "(div",
            "div)",
            "div[a",
            "div{x",
            "*2",
            ">p",
            "div**2",
            "a b",
            "(a+b)>c",
        ] {
            assert_eq!(expand_markup(bad, Syntax::Html, "\t"), None, "{bad}");
        }
    }

    #[test]
    fn html_page() {
        let page = html("!");
        assert!(page.starts_with("<!DOCTYPE html>\n<html lang=\"en\">"));
        assert!(page.contains("\t<title>${1:Document}</title>"));
        assert!(page.contains("<body>\n\t$2\n</body>"));
    }

    #[test]
    fn extraction_from_the_line() {
        let at = |before: &str, syntax| expand_at(before, syntax, "\t").map(|(len, _)| len);
        assert_eq!(at("    ul>li*2", Syntax::Html), Some(7));
        assert_eq!(at("<div>ul>li", Syntax::Html), Some(5));
        assert_eq!(at("text p{a b}", Syntax::Html), Some(6));
        assert_eq!(
            at("<div class=\"x\">a[href=x y=\"1 2\"]", Syntax::Html),
            Some(17)
        );
        assert_eq!(at("(div>p)+a", Syntax::Html), Some(9));
        assert_eq!(at("foo(div", Syntax::Html), Some(3));
        // Inside a tag, or not an element.
        assert_eq!(at("<div cl", Syntax::Html), None);
        assert_eq!(at("hello", Syntax::Html), None);
        assert_eq!(at("", Syntax::Html), None);
        assert_eq!(at("  ", Syntax::Html), None);
        // JSX: only where markup can start.
        assert_eq!(at("  return div.card", Syntax::Jsx), Some(8));
        assert_eq!(at("  <main>section", Syntax::Jsx), Some(7));
        assert_eq!(at("  {open && p", Syntax::Jsx), Some(1));
        assert_eq!(at("  const x = div", Syntax::Jsx), None);
        assert_eq!(at("  this.state", Syntax::Jsx), None);
        assert_eq!(at("  console.log", Syntax::Jsx), None);
        assert_eq!(at("  returned p", Syntax::Jsx), None);
    }

    #[test]
    fn css_abbreviations() {
        let css = |a: &str| expand_css(a).unwrap_or_else(|| panic!("{a}"));
        assert_eq!(css("m10"), "margin: 10px;");
        assert_eq!(css("p10-20"), "padding: 10px 20px;");
        assert_eq!(css("m0-a"), "margin: 0 auto;");
        assert_eq!(css("mt-10"), "margin-top: -10px;");
        assert_eq!(css("m10--5"), "margin: 10px -5px;");
        assert_eq!(css("w100p"), "width: 100%;");
        assert_eq!(css("h50vh"), "height: 50vh;");
        assert_eq!(css("fz1.5"), "font-size: 1.5em;");
        assert_eq!(css("fz2r"), "font-size: 2rem;");
        assert_eq!(css("lh1.5"), "line-height: 1.5;");
        assert_eq!(css("lh20"), "line-height: 20px;");
        assert_eq!(css("z10"), "z-index: 10;");
        assert_eq!(css("op.5"), "opacity: .5;");
        assert_eq!(css("fw700"), "font-weight: 700;");
        assert_eq!(css("dib"), "display: inline-block;");
        assert_eq!(css("df"), "display: flex;");
        assert_eq!(css("jcsb"), "justify-content: space-between;");
        assert_eq!(css("poa"), "position: absolute;");
        assert_eq!(css("c#f"), "color: #ffffff;");
        assert_eq!(css("bgc#fc"), "background-color: #fcfcfc;");
        assert_eq!(css("bdc#abc"), "border-color: #abc;");
        assert_eq!(css("m10!"), "margin: 10px !important;");
        assert_eq!(css("dn!"), "display: none !important;");
        assert_eq!(css("bdrs4-8-0-2"), "border-radius: 4px 8px 0 2px;");
        for bad in [
            "m",
            "color",
            "h1",
            "m10-",
            "w#fff",
            "c#ggg",
            "m10q",
            "foo10",
            "m1-2-3-4-5",
            "p-",
        ] {
            assert_eq!(expand_css(bad), None, "{bad}");
        }
    }

    #[test]
    fn css_needs_a_declaration_position_inside_a_rule() {
        let at = |before: &str| expand_at(before, Syntax::Css, "  ");
        assert_eq!(at(".a {\n  m10"), Some((3, "margin: 10px;".to_string())));
        assert_eq!(
            at(".a { color: red; p5"),
            Some((2, "padding: 5px;".to_string()))
        );
        // Outside a rule, inside a value, in a comment.
        assert_eq!(at("m10"), None);
        assert_eq!(at(".a {}\nm10"), None);
        assert_eq!(at(".a {\n  margin: m10"), None);
        assert_eq!(at("/* { */\nm10"), None);
        assert_eq!(at(".a { content: \"}\";\n  dib").map(|r| r.0), Some(3));
    }
}
