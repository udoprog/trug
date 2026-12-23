use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use pulldown_cmark::{
    CodeBlockKind, CowStr, Event, HeadingLevel, LinkType, Options as Markdown, Parser, Tag, TagEnd,
};

use crate::{Group, Item, Manual, Page};

mod highlight;
mod size;

use self::highlight::Highlighter;

const README: &str = "README.md";

pub(crate) struct Options<'a> {
    /// The prefix of every route.
    pub(crate) prefix: &'a str,
    /// The manual's directory relative to the module root, `""` for the root.
    pub(crate) source: &'a str,
    /// The URL of the module root.
    pub(crate) blob: Option<&'a str>,
    /// The title of the group of pages the contents don't reach.
    pub(crate) more: &'a str,
    /// The header fields each page starts with, when its pages have one.
    pub(crate) header: Option<Header<'a>>,
    /// The navigation's groups, by the value of the header's group field,
    /// in order, with their titles.
    pub(crate) groups: &'a [(String, String)],
    /// HTML for fenced blocks, by the block's language.
    pub(crate) fences: &'a BTreeMap<String, Template>,
    /// HTML for images, by the scheme of their URL.
    pub(crate) schemes: &'a BTreeMap<String, Template>,
    /// Whether fenced blocks in a known language are highlighted.
    pub(crate) highlight: bool,
}

/// The header fields that carry a page's route, title and group.
pub(crate) struct Header<'a> {
    pub(crate) route: &'a str,
    pub(crate) title: &'a str,
    pub(crate) group: Option<&'a str>,
}

/// HTML put in place of a fenced block or an image. `{name}` is the block's
/// text or what follows the image URL's scheme, `{alt}` the image's text,
/// both escaped, and `{file}` the contents of `file`, with `{name}` in its
/// path, below the module root.
pub(crate) struct Template {
    pub(crate) html: String,
    pub(crate) file: Option<String>,
}

/// What a page's header says, or what its path gives without one.
struct Meta {
    route: String,
    title: Option<String>,
    group: Option<String>,
}

/// Takes `source` apart into its header's fields and its body: `key: value`
/// lines up to the first blank line.
fn split_header<'s>(header: &Header<'_>, source: &'s str) -> Result<(Meta, &'s str), String> {
    let mut rest = source;
    let mut fields = Vec::new();
    let mut number = 0usize;

    while !rest.is_empty() {
        let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
        rest = after;
        number = number.saturating_add(1);

        if line.trim().is_empty() {
            break;
        }

        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| format!("header line {number} is not `key: value`"))?;
        fields.push((key.trim(), value.trim()));
    }

    let field = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_owned())
    };

    let route = field(header.route)
        .filter(|route| !route.is_empty())
        .ok_or_else(|| format!("the header has no `{}`", header.route))?;
    let meta = Meta {
        route,
        title: field(header.title).filter(|title| !title.is_empty()),
        group: header
            .group
            .and_then(field)
            .filter(|group| !group.is_empty()),
    };
    Ok((meta, rest))
}

/// `text` with HTML's special characters escaped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());

    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }

    out
}

/// The text of the code block `source` is in, up to and with its end.
fn block_text<'e>(source: &mut impl Iterator<Item = Event<'e>>) -> String {
    let mut text = String::new();

    for event in source {
        match event {
            Event::End(TagEnd::CodeBlock) => break,
            Event::Text(t) => text.push_str(&t),
            _ => {}
        }
    }

    text
}

/// `template` for `name` and `alt`, reading its file through `read`.
fn expand(
    template: &Template,
    name: &str,
    alt: &str,
    read: &mut dyn FnMut(&str) -> Result<String, String>,
) -> Result<String, String> {
    let file = match &template.file {
        Some(file) => {
            let named = !name.is_empty()
                && !name.starts_with('.')
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));

            if !named {
                return Err(format!("`{name}` can't name a file"));
            }

            read(&file.replace("{name}", name))?
        }
        None => String::new(),
    };

    let mut out = String::with_capacity(template.html.len());
    let mut rest = template.html.as_str();

    while let Some(at) = rest.find('{') {
        let (before, from) = rest.split_at(at);
        out.push_str(before);

        let (value, len) = if from.starts_with("{name}") {
            (escape(name), 6)
        } else if from.starts_with("{alt}") {
            (escape(alt), 5)
        } else if from.starts_with("{file}") {
            (file.clone(), 6)
        } else {
            (String::from("{"), 1)
        };

        out.push_str(&value);
        rest = from.get(len..).unwrap_or_default();
    }

    out.push_str(rest);
    Ok(out)
}

