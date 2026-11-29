use super::*;

const BLOB: &str = "https://github.com/o/r/blob/main/";

fn render(files: &[(&str, &str)], blob: Option<&str>) -> Result<Manual, String> {
    let files = files
        .iter()
        .map(|(path, source)| ((*path).to_owned(), (*source).to_owned()))
        .collect::<Vec<_>>();
    let options = Options {
        prefix: "#/manual/",
        source: "manual",
        blob,
        more: "More",
    };
    manual(&files, &options)
}

fn page<'a>(manual: &'a Manual, route: &str) -> &'a Page {
    manual.page(route).unwrap()
}

/// The href of the only link on the page rendered from `link`.
fn href(from: &str, link: &str) -> Result<String, String> {
    let body = format!("## Save it\n\n[x]({link})\n");
    let mut files = vec![
        (
            "README.md",
            "# Manual\n\n## Start\n\n* [Fixing](fixing.md)\n",
        ),
        ("fixing.md", "# Fixing\n\n## Save it\n"),
        ("reference/README.md", "# Reference\n"),
        ("reference/config.md", "# Config\n\n## `[badges]`\n"),
    ];
    files.retain(|(path, _)| *path != from);
    files.push((from, &body));
    let manual = render(&files, Some(BLOB))?;
    let html = &page(&manual, &route(from)).html;
    let (_, rest) = html.split_once("href=\"").unwrap();
    let (href, _) = rest.split_once('"').unwrap();
    Ok(href.to_owned())
}

#[test]
fn routes() {
    assert_eq!(route("README.md"), "");
    assert_eq!(route("fixing.md"), "fixing");
    assert_eq!(route("reference/README.md"), "reference/");
    assert_eq!(route("reference/config.md"), "reference/config");
    assert_eq!(route("NOTREADME.md"), "NOTREADME");
}

#[test]
fn slugs() {
    assert_eq!(
        slug("`lib_badges` and `readme_badges`"),
        "lib_badges-and-readme_badges"
    );
    assert_eq!(
        slug("Your own defaults: the global one"),
        "your-own-defaults-the-global-one"
    );
    assert_eq!(slug("`[[badges]]`"), "badges");
}

#[test]
fn links_between_pages() {
    assert_eq!(href("other.md", "fixing.md").unwrap(), "#/manual/fixing");
    assert_eq!(
        href("other.md", "./fixing.md#save-it").unwrap(),
        "#/manual/fixing#save-it"
    );
    assert_eq!(
        href("fixing.md", "#save-it").unwrap(),
        "#/manual/fixing#save-it"
    );
    assert_eq!(
        href("reference/x.md", "../fixing.md").unwrap(),
        "#/manual/fixing"
    );
    assert_eq!(
        href("reference/x.md", "config.md#badges").unwrap(),
        "#/manual/reference/config#badges"
    );
    assert_eq!(
        href("other.md", "../manual/fixing.md").unwrap(),
        "#/manual/fixing"
    );
}

#[test]
fn readme_is_its_directorys_index() {
    assert_eq!(href("other.md", "README.md").unwrap(), "#/manual/");
    assert_eq!(href("other.md", "./").unwrap(), "#/manual/");
    assert_eq!(
        href("other.md", "reference/").unwrap(),
        "#/manual/reference/"
    );
    assert_eq!(
        href("other.md", "reference").unwrap(),
        "#/manual/reference/"
    );
    assert_eq!(
        href("reference/config.md", "README.md").unwrap(),
        "#/manual/reference/"
    );
}

#[test]
fn links_leaving_the_manual() {
    assert_eq!(
        href("other.md", "../README.md").unwrap(),
        format!("{BLOB}README.md")
    );
    assert_eq!(
        href("other.md", "../src/lib.rs#L3").unwrap(),
        format!("{BLOB}src/lib.rs#L3")
    );
    assert_eq!(
        href("other.md", "picture.png").unwrap(),
        format!("{BLOB}manual/picture.png")
    );
    assert_eq!(
        href("other.md", "https://example.com/a.md").unwrap(),
        "https://example.com/a.md"
    );
    assert_eq!(
        href("other.md", "mailto:a@example.com").unwrap(),
        "mailto:a@example.com"
    );
}

#[test]
fn broken_links_fail_naming_page_and_link() {
    let error = href("other.md", "missing.md").unwrap_err();
    assert_eq!(
        error,
        "manual/other.md: broken link `missing.md`: there is no such page in the manual"
    );

    let error = href("other.md", "fixing.md#nope").unwrap_err();
    assert_eq!(
        error,
        "manual/other.md: broken link `fixing.md#nope`: fixing.md has no heading with the anchor #nope"
    );

    let error = href("other.md", "#nope").unwrap_err();
    assert!(
        error.contains("other.md has no heading with the anchor #nope"),
        "{error}"
    );

    let error = href("other.md", "../../outside.md").unwrap_err();
    assert!(
        error.ends_with("it leads out of the module's root"),
        "{error}"
    );
}

#[test]
fn every_broken_link_is_reported() {
    let error = render(
        &[
            ("README.md", "[a](a.md) [b](#b)\n"),
            ("c.md", "[d](d.md)\n"),
        ],
        Some(BLOB),
    )
    .unwrap_err();
    assert_eq!(error.lines().count(), 3, "{error}");
    assert!(error.contains("manual/c.md: broken link `d.md`"), "{error}");
}

