use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use pulldown_cmark::{
    CowStr, Event, HeadingLevel, LinkType, Options as Markdown, Parser, Tag, TagEnd,
};

use crate::{Group, Item, Manual, Page};

mod size;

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

/// Whether `dest` starts with a URL scheme, such as `https:` or `mailto:`.
fn has_scheme(dest: &str) -> bool {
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
                    let count = seen.entry(base.clone()).or_default();

                    ids.push(match *count {
                        0 => base,
                        n => format!("{base}-{n}"),
                    });

                    *count = count.saturating_add(1);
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
}

impl Site<'_> {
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
        let file = resolve(&join(source, page), path)?;

        let inside = match source {
            "" => Some(file.as_str()),
            source if file == source => Some(""),
            source => file.strip_prefix(source).and_then(|f| f.strip_prefix('/')),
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
        if has_scheme(dest) || dest.contains('#') || dest.is_empty() {
            return None;
        }

        self.locate(page, dest)?.page
    }

    /// The site address of the link `dest` on `page`.
    fn link(&self, page: &str, dest: &str) -> Result<String, String> {
        if has_scheme(dest) {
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
        let suffix = fragment.map(|f| format!("#{f}")).unwrap_or_default();

        if let Some(target) = located.page {
            let anchors = self.pages.get(target).map(|parsed| &parsed.anchors);

            if let Some(fragment) = fragment
                && !anchors.is_some_and(|anchors| anchors.contains(fragment))
            {
                return Err(format!(
                    "{target} has no heading with the anchor #{fragment}"
                ));
            }

            return Ok(format!("{}{}{suffix}", self.options.prefix, route(target)));
        }

        if located.missing {
            return Err("there is no such page in the manual".into());
        }

        let blob = self
            .options
            .blob
            .ok_or("it leaves the manual, which needs the `blob` option")?;
        Ok(format!("{blob}{}{suffix}", located.file))
    }

    /// The file an image on `page` embeds, below the module root, and the
    /// fragment to keep on it; `None` for a URL with a scheme.
    fn image<'d>(&self, page: &str, dest: &'d str) -> Result<Option<(String, &'d str)>, String> {
        if has_scheme(dest) {
            return Ok(None);
        }

        let (path, suffix) = match dest.find('#') {
            Some(at) => dest.split_at(at),
            None => (dest, ""),
        };

        if path.is_empty() {
            return Err("an image needs a file".into());
        }

        let file = resolve(&join(self.options.source, page), path)
            .ok_or("it leads out of the module's root")?;
        Ok(Some((file, suffix)))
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
                        .map(|target| item(route(target), ""));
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
        let path = if route.is_empty() || route.ends_with('/') {
            format!("{route}{README}")
        } else {
            format!("{route}.md")
        };

        self.pages
            .get_key_value(path.as_str())
            .map(|(path, _)| *path)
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
                        item.children.push(self::item(route(target), label));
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
}

/// Renders the manual: `files` are its markdown files by their path relative
/// to its directory, and `read` gives the bytes of a file below the module
/// root that an image embeds. Fails with every broken link.
pub(crate) fn manual(
    files: &[(String, String)],
    options: &Options<'_>,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Rendered, String> {
    let pages = files
        .iter()
        .map(|(path, source)| (path.as_str(), parse(source)))
        .collect();
    let mut site = Site { options, pages };

    let readme = files
        .iter()
        .find(|(path, _)| path == README)
        .map(|(_, source)| source.as_str())
        .ok_or_else(|| format!("{}: there is no README.md", join(options.source, "")))?;

    let links = files
        .iter()
        .map(|(path, source)| (path.as_str(), site.labels(path, source)))
        .collect::<BTreeMap<_, _>>();
    let labels = page_labels(&links);

    let mut navigation = site.navigation(readme);
    let mut tree = Tree {
        site: &site,
        links: &links,
        labels: &labels,
        placed: BTreeSet::from([README.to_owned()]),
    };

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
            let mut item = item(route(path), label);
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
    let mut rewritten = BTreeMap::new();
    let mut images = BTreeMap::<String, Result<Image, String>>::new();

    for (path, parsed) in &site.pages {
        let broken_link = |dest: &str, reason: &str| {
            format!(
                "{}: broken link `{dest}`: {reason}",
                join(options.source, path)
            )
        };

        let mut events = Vec::with_capacity(parsed.events.len());
        let mut source = parsed.events.iter().cloned();

        while let Some(mut event) = source.next() {
            match &mut event {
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
                    *dest_url = CowStr::from(format!("{file}{suffix}"));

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
        let heading = title.is_some();
        let title = title
            .or_else(|| labels.get(path).cloned())
            .unwrap_or_else(|| path.to_owned());

        let mut html = String::new();
        pulldown_cmark::html::push_html(&mut html, events.into_iter());

        pages.push(Page {
            route: route(path),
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
    })
}

#[cfg(test)]
mod tests;