fn markdown() -> Markdown {
    Markdown::ENABLE_TABLES
        | Markdown::ENABLE_FOOTNOTES
        | Markdown::ENABLE_STRIKETHROUGH
        | Markdown::ENABLE_TASKLISTS
}

pub(crate) fn join(dir: &str, name: &str) -> String {
    match (dir, name) {
        ("", name) => name.to_owned(),
        (dir, "") => dir.to_owned(),
        (dir, name) => format!("{dir}/{name}"),
    }
}

/// The route of a manual file: `README.md` is its directory's index.
fn route(path: &str) -> String {
    let path = path.strip_suffix(".md").unwrap_or(path);

    match path.strip_suffix("README") {
        Some(dir) if dir.is_empty() || dir.ends_with('/') => dir.to_owned(),
        _ => path.to_owned(),
    }
}

/// `path` relative to the directory of the file `from`, with `.` and `..`
/// resolved; `None` above the root.
fn resolve(from: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();

    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }

    Some(parts.join("/"))
}

/// The path below the module root that `path` on the page `from` names, both below the root:
/// a leading `/` is the root, as it is the repository's on GitHub.
fn below_root(from: &str, path: &str) -> Option<String> {
    let from = if path.starts_with('/') { "" } else { from };
    resolve(from, path)
}

/// `text` with its percent escapes decoded, or as it is when they don't give UTF-8.
fn decode(text: &str) -> Cow<'_, str> {
    let mut parts = text.split('%');
    let mut out = parts.next().unwrap_or_default().as_bytes().to_vec();

    for part in parts {
        let escape = part
            .get(..2)
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());

        match escape {
            Some(byte) => {
                out.push(byte);
                out.extend(part.bytes().skip(2));
            }
            None => {
                out.push(b'%');
                out.extend(part.bytes());
            }
        }
    }

    String::from_utf8(out).map_or(Cow::Borrowed(text), Cow::Owned)
}

/// The URL of the file `path` of the site: what writing the html does not escape itself.
fn encode(path: &str) -> String {
    path.replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23")
}

/// Whether `dest` is a URL rather than a path: it starts with a scheme, such as `https:` or
/// `mailto:`, or with the `//` of a host.
fn is_url(dest: &str) -> bool {
    if dest.starts_with("//") {
        return true;
    }

    let Some((scheme, _)) = dest.split_once(':') else {
        return false;
    };

    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// GitHub's anchor for a heading's text.
fn slug(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// The footnotes of a page, numbered in the order they show up.
#[derive(Default)]
struct Footnotes {
    numbers: HashMap<String, usize>,
    defined: HashSet<usize>,
}

impl Footnotes {
    /// The number of the footnote `label`, whose case doesn't matter.
    fn number(&mut self, label: &str) -> usize {
        let next = self.numbers.len().saturating_add(1);
        *self.numbers.entry(label.to_lowercase()).or_insert(next)
    }

    /// The anchor of footnote `number`: a heading's never has a `:`.
    fn anchor(number: usize) -> String {
        format!("fn:{number}")
    }

    /// The start of the definition of `label`, in place of the one with the label as its id.
    fn definition(&mut self, label: &str) -> String {
        let number = self.number(label);
        let id = if self.defined.insert(number) {
            format!(" id=\"{}\"", Self::anchor(number))
        } else {
            String::new()
        };
        format!(
            "<div class=\"footnote-definition\"{id}>\
             <sup class=\"footnote-definition-label\">{number}</sup>"
        )
    }
}

/// The `href` and `src` attributes of the tags in `html`, by name and value.
fn raw_links(html: &str) -> Vec<(&'static str, &str)> {
    let mut found = Vec::new();
    let mut rest = html;

    while let Some((_, after)) = rest.split_once('<') {
        rest = after;

        if let Some(comment) = after.strip_prefix("!--") {
            rest = comment.split_once("-->").map_or("", |(_, rest)| rest);
            continue;
        }

        if !after.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }

        rest = after.trim_start_matches(|c: char| !c.is_whitespace() && !matches!(c, '/' | '>'));

        loop {
            rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');

            if rest.is_empty() || rest.starts_with('>') {
                break;
            }

            let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '=' | '/' | '>'));
            let (name, after) = rest.split_at(end.unwrap_or(rest.len()));
            rest = after;

            let Some(value) = after.trim_start().strip_prefix('=') else {
                continue;
            };

            let value = value.trim_start();
            let quoted = ['"', '\'']
                .into_iter()
                .find_map(|quote| Some((quote, value.strip_prefix(quote)?)));
            let (value, after) = match quoted {
                Some((quote, value)) => value.split_once(quote).unwrap_or((value, "")),
                None => {
                    let end = value.find(|c: char| c.is_whitespace() || c == '>');
                    value.split_at(end.unwrap_or(value.len()))
                }
            };
            rest = after;

            let name = ["href", "src"]
                .into_iter()
                .find(|known| name.eq_ignore_ascii_case(known));
            found.extend(name.map(|name| (name, value.trim())));
        }
    }

    found
}