#[test]
fn leaving_the_manual_needs_blob() {
    let error = render(&[("README.md", "[src](../src/lib.rs)\n")], None).unwrap_err();
    assert!(error.ends_with("needs the `blob` option"), "{error}");
}

#[test]
fn autolinks_stay() {
    let manual = render(
        &[("README.md", "<https://example.com> <a@example.com>\n")],
        None,
    )
    .unwrap();
    let html = &page(&manual, "").html;
    assert!(html.contains("href=\"https://example.com\""), "{html}");
    assert!(html.contains("href=\"mailto:a@example.com\""), "{html}");
}

#[test]
fn a_manual_needs_a_readme() {
    let error = render(&[("a.md", "# A\n")], None).unwrap_err();
    assert_eq!(error, "manual: there is no README.md");
}

#[test]
fn headings_get_anchors_and_title() {
    let manual = render(
        &[(
            "README.md",
            "# Fix it\n\n## Save\n\n## Save\n\n## `[[a]]` b\n",
        )],
        None,
    )
    .unwrap();
    let readme = page(&manual, "");
    assert_eq!(readme.title, "Fix it");
    assert!(readme.heading);
    assert!(
        readme.html.contains("<h1 id=\"fix-it\">"),
        "{}",
        readme.html
    );
    assert!(readme.html.contains("<h2 id=\"save\">"), "{}", readme.html);
    assert!(
        readme.html.contains("<h2 id=\"save-1\">"),
        "{}",
        readme.html
    );
    assert!(readme.html.contains("<h2 id=\"a-b\">"), "{}", readme.html);
}

#[test]
fn untitled_pages_take_a_link_label() {
    let manual = render(
        &[
            ("README.md", "## Start\n\n* [The `x` page](x.md)\n"),
            ("x.md", "Text.\n"),
        ],
        Some(BLOB),
    )
    .unwrap();
    let x = page(&manual, "x");
    assert_eq!(x.title, "The x page");
    assert!(!x.heading);
    assert_eq!(x.path, "x.md");
    assert_eq!(
        x.blob.as_deref(),
        Some("https://github.com/o/r/blob/main/manual/x.md")
    );
}

fn tree(manual: &Manual) -> Vec<(&str, Vec<Item>)> {
    manual
        .navigation
        .iter()
        .map(|g| (g.title.as_str(), g.items.clone()))
        .collect()
}

fn node(route: &str, label: &str, children: Vec<Item>) -> Item {
    Item {
        route: route.into(),
        label: label.into(),
        children,
    }
}

#[test]
fn navigation_follows_the_contents() {
    let manual = render(
        &[
            (
                "README.md",
                "# Manual\n\nIntro [skipped](a.md).\n\n## Start\n\n1. [A](a.md): a.\n2. [B `b`](./b.md#b): anchored.\n\n## Ref\n\n* [Reference](reference/)\n* [Elsewhere](https://example.com/x.md)\n",
            ),
            ("a.md", "# A\n"),
            ("b.md", "# B\n\n## B\n"),
            ("reference/README.md", "# Reference\n"),
        ],
        None,
    )
    .unwrap();

    assert_eq!(
        tree(&manual),
        [
            ("Start", vec![node("a", "A", vec![])]),
            ("Ref", vec![node("reference/", "Reference", vec![])]),
            ("More", vec![node("b", "B", vec![])]),
        ]
    );
}

#[test]
fn linked_pages_nest_under_their_parent() {
    let manual = render(
        &[
            (
                "README.md",
                "## Start\n\n* [Fixing](fixing.md)\n* [Config](reference/config.md)\n",
            ),
            (
                "fixing.md",
                "# Fix\n\nSee [badges](reference/config/badges.md) and [lost](lost.md).\n",
            ),
            (
                "reference/config.md",
                "* [Managing `[badges]`](./config/badges.md)\n",
            ),
            ("reference/config/badges.md", "Badges.\n"),
            ("lost.md", "# Lost\n"),
            ("orphan.md", "# Orphan\n\n[Child](child.md)\n"),
            ("child.md", "# Child\n"),
        ],
        None,
    )
    .unwrap();

    assert_eq!(
        tree(&manual),
        [
            (
                "Start",
                vec![
                    node("fixing", "Fixing", vec![node("lost", "lost", vec![])]),
                    node(
                        "reference/config",
                        "Config",
                        vec![node("reference/config/badges", "Managing [badges]", vec![])]
                    ),
                ]
            ),
            (
                "More",
                vec![node(
                    "orphan",
                    "Orphan",
                    vec![node("child", "Child", vec![])]
                )]
            ),
        ]
    );
    assert_eq!(
        page(&manual, "reference/config/badges").title,
        "Managing [badges]"
    );
}

#[test]
fn manual_round_trips_as_json() {
    let manual = render(
        &[
            ("README.md", "# M\n\n## G\n\n* [A](a.md)\n"),
            ("a.md", "# A\n"),
        ],
        None,
    )
    .unwrap();
    let json = manual.to_json().unwrap();
    assert!(json.starts_with(r##"{"prefix":"#/manual/","pages":[{"route":"","path":"README.md","title":"M","heading":true,"##), "{json}");
    assert_eq!(Manual::from_json(&json).unwrap(), manual);
    assert_eq!(manual.href("a"), "#/manual/a");
}