/// A page's events, with GitHub's anchors set on its headings.
struct Parsed<'a> {
    events: Vec<Event<'a>>,
    anchors: HashSet<String>,
    /// The first top-level heading.
    title: Option<String>,
}

fn parse(source: &str) -> Parsed<'_> {
    let mut events: Vec<Event> = Parser::new_ext(source, markdown()).collect();
    let mut ids = Vec::new();
    let mut seen = HashMap::<String, usize>::new();
    let mut title = None;
    let mut heading = None::<(HeadingLevel, String)>;

    for event in &events {
        match event {
            Event::Start(Tag::Heading { level, .. }) => heading = Some((*level, String::new())),
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, heading)) = &mut heading {
                    heading.push_str(text);
                }
            }
            Event::End(TagEnd::Heading(..)) => {
                if let Some((level, text)) = heading.take() {
                    if level == HeadingLevel::H1 && title.is_none() {
                        title = Some(text.clone());
                    }

                    let base = slug(&text);
                    let mut id = base.clone();

                    // A numbered anchor can be another heading's own, as `save-1` is.
                    while seen.contains_key(&id) {
                        let count = seen.entry(base.clone()).or_default();
                        *count = count.saturating_add(1);
                        id = format!("{base}-{count}");
                    }

                    seen.insert(id.clone(), 0);
                    ids.push(id);
                }
            }
            _ => {}
        }
    }

    let mut next = ids.iter();

    for event in &mut events {
        if let Event::Start(Tag::Heading { id, .. }) = event
            && let Some(anchor) = next.next()
        {
            *id = Some(CowStr::from(anchor.clone()));
        }
    }

    Parsed {
        events,
        anchors: ids.into_iter().collect(),
        title,
    }
}

struct Located<'a> {
    /// The path below the module root.
    file: String,
    /// The manual page it names.
    page: Option<&'a str>,
    /// Whether it names a markdown file in the manual that isn't there.
    missing: bool,
}

/// Where links lead.
struct Site<'a> {
    options: &'a Options<'a>,
    pages: BTreeMap<&'a str, Parsed<'a>>,
    /// Each page's route and header, by path.
    meta: BTreeMap<&'a str, Meta>,
    /// Each page's path, by route.
    paths: HashMap<String, &'a str>,
}

impl Site<'_> {
    /// The route of the page at `path`.
    fn route_of(&self, path: &str) -> String {
        match self.meta.get(path) {
            Some(meta) => meta.route.clone(),
            None => route(path),
        }
    }

    /// The page `target` (relative to the manual) names, itself or its
    /// directory's `README.md`.
    fn find(&self, target: &str) -> Option<&str> {
        let target = target.trim_end_matches('/');
        let index = join(target, README);

        [target, index.as_str()]
            .into_iter()
            .find_map(|candidate| self.pages.get_key_value(candidate))
            .map(|(path, _)| *path)
    }

    /// Where `path`, relative to the manual page `page`, leads.
    fn locate(&self, page: &str, path: &str) -> Option<Located<'_>> {
        let source = self.options.source;

        // With headers, a link may name a page by its route.
        if self.options.header.is_some() {
            if let Some(target) = self.paths.get(decode(path).trim_end_matches('/')) {
                return Some(Located {
                    file: join(source, target),
                    page: Some(target),
                    missing: false,
                });
            }

            if !path.contains(['/', '.']) {
                return Some(Located {
                    file: path.to_owned(),
                    page: None,
                    missing: true,
                });
            }
        }

        let file = below_root(&join(source, page), path)?;
        let decoded = decode(&file);

        let inside = match source {
            "" => Some(&*decoded),
            source if decoded == source => Some(""),
            source => decoded
                .strip_prefix(source)
                .and_then(|f| f.strip_prefix('/')),
        };

        let page = inside.and_then(|target| self.find(target));
        let missing = page.is_none() && inside.is_some_and(|target| target.ends_with(".md"));

        Some(Located {
            file,
            page,
            missing,
        })
    }

    /// The page a link from `page` names as a whole, without an anchor.
    fn whole_page(&self, page: &str, dest: &str) -> Option<&str> {
        if is_url(dest) || dest.contains('#') || dest.is_empty() {
            return None;
        }

        self.locate(page, dest)?.page
    }

    /// The site address of the link `dest` on `page`.
    fn link(&self, page: &str, dest: &str) -> Result<String, String> {
        if is_url(dest) {
            return Ok(dest.to_owned());
        }

        let (path, fragment) = match dest.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment)),
            None => (dest, None),
        };

        let located = if path.is_empty() {
            Located {
                file: String::new(),
                page: self.find(page),
                missing: false,
            }
        } else {
            self.locate(page, path)
                .ok_or("it leads out of the module's root")?
        };

        let fragment = fragment.filter(|f| !f.is_empty());

        if let Some(target) = located.page {
            let anchors = self.pages.get(target).map(|parsed| &parsed.anchors);
            let fragment = fragment.map(decode);

            if let Some(fragment) = &fragment
                && !anchors.is_some_and(|anchors| anchors.contains(&**fragment))
            {
                return Err(format!(
                    "{target} has no heading with the anchor #{fragment}"
                ));
            }

            let suffix = fragment.map(|f| format!("#{f}")).unwrap_or_default();
            return Ok(format!(
                "{}{}{suffix}",
                self.options.prefix,
                self.route_of(target)
            ));
        }

        if located.missing {
            return Err("there is no such page in the manual".into());
        }

        let blob = self
            .options
            .blob
            .ok_or("it leaves the manual, which needs the `blob` option")?;
        let suffix = fragment.map(|f| format!("#{f}")).unwrap_or_default();
        Ok(format!("{blob}{}{suffix}", located.file))
    }

    /// The file an image on `page` embeds, below the module root, and the
    /// fragment to keep on it; `None` for a URL with a scheme.
    fn image<'d>(&self, page: &str, dest: &'d str) -> Result<Option<(String, &'d str)>, String> {
        if is_url(dest) {
            return Ok(None);
        }

        let (path, suffix) = match dest.find('#') {
            Some(at) => dest.split_at(at),
            None => (dest, ""),
        };

        if path.is_empty() {
            return Err("an image needs a file".into());
        }

        let file = below_root(&join(self.options.source, page), path)
            .ok_or("it leads out of the module's root")?;
        Ok(Some((decode(&file).into_owned(), suffix)))
    }

    /// A warning for each link and file that raw HTML in `events`, the page at `path`, names:
    /// they are left as written, which is right only for a URL or a route of the site.
    fn raw_html(&self, path: &str, events: &[Event<'_>]) -> Vec<String> {
        let prefix = self.options.prefix;
        let stays = |dest: &str| {
            dest.is_empty()
                || is_url(dest)
                || !prefix.is_empty() && dest.starts_with(prefix)
                || dest.starts_with('#') && !prefix.contains('#')
        };
        let mut warnings = Vec::new();
        let mut warn = |html: &str| {
            for (name, dest) in raw_links(html) {
                if stays(dest) {
                    continue;
                }

                let (left, instead) = match name {
                    "src" => ("not checked, rewritten or shipped", "image"),
                    _ => ("not checked or rewritten", "link"),
                };
                let warning = format!(
                    "{}: `{name}=\"{dest}\"` in raw HTML is {left}; use a markdown {instead}",
                    join(self.options.source, path)
                );

                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
        };

        // A block comes line by line, and a tag can take several.
        let mut block = String::new();

        for event in events {
            match event {
                Event::Html(html) => block.push_str(html),
                Event::End(TagEnd::HtmlBlock) => warn(&std::mem::take(&mut block)),
                Event::InlineHtml(html) => warn(html),
                _ => {}
            }
        }

        warnings
    }

    /// The text of each link on `page` to another whole page, by that page's path.
    fn labels(&self, page: &str, source: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut current = None::<(String, String)>;

        for event in Parser::new_ext(source, markdown()) {
            match event {
                Event::Start(Tag::Link { dest_url, .. }) => {
                    current = self
                        .whole_page(page, &dest_url)
                        .map(|target| (target.to_owned(), String::new()));
                }
                Event::End(TagEnd::Link) => out.extend(current.take()),
                Event::Text(text) | Event::Code(text) => {
                    if let Some((_, label)) = &mut current {
                        label.push_str(&text);
                    }
                }
                _ => {}
            }
        }

        out
    }

    /// The contents' second-level headings and the pages listed under each.
    fn navigation(&self, readme: &str) -> Vec<Group> {
        let mut groups = Vec::<Group>::new();
        let mut heading = None::<String>;
        let mut label = None::<Item>;

        for event in Parser::new_ext(readme, markdown()) {
            match event {
                Event::Start(Tag::Heading {
                    level: HeadingLevel::H2,
                    ..
                }) => heading = Some(String::new()),
                Event::End(TagEnd::Heading(HeadingLevel::H2)) => {
                    if let Some(title) = heading.take() {
                        groups.push(Group {
                            title,
                            items: Vec::new(),
                        });
                    }
                }
                Event::Start(Tag::Link {
                    link_type: LinkType::Inline | LinkType::Reference | LinkType::Shortcut,
                    dest_url,
                    ..
                }) => {
                    label = self
                        .whole_page(README, &dest_url)
                        .map(|target| item(self.route_of(target), ""));
                }
                Event::End(TagEnd::Link) => {
                    if let (Some(item), Some(group)) = (label.take(), groups.last_mut()) {
                        group.items.push(item);
                    }
                }
                Event::Text(text) | Event::Code(text) => {
                    if let Some(title) = &mut heading {
                        title.push_str(&text);
                    }

                    if let Some(item) = &mut label {
                        item.label.push_str(&text);
                    }
                }
                _ => {}
            }
        }

        groups
    }

    /// The page a route names.
    fn page_of(&self, route: &str) -> Option<&str> {
        self.paths.get(route).copied()
    }

    /// The navigation of pages with headers: a group for each value of the
    /// group field, with its pages in path order. Pages without one go last,
    /// in the `more` group.
    fn grouped(&self) -> Result<Vec<Group>, String> {
        let mut groups = self
            .options
            .groups
            .iter()
            .map(|(value, title)| (value.clone(), title.clone(), Vec::new()))
            .collect::<Vec<_>>();
        let mut more = Vec::new();

        for (path, meta) in &self.meta {
            let label = meta
                .title
                .clone()
                .or_else(|| self.pages.get(path).and_then(|parsed| parsed.title.clone()))
                .unwrap_or_else(|| (*path).to_owned());
            let entry = item(meta.route.clone(), &label);

            let Some(value) = &meta.group else {
                more.push(entry);
                continue;
            };

            match groups.iter_mut().find(|(v, ..)| v == value) {
                Some((.., items)) => items.push(entry),
                None if self.options.groups.is_empty() => {
                    groups.push((value.clone(), value.clone(), vec![entry]));
                }
                None => {
                    return Err(format!(
                        "{}: its group {value:?} is not one of `groups`",
                        join(self.options.source, path)
                    ));
                }
            }
        }

        let mut navigation = groups
            .into_iter()
            .filter(|(.., items)| !items.is_empty())
            .map(|(_, title, items)| Group { title, items })
            .collect::<Vec<_>>();

        if !more.is_empty() {
            navigation.push(Group {
                title: self.options.more.to_owned(),
                items: more,
            });
        }

        Ok(navigation)
    }

    /// The page named for the directory `path` is in, if there is one.
    fn directory_page(&self, path: &str) -> Option<&str> {
        let (dir, _) = path.rsplit_once('/')?;
        [format!("{dir}.md"), join(dir, README)]
            .iter()
            .filter(|page| *page != path)
            .find_map(|page| self.pages.get_key_value(page.as_str()))
            .map(|(page, _)| *page)
    }
}

/// The text of `file` below the module root, read once.
fn read_text(
    texts: &mut BTreeMap<String, Result<String, String>>,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
    file: &str,
) -> Result<String, String> {
    texts
        .entry(file.to_owned())
        .or_insert_with(|| {
            let data = read(file)?;
            String::from_utf8(data).map_err(|_| format!("{file}: not UTF-8"))
        })
        .clone()
}

fn item(route: String, label: &str) -> Item {
    Item {
        route,
        label: label.to_owned(),
        children: Vec::new(),
    }
}

/// The label of each page some page links to: the text of a link from its
/// parent (the page named for its directory) when there is one, else of the
/// first link to it.
fn page_labels(links: &BTreeMap<&str, Vec<(String, String)>>) -> HashMap<String, String> {
    let mut found = HashMap::<String, (bool, String)>::new();

    for (path, links) in links {
        let index = route(path);
        let index = index.trim_end_matches('/');

        for (target, label) in links {
            let parent = target.rsplit_once('/').is_some_and(|(dir, _)| dir == index);

            match found.get(target) {
                Some((true, _)) => {}
                Some((false, _)) if !parent => {}
                _ => {
                    found.insert(target.clone(), (parent, label.clone()));
                }
            }
        }
    }

    found
        .into_iter()
        .map(|(target, (_, label))| (target, label))
        .collect()
}

struct Tree<'a> {
    site: &'a Site<'a>,
    links: &'a BTreeMap<&'a str, Vec<(String, String)>>,
    labels: &'a HashMap<String, String>,
    placed: BTreeSet<String>,
}

impl Tree<'_> {
    /// Lists under `item` what it links to, breadth first through its
    /// subtree. Strictly, a page waits for the page named for its directory
    /// to claim it.
    fn grow(&mut self, item: &mut Item, strict: bool) {
        let mut level = vec![item];

        while !level.is_empty() {
            let mut next = Vec::new();

            for item in level {
                let Some(path) = self.site.page_of(&item.route) else {
                    continue;
                };

                for (target, _) in self.links.get(path).into_iter().flatten() {
                    let claimed = !strict
                        || self
                            .site
                            .directory_page(target)
                            .is_none_or(|parent| parent == path);

                    if claimed && self.placed.insert(target.clone()) {
                        let label = self
                            .labels
                            .get(target)
                            .map_or(target.as_str(), String::as_str);
                        item.children
                            .push(self::item(self.site.route_of(target), label));
                    }
                }

                next.extend(item.children.iter_mut());
            }

            level = next;
        }
    }
}

/// A file an image embeds.
struct Image {
    data: Vec<u8>,
    size: Option<(u32, u32)>,
}

/// A rendered manual and the files its images embed.
pub(crate) struct Rendered {
    pub(crate) manual: Manual,
    /// Each embedded file once, by its path below the module root, which is
    /// also its path in the site.
    pub(crate) files: Vec<(String, Vec<u8>)>,
    /// What is likely wrong on a page but doesn't fail the build.
    pub(crate) warnings: Vec<String>,
}

/// Renders the manual: `files` are its markdown files by their path relative
/// to its directory, and `read` gives the bytes of a file below the module
/// root that an image embeds. Fails with every broken link.
pub(crate) fn manual(
    files: &[(String, String)],
    options: &Options<'_>,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Rendered, String> {
    let mut bodies = Vec::with_capacity(files.len());
    let mut meta = BTreeMap::new();
    let mut paths = HashMap::new();

    for (path, source) in files {
        let (page, body) = match &options.header {
            Some(header) => split_header(header, source)
                .map_err(|error| format!("{}: {error}", join(options.source, path)))?,
            None => (
                Meta {
                    route: route(path),
                    title: None,
                    group: None,
                },
                source.as_str(),
            ),
        };

        if let Some(other) = paths.insert(page.route.clone(), path.as_str()) {
            return Err(format!(
                "{} and {}: both have the route {:?}",
                join(options.source, other),
                join(options.source, path),
                page.route
            ));
        }

        meta.insert(path.as_str(), page);
        bodies.push((path.as_str(), body));
    }

    let pages = bodies
        .iter()
        .map(|(path, body)| (*path, parse(body)))
        .collect();
    let mut site = Site {
        options,
        pages,
        meta,
        paths,
    };

    let links = bodies
        .iter()
        .map(|(path, body)| (*path, site.labels(path, body)))
        .collect::<BTreeMap<_, _>>();
    let labels = page_labels(&links);

    let mut navigation;
    let mut tree = Tree {
        site: &site,
        links: &links,
        labels: &labels,
        placed: BTreeSet::new(),
    };

    if options.header.is_some() {
        navigation = site.grouped()?;
        tree.placed
            .extend(site.pages.keys().map(|path| (*path).to_owned()));
    } else {
        let readme = bodies
            .iter()
            .find(|(path, _)| *path == README)
            .map(|(_, body)| *body)
            .ok_or_else(|| format!("{}: there is no README.md", join(options.source, "")))?;
        navigation = site.navigation(readme);
        tree.placed.insert(README.to_owned());
    }

    for item in navigation.iter().flat_map(|g| &g.items) {
        if let Some(path) = site.page_of(&item.route) {
            tree.placed.insert(path.to_owned());
        }
    }

    for item in navigation.iter_mut().flat_map(|g| &mut g.items) {
        tree.grow(item, true);
    }

    let mut more = Vec::new();

    // Pages no other page links to go first, so the pages they link to nest under them.
    let linked = links
        .iter()
        .flat_map(|(path, links)| links.iter().filter(move |(target, _)| target != path))
        .map(|(target, _)| target.as_str())
        .collect::<HashSet<_>>();
    let (roots, rest): (Vec<_>, Vec<_>) = site
        .pages
        .iter()
        .partition(|(path, _)| !linked.contains(*path));

    for (path, parsed) in roots.into_iter().chain(rest) {
        if tree.placed.insert((*path).to_owned()) {
            let label = parsed.title.as_deref().unwrap_or(path);
            let mut item = item(site.route_of(path), label);
            tree.grow(&mut item, false);
            more.push(item);
        }
    }

    if !more.is_empty() {
        navigation.push(Group {
            title: options.more.to_owned(),
            items: more,
        });
    }

    let mut broken = Vec::new();
    let mut warnings = Vec::new();
    let mut rewritten = BTreeMap::new();
    let mut images = BTreeMap::<String, Result<Image, String>>::new();
    let mut texts = BTreeMap::<String, Result<String, String>>::new();
    let mut highlighter = None::<Highlighter>;

    for (path, parsed) in &site.pages {
        let broken_link = |dest: &str, reason: &str| {
            format!(
                "{}: broken link `{dest}`: {reason}",
                join(options.source, path)
            )
        };

        warnings.extend(site.raw_html(path, &parsed.events));

        let mut footnotes = Footnotes::default();
        let mut events = Vec::with_capacity(parsed.events.len());
        let mut source = parsed.events.iter().cloned();

        while let Some(mut event) = source.next() {
            match &mut event {
                Event::FootnoteReference(label) => {
                    let number = footnotes.number(label);
                    let url = format!(
                        "{}{}#{}",
                        options.prefix,
                        site.route_of(path),
                        Footnotes::anchor(number)
                    );
                    events.extend([
                        Event::InlineHtml(CowStr::Borrowed("<sup class=\"footnote-reference\">")),
                        Event::Start(Tag::Link {
                            link_type: LinkType::Inline,
                            dest_url: CowStr::from(url),
                            title: CowStr::Borrowed(""),
                            id: CowStr::Borrowed(""),
                        }),
                        Event::Text(CowStr::from(number.to_string())),
                        Event::End(TagEnd::Link),
                        Event::InlineHtml(CowStr::Borrowed("</sup>")),
                    ]);
                    continue;
                }
                Event::Start(Tag::FootnoteDefinition(label)) => {
                    events.push(Event::Html(CowStr::from(footnotes.definition(label))));
                    continue;
                }
                Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                    let lang = info.split_whitespace().next().unwrap_or_default();

                    if let Some(template) = options.fences.get(lang) {
                        let lang = lang.to_owned();
                        let text = block_text(&mut source);
                        let name = text.trim();
                        let html = expand(template, name, "", &mut |file| {
                            read_text(&mut texts, read, file)
                        })
                        .unwrap_or_else(|reason| {
                            broken.push(format!(
                                "{}: broken `{lang}` block `{name}`: {reason}",
                                join(options.source, path)
                            ));
                            String::new()
                        });

                        events.push(Event::Html(CowStr::from(html)));
                        continue;
                    }

                    if options.highlight {
                        // `rust,no_run` is Rust.
                        let lang = lang.split(',').next().unwrap_or_default().to_owned();
                        let text = block_text(&mut source);
                        let runs = highlighter
                            .get_or_insert_with(Highlighter::new)
                            .runs(&lang, &text)
                            .unwrap_or_else(|| vec![(None, text)]);

                        events.push(event);

                        for (token, text) in runs {
                            let text = Event::Text(CowStr::from(text));

                            match token {
                                Some(token) => events.extend([
                                    Event::InlineHtml(CowStr::from(format!(
                                        "<span class=\"{}\">",
                                        token.class()
                                    ))),
                                    text,
                                    Event::InlineHtml(CowStr::Borrowed("</span>")),
                                ]),
                                None => events.push(text),
                            }
                        }

                        events.push(Event::End(TagEnd::CodeBlock));
                        continue;
                    }
                }
                Event::Start(Tag::Image { dest_url, .. })
                    if let Some((scheme, name)) = dest_url.split_once(':')
                        && let Some(template) = options.schemes.get(scheme) =>
                {
                    let dest = dest_url.to_string();
                    let name = name.to_owned();
                    let mut alt = String::new();
                    let mut depth = 0usize;

                    for event in source.by_ref() {
                        match event {
                            Event::Start(Tag::Image { .. }) => depth = depth.saturating_add(1),
                            Event::End(TagEnd::Image) => match depth.checked_sub(1) {
                                Some(outer) => depth = outer,
                                None => break,
                            },
                            Event::Text(t) | Event::Code(t) => alt.push_str(&t),
                            _ => {}
                        }
                    }

                    let html = expand(template, &name, &alt, &mut |file| {
                        read_text(&mut texts, read, file)
                    })
                    .unwrap_or_else(|reason| {
                        broken.push(broken_link(&dest, &reason));
                        String::new()
                    });

                    events.push(Event::InlineHtml(CowStr::from(html)));
                    continue;
                }
                Event::Start(Tag::Image { dest_url, .. }) => {
                    let embedded = match site.image(path, dest_url) {
                        Ok(embedded) => embedded,
                        Err(reason) => {
                            broken.push(broken_link(dest_url, &reason));
                            None
                        }
                    };

                    let Some((file, suffix)) = embedded else {
                        events.push(event);
                        continue;
                    };

                    let image = images.entry(file.clone()).or_insert_with(|| {
                        read(&file).map(|data| Image {
                            size: size::size(&data),
                            data,
                        })
                    });

                    if let Err(error) = image {
                        broken.push(broken_link(dest_url, error));
                    }

                    let size = image.as_ref().ok().and_then(|image| image.size);
                    *dest_url = CowStr::from(format!("{}{suffix}", encode(&file)));

                    let mut tag = vec![event];
                    let mut depth = 0usize;

                    for event in source.by_ref() {
                        let end = matches!(event, Event::End(TagEnd::Image));

                        if matches!(event, Event::Start(Tag::Image { .. })) {
                            depth = depth.saturating_add(1);
                        }

                        tag.push(event);

                        if end {
                            match depth.checked_sub(1) {
                                Some(outer) => depth = outer,
                                None => break,
                            }
                        }
                    }

                    let mut html = String::new();
                    pulldown_cmark::html::push_html(&mut html, tag.into_iter());

                    if let Some((width, height)) = size
                        && let Some(open) = html.strip_suffix(" />")
                    {
                        html = format!("{open} width=\"{width}\" height=\"{height}\" />");
                    }

                    events.push(Event::InlineHtml(CowStr::from(html)));
                    continue;
                }
                Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    ..
                }) if !matches!(link_type, LinkType::Autolink | LinkType::Email) => {
                    match site.link(path, dest_url) {
                        Ok(url) => *dest_url = CowStr::from(url),
                        Err(reason) => broken.push(broken_link(dest_url, &reason)),
                    }
                }
                _ => {}
            }

            events.push(event);
        }

        rewritten.insert(*path, events);
    }

    if !broken.is_empty() {
        return Err(broken.join("\n"));
    }

    let mut pages = Vec::new();

    for (path, events) in rewritten {
        let title = site
            .pages
            .get_mut(path)
            .and_then(|parsed| parsed.title.take());
        let header = site.meta.get(path).and_then(|meta| meta.title.clone());
        // The header's title wins; the html has it as a heading only when
        // its first top-level heading says the same.
        let heading = title
            .as_ref()
            .is_some_and(|title| header.as_ref().is_none_or(|header| header == title));
        let title = header
            .or(title)
            .or_else(|| labels.get(path).cloned())
            .unwrap_or_else(|| path.to_owned());

        let mut html = String::new();
        pulldown_cmark::html::push_html(&mut html, events.into_iter());

        pages.push(Page {
            route: site.route_of(path),
            path: path.to_owned(),
            title,
            heading,
            html,
            blob: options
                .blob
                .map(|blob| format!("{blob}{}", join(options.source, path))),
        });
    }

    Ok(Rendered {
        manual: Manual {
            prefix: options.prefix.to_owned(),
            pages,
            navigation,
        },
        files: images
            .into_iter()
            .filter_map(|(path, image)| Some((path, image.ok()?.data)))
            .collect(),
        warnings,
    })
}

#[cfg(test)]
mod tests;
