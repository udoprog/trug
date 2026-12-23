use super::*;

const BLOB: &str = "https://github.com/o/r/blob/main/";

fn render(files: &[(&str, &str)], blob: Option<&str>) -> Result<Manual, String> {
    Ok(render_with(files, &[], blob)?.manual)
}

/// Renders `files` with `repo` as the files below the module root that
/// images can embed, counting each read.
fn render_with(
    files: &[(&str, &str)],
    repo: &[(&str, &[u8])],
    blob: Option<&str>,
) -> Result<Rendered, String> {
    let mut reads = Vec::new();
    let rendered = render_reading(files, repo, blob, &mut reads)?;
    reads.sort();
    let before = reads.len();
    reads.dedup();
    assert_eq!(before, reads.len(), "a file was read twice: {reads:?}");
    Ok(rendered)
}

fn render_reading(
    files: &[(&str, &str)],
    repo: &[(&str, &[u8])],
    blob: Option<&str>,
    reads: &mut Vec<String>,
) -> Result<Rendered, String> {
    let files = files
        .iter()
        .map(|(path, source)| ((*path).to_owned(), (*source).to_owned()))
        .collect::<Vec<_>>();
    let empty = BTreeMap::new();
    let options = Options {
        prefix: "#/manual/",
        source: "manual",
        blob,
        more: "More",
        header: None,
        groups: &[],
        fences: &empty,
        schemes: &empty,
        highlight: true,
    };
    let mut read = |path: &str| {
        reads.push(path.to_owned());
        repo.iter()
            .find(|(name, _)| *name == path)
            .map(|(_, data)| data.to_vec())
            .ok_or_else(|| format!("{path}: not found"))
    };
    manual(&files, &options, &mut read)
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
fn percent_encoded_links_are_decoded() {
    let files = [
        (
            "README.md",
            "# M\n\n[a](my%20page.md#caf%C3%A9) [b](../docs/a%20b.txt) ![c](../my%20shot.png) \
             ![d](../100%25.png)\n",
        ),
        ("my page.md", "# P\n\n## Café\n"),
    ];
    let repo: &[(&str, &[u8])] = &[("my shot.png", b"x"), ("100%.png", b"y")];
    let rendered = render_with(&files, repo, Some(BLOB)).unwrap();
    let html = &page(&rendered.manual, "").html;

    for expected in [
        "href=\"#/manual/my%20page#caf%C3%A9\"",
        "href=\"https://github.com/o/r/blob/main/docs/a%20b.txt\"",
        "src=\"my%20shot.png\"",
        "src=\"100%25.png\"",
    ] {
        assert!(html.contains(expected), "{expected}: {html}");
    }

    let shipped = rendered.files.iter().map(|(path, _)| path.as_str());
    assert_eq!(shipped.collect::<Vec<_>>(), ["100%.png", "my shot.png"]);
}

#[test]
fn percent_decoding_leaves_what_is_not_an_escape() {
    for (text, expected) in [
        ("a%20b", "a b"),
        ("caf%C3%A9", "café"),
        ("100%", "100%"),
        ("%2", "%2"),
        ("%+1", "%+1"),
        ("%é", "%é"),
        ("%FF", "%FF"),
    ] {
        assert_eq!(decode(text), expected);
    }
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
fn a_leading_slash_is_the_modules_root() {
    for (link, expected) in [
        ("/README.md", format!("{BLOB}README.md")),
        ("/src/lib.rs#L3", format!("{BLOB}src/lib.rs#L3")),
        (
            "/manual/fixing.md#save-it",
            "#/manual/fixing#save-it".into(),
        ),
        ("/manual/reference/", "#/manual/reference/".into()),
        ("/manual", "#/manual/".into()),
    ] {
        assert_eq!(href("reference/x.md", link).unwrap(), expected, "{link}");
    }

    for (link, reason) in [
        ("/manual/gone.md", "there is no such page in the manual"),
        ("/../x.md", "it leads out of the module's root"),
    ] {
        let error = href("reference/x.md", link).unwrap_err();
        assert!(error.ends_with(reason), "{link}: {error}");
    }

    let rendered = render_with(
        &[
            ("README.md", "# M\n\n## Start\n\n* [Page](/manual/a/b.md)\n"),
            ("a/b.md", "# B\n\n![x](/images/x.bmp)\n"),
        ],
        &[("images/x.bmp", b"BM")],
        None,
    )
    .unwrap();
    assert_eq!(rendered.files, [("images/x.bmp".into(), b"BM".to_vec())]);
    assert_eq!(rendered.manual.navigation[0].items[0].route, "a/b");
    let html = &page(&rendered.manual, "a/b").html;
    assert!(html.contains("src=\"images/x.bmp\""), "{html}");
}

#[test]
fn footnotes_stay_on_their_page() {
    let body = "# A\n\n## 1\n\n## fn1\n\nOne[^Note], two[^1], one[^note].\n\n\
                [^1]: Second.\n\n[^note]: First.\n\n[^note]: Again.\n\nNone[^gone].\n";
    let manual = render(&[("README.md", "[a](a%20b.md)"), ("a b.md", body)], None).unwrap();
    let html = &page(&manual, "a b").html;

    let reference = |n: usize| {
        format!("<sup class=\"footnote-reference\"><a href=\"#/manual/a%20b#fn:{n}\">{n}</a></sup>")
    };
    let line = format!(
        "<p>One{}, two{}, one{}.</p>",
        reference(1),
        reference(2),
        reference(1)
    );
    assert!(html.contains(&line), "{html}");

    for (id, n, text) in [
        (" id=\"fn:2\"", 2, "Second."),
        (" id=\"fn:1\"", 1, "First."),
        ("", 1, "Again."),
    ] {
        let note = format!(
            "<div class=\"footnote-definition\"{id}>\
             <sup class=\"footnote-definition-label\">{n}</sup><p>{text}</p>\n</div>\n"
        );
        let html = html.replace("</sup>\n<p>", "</sup><p>");
        assert!(html.contains(&note), "{note}\n{html}");
    }

    assert!(html.contains("<h2 id=\"1\">"), "{html}");
    assert!(html.contains("None[^gone]."), "{html}");
}

#[test]
fn raw_html_links_warn_naming_the_page() {
    let body = "# A\n\nSee <a class=x href='gone.md'>this</a>, <A HREF=/b.md>that</A>, \
                <a href=\"#a\">here</a> and `<a href=\"code.md\">`.\n\n\
                <p align=\"center\">\n<img\n  src=\"../images/x.png\"\n  width=\"10\"/>\n\
                <img src=\"../images/x.png\">\n<!-- <a href=\"comment.md\"> -->\n</p>\n\n\
                <a href=\"https://example.com/\">x</a> <a href=\"#/manual/\">x</a> <a name=\"y\"></a> \
                <a href>x</a> <b>1 < 2</b>\n\n\
                ```html\n<a href=\"fence.md\">\n```\n";
    let files = [("README.md", "[a](a.md)"), ("a.md", body)];
    let rendered = render_with(&files, &[], None).unwrap();
    let link = |dest: &str| {
        format!(
            "manual/a.md: `href=\"{dest}\"` in raw HTML is not checked or rewritten; \
             use a markdown link"
        )
    };
    assert_eq!(
        rendered.warnings,
        [
            link("gone.md"),
            link("/b.md"),
            link("#a"),
            "manual/a.md: `src=\"../images/x.png\"` in raw HTML is not checked, rewritten or \
             shipped; use a markdown image"
                .into(),
        ]
    );
    let html = &page(&rendered.manual, "a").html;
    assert!(
        html.contains("<a class=x href='gone.md'>this</a>"),
        "{html}"
    );
}

#[test]
fn unfinished_raw_html_is_scanned_to_its_end() {
    for (html, expected) in [
        ("<a href", &[][..]),
        ("<a href=", &[("href", "")]),
        ("<a href=\"x", &[("href", "x")]),
        ("<a =x src = y>", &[("src", "y")]),
        ("<a/href=x/>", &[("href", "x/")]),
        ("<!-- <a href=x>", &[]),
        ("< a href=x>", &[]),
        ("</a href=x><", &[]),
        ("<é href=x><i src=é>", &[("src", "é")]),
    ] {
        assert_eq!(raw_links(html), expected, "{html}");
    }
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
fn urls_without_a_scheme_stay() {
    assert_eq!(
        href("reference/x.md", "//example.com/a").unwrap(),
        "//example.com/a"
    );
    let manual = render(&[("README.md", "# M\n\n![x](//example.com/x.png)\n")], None).unwrap();
    let html = &page(&manual, "").html;
    assert!(html.contains("src=\"//example.com/x.png\""), "{html}");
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
fn headings_never_share_an_anchor() {
    let body = "# M\n\n## Save\n\n## Save\n\n## Save-1\n\n## Save\n\n[x](#save-1-1)\n";
    let manual = render(&[("README.md", body)], None).unwrap();
    let html = &page(&manual, "").html;
    let ids: Vec<_> = html
        .split("<h2 id=\"")
        .skip(1)
        .filter_map(|rest| rest.split_once('"'))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids, ["save", "save-1", "save-1-1", "save-2"]);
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

/// A PNG header of `width` by `height`.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    data.extend(width.to_be_bytes());
    data.extend(height.to_be_bytes());
    data.extend([8, 6, 0, 0, 0]);
    data
}

const CONTENTS: &str = "# Manual\n\n## Start\n\n* [Setup](setup.md)\n";

#[test]
fn images_outside_the_manual_ship_with_the_site() {
    let wsl = png(640, 480);
    let rendered = render_with(
        &[
            ("README.md", CONTENTS),
            (
                "setup.md",
                "# Setup\n\n![WSL *settings*](../images/wsl.png \"The settings\")\n",
            ),
        ],
        &[("images/wsl.png", &wsl)],
        Some(BLOB),
    )
    .unwrap();

    let html = &page(&rendered.manual, "setup").html;
    assert!(
        html.contains(
            r#"<img src="images/wsl.png" alt="WSL settings" title="The settings" width="640" height="480" />"#
        ),
        "{html}"
    );
    assert_eq!(rendered.files, [("images/wsl.png".to_owned(), wsl)]);
}

#[test]
fn images_inside_the_manual_ship_with_the_site() {
    let gif = b"GIF89a\x20\x00\x10\x00".to_vec();
    let rendered = render_with(
        &[
            ("README.md", "# Manual\n\n![demo](demo.gif)\n"),
            ("reference/x.md", "# X\n\n![up](../demo.gif#frame)\n"),
        ],
        &[("manual/demo.gif", &gif)],
        None,
    )
    .unwrap();

    let html = &page(&rendered.manual, "").html;
    assert!(
        html.contains(r#"<img src="manual/demo.gif" alt="demo" width="32" height="16" />"#),
        "{html}"
    );
    let html = &page(&rendered.manual, "reference/x").html;
    assert!(
        html.contains(r#"<img src="manual/demo.gif#frame" alt="up" width="32" height="16" />"#),
        "{html}"
    );
    assert_eq!(rendered.files, [("manual/demo.gif".to_owned(), gif)]);
}

#[test]
fn an_image_embedded_twice_ships_once() {
    let wsl = png(2, 1);
    let rendered = render_with(
        &[
            (
                "README.md",
                "# Manual\n\n![a](../images/wsl.png) [b](setup.md)\n",
            ),
            (
                "setup.md",
                "# Setup\n\n![b](../images/wsl.png) ![c](./../images/wsl.png)\n",
            ),
        ],
        &[("images/wsl.png", &wsl)],
        None,
    )
    .unwrap();

    assert_eq!(rendered.files, [("images/wsl.png".to_owned(), wsl)]);
    let html = &page(&rendered.manual, "setup").html;
    assert_eq!(html.matches(r#"src="images/wsl.png""#).count(), 2, "{html}");
}

#[test]
fn a_missing_image_fails_naming_page_and_link() {
    let error = render_with(
        &[
            ("README.md", "# Manual\n\n![gone](../images/gone.png)\n"),
            (
                "setup.md",
                "![gone](../images/gone.png) ![out](../../up.png)\n",
            ),
        ],
        &[],
        Some(BLOB),
    )
    .err()
    .unwrap();

    assert_eq!(
        error,
        "manual/README.md: broken link `../images/gone.png`: images/gone.png: not found\n\
         manual/setup.md: broken link `../images/gone.png`: images/gone.png: not found\n\
         manual/setup.md: broken link `../../up.png`: it leads out of the module's root"
    );
}

#[test]
fn image_urls_with_a_scheme_stay() {
    let rendered = render_with(
        &[(
            "README.md",
            "# Manual\n\n![badge](https://img.shields.io/badge/x.svg) ![d](data:image/png;base64,AA==)\n",
        )],
        &[],
        None,
    )
    .unwrap();

    let html = &page(&rendered.manual, "").html;
    assert!(
        html.contains(r#"<img src="https://img.shields.io/badge/x.svg" alt="badge" />"#),
        "{html}"
    );
    assert!(
        html.contains(r#"src="data:image/png;base64,AA==""#),
        "{html}"
    );
    assert!(rendered.files.is_empty());
}

#[test]
fn plain_links_to_images_go_to_blob() {
    let wsl = png(2, 1);
    let mut reads = Vec::new();
    let rendered = render_reading(
        &[(
            "README.md",
            "# Manual\n\n[the picture](../images/wsl.png)\n",
        )],
        &[("images/wsl.png", &wsl)],
        Some(BLOB),
        &mut reads,
    )
    .unwrap();

    let html = &page(&rendered.manual, "").html;
    assert!(
        html.contains(&format!(r#"<a href="{BLOB}images/wsl.png">"#)),
        "{html}"
    );
    assert!(rendered.files.is_empty());
    assert!(reads.is_empty(), "{reads:?}");
}

#[test]
fn linked_images_keep_their_link() {
    let rendered = render_with(
        &[
            ("README.md", CONTENTS),
            (
                "setup.md",
                "# Setup\n\n[![shot](shot.svg)](../images/big.png)\n",
            ),
        ],
        &[(
            "manual/shot.svg",
            br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 150"></svg>"#,
        )],
        Some(BLOB),
    )
    .unwrap();

    let html = &page(&rendered.manual, "setup").html;
    assert!(
        html.contains(&format!(
            r#"<a href="{BLOB}images/big.png"><img src="manual/shot.svg" alt="shot" width="300" height="150" /></a>"#
        )),
        "{html}"
    );
}

#[test]
fn images_of_an_unknown_format_ship_without_a_size() {
    let rendered = render_with(
        &[("README.md", "# Manual\n\n![bmp](pic.bmp)\n")],
        &[("manual/pic.bmp", b"BM\0\0")],
        None,
    )
    .unwrap();

    let html = &page(&rendered.manual, "").html;
    assert!(
        html.contains(r#"<img src="manual/pic.bmp" alt="bmp" />"#),
        "{html}"
    );
    assert_eq!(rendered.files.len(), 1);
}

/// Renders `files` as pages with headers: `id`, `title` and the group in `kind`.
fn render_headers(
    files: &[(&str, &str)],
    repo: &[(&str, &[u8])],
    groups: &[(&str, &str)],
    fences: &[(&str, &str, Option<&str>)],
    schemes: &[(&str, &str, Option<&str>)],
) -> Result<Rendered, String> {
    let files = files
        .iter()
        .map(|(path, source)| ((*path).to_owned(), (*source).to_owned()))
        .collect::<Vec<_>>();
    let groups = groups
        .iter()
        .map(|(value, title)| ((*value).to_owned(), (*title).to_owned()))
        .collect::<Vec<_>>();
    let templates = |list: &[(&str, &str, Option<&str>)]| {
        list.iter()
            .map(|(key, html, file)| {
                let template = Template {
                    html: (*html).to_owned(),
                    file: file.map(str::to_owned),
                };
                ((*key).to_owned(), template)
            })
            .collect::<BTreeMap<_, _>>()
    };
    let fences = templates(fences);
    let schemes = templates(schemes);
    let options = Options {
        prefix: "#/manual/",
        source: "help",
        blob: Some(BLOB),
        more: "Other",
        header: Some(Header {
            route: "id",
            title: "title",
            group: Some("kind"),
        }),
        groups: &groups,
        fences: &fences,
        schemes: &schemes,
        highlight: true,
    };
    let mut reads = Vec::new();
    let mut read = |path: &str| {
        reads.push(path.to_owned());
        repo.iter()
            .find(|(name, _)| *name == path)
            .map(|(_, data)| data.to_vec())
            .ok_or_else(|| format!("{path}: not found"))
    };
    let rendered = manual(&files, &options, &mut read)?;
    let before = reads.len();
    reads.sort();
    reads.dedup();
    assert_eq!(before, reads.len(), "a file was read twice: {reads:?}");
    Ok(rendered)
}

const HELP: &[(&str, &str)] = &[
    (
        "00-intro.md",
        "id: intro\ntitle: Welcome\nkind: tutorial\nversion: 1\n\nSee [the mixer](mixer#sends) and [concepts](concepts).\n\n![A shot](shot.webp)\n",
    ),
    (
        "10-mixer.md",
        "id: mixer\r\ntitle: The mixer\r\nkind: reference\r\n\r\n## Sends\n\nBack to [the start](intro).\n",
    ),
    (
        "05-concepts.md",
        "id: concepts\ntitle: Concepts\nkind: reference\n\n# Concepts\n\nWords.\n",
    ),
    ("20-loose.md", "id: loose\n\nNo title, no group.\n"),
];

const GROUPS: &[(&str, &str)] = &[("tutorial", "Getting started"), ("reference", "Reference")];

#[test]
fn headers_give_route_title_and_group() {
    let rendered = render_headers(HELP, &[("help/shot.webp", b"RIFF")], GROUPS, &[], &[]).unwrap();
    let manual = &rendered.manual;

    let intro = page(manual, "intro");
    assert_eq!(intro.title, "Welcome");
    assert_eq!(intro.path, "00-intro.md");
    assert!(!intro.heading);
    assert_eq!(
        intro.blob.as_deref(),
        Some(&*format!("{BLOB}help/00-intro.md"))
    );
    assert!(!intro.html.contains("version"), "{}", intro.html);
    assert!(
        intro.html.contains(r##"<a href="#/manual/mixer#sends">"##),
        "{}",
        intro.html
    );
    assert!(
        intro.html.contains(r##"<a href="#/manual/concepts">"##),
        "{}",
        intro.html
    );
    assert!(
        intro.html.contains(r#"<img src="help/shot.webp""#),
        "{}",
        intro.html
    );
    assert!(
        page(manual, "mixer")
            .html
            .contains(r##"<a href="#/manual/intro">"##)
    );

    // The header's title matches the page's own heading.
    assert!(page(manual, "concepts").heading);
    // Without a title, the page is named for its path.
    assert_eq!(page(manual, "loose").title, "20-loose.md");

    assert_eq!(
        tree(manual),
        [
            ("Getting started", vec![node("intro", "Welcome", vec![])]),
            (
                "Reference",
                vec![
                    node("concepts", "Concepts", vec![]),
                    node("mixer", "The mixer", vec![]),
                ]
            ),
            ("Other", vec![node("loose", "20-loose.md", vec![])]),
        ]
    );
}

#[test]
fn groups_default_to_their_values_in_order() {
    let manual = render_headers(HELP, &[("help/shot.webp", b"")], &[], &[], &[])
        .unwrap()
        .manual;
    let titles = manual
        .navigation
        .iter()
        .map(|group| group.title.as_str())
        .collect::<Vec<_>>();
    assert_eq!(titles, ["tutorial", "reference", "Other"]);
}

#[test]
fn header_errors_name_the_page() {
    let error = |files: &[(&str, &str)]| {
        render_headers(files, &[], GROUPS, &[], &[])
            .map(|_| ())
            .unwrap_err()
    };

    assert_eq!(
        error(&[("a.md", "title: A\n\nBody\n")]),
        "help/a.md: the header has no `id`"
    );
    assert_eq!(
        error(&[("a.md", "id: a\nnot a field\n\nBody\n")]),
        "help/a.md: header line 2 is not `key: value`"
    );
    assert_eq!(
        error(&[("a.md", "id: a\n\n"), ("b.md", "id: a\n\n")]),
        "help/a.md and help/b.md: both have the route \"a\""
    );
    assert_eq!(
        error(&[("a.md", "id: a\nkind: hint\n\n")]),
        "help/a.md: its group \"hint\" is not one of `groups`"
    );
    assert_eq!(
        error(&[("a.md", "id: a\n\n[x](nowhere) [y](a#nope)\n")]),
        "help/a.md: broken link `nowhere`: there is no such page in the manual\n\
         help/a.md: broken link `a#nope`: a.md has no heading with the anchor #nope"
    );
}

#[test]
fn headers_keep_links_to_files_and_the_repository() {
    let manual = render_headers(
        &[
            (
                "a.md",
                "id: a\n\n[b](b.md) [src](../src/lib.rs) [web](https://example.com)\n",
            ),
            ("b.md", "id: bee\n\n"),
        ],
        &[],
        &[],
        &[],
        &[],
    )
    .unwrap()
    .manual;
    let html = &page(&manual, "a").html;
    assert!(html.contains(r##"href="#/manual/bee""##), "{html}");
    assert!(
        html.contains(&format!(r#"href="{BLOB}src/lib.rs""#)),
        "{html}"
    );
    assert!(html.contains(r#"href="https://example.com""#), "{html}");
}

#[test]
fn fences_and_schemes_become_their_templates() {
    let rendered = render_headers(
        &[(
            "a.md",
            "id: a\n\n```demo\nmix<er>\n```\n\n```demo-file\nmeter\n```\n\nPress ![Save & close](icon:check) now, then ![x](icon:check).\n\n```rust\nfn main() {}\n```\n",
        )],
        &[("icons/check.svg", b"<svg/>"), ("demos/meter.html", b"<b>meter</b>")],
        &[],
        &[
            ("demo", "<aside data-demo=\"{name}\">{not a placeholder}</aside>", None),
            ("demo-file", "<div>{file}</div>", Some("demos/{name}.html")),
        ],
        &[(
            "icon",
            "<span aria-label=\"{alt}\">{file}</span>",
            Some("icons/{name}.svg"),
        )],
    )
    .unwrap();
    let html = &page(&rendered.manual, "a").html;
    assert!(
        html.contains("<aside data-demo=\"mix&lt;er&gt;\">{not a placeholder}</aside>"),
        "{html}"
    );
    assert!(html.contains("<div><b>meter</b></div>"), "{html}");
    assert!(
        html.contains("Press <span aria-label=\"Save &amp; close\"><svg/></span> now"),
        "{html}"
    );
    assert!(html.contains("<code class=\"language-rust\">"), "{html}");
    // Template files are not images: nothing is written to the site.
    assert!(rendered.files.is_empty());

    let error = render_headers(
        &[(
            "a.md",
            "id: a\n\n![x](icon:gone) ![y](icon:../up)\n\n```demo-file\nnone\n```\n",
        )],
        &[],
        &[],
        &[("demo-file", "{file}", Some("demos/{name}.html"))],
        &[("icon", "{file}", Some("icons/{name}.svg"))],
    )
    .map(|_| ())
    .unwrap_err();
    assert_eq!(
        error,
        "help/a.md: broken link `icon:gone`: icons/gone.svg: not found\n\
         help/a.md: broken link `icon:../up`: `../up` can't name a file\n\
         help/a.md: broken `demo-file` block `none`: demos/none.html: not found"
    );
}

#[test]
fn without_headers_schemes_and_fences_still_apply() {
    let empty = BTreeMap::new();
    let fences = BTreeMap::from([(
        String::from("x"),
        Template {
            html: String::from("<i>{name}</i>"),
            file: None,
        },
    )]);
    let options = Options {
        prefix: "#/manual/",
        source: "manual",
        blob: None,
        more: "More",
        header: None,
        groups: &[],
        fences: &fences,
        schemes: &empty,
        highlight: true,
    };
    let files = [(
        String::from("README.md"),
        String::from("# M\n\n```x\ny\n```\n"),
    )];
    let manual = manual(&files, &options, &mut |path| Err(path.to_owned()))
        .unwrap()
        .manual;
    assert!(page(&manual, "").html.contains("<i>y</i>"));
}

/// The html of the page `README.md` holding `body`.
fn code(body: &str, fences: &BTreeMap<String, Template>, highlight: bool) -> String {
    let options = Options {
        prefix: "#/manual/",
        source: "manual",
        blob: None,
        more: "More",
        header: None,
        groups: &[],
        fences,
        schemes: &BTreeMap::new(),
        highlight,
    };
    let files = [(String::from("README.md"), body.to_owned())];
    let rendered = manual(&files, &options, &mut |path| Err(path.to_owned())).unwrap();
    page(&rendered.manual, "").html.clone()
}

/// What pulldown-cmark alone makes of `body`.
fn plain(body: &str) -> String {
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, Parser::new_ext(body, markdown()));
    html
}

#[test]
fn rust_is_highlighted() {
    assert_eq!(
        code(
            "```rust,no_run\nfn f() {} // <x> & \"y\"\n```\n",
            &BTreeMap::new(),
            true
        ),
        "<pre><code class=\"language-rust,no_run\">\
         <span class=\"trug-code-keyword\">fn</span> \
         <span class=\"trug-code-function\">f</span>\
         <span class=\"trug-code-punctuation\">()</span> \
         <span class=\"trug-code-punctuation\">{}</span> \
         <span class=\"trug-code-comment\">// &lt;x&gt; &amp; \"y\"\n</span>\
         </code></pre>\n"
    );
}

#[test]
fn toml_is_highlighted() {
    assert_eq!(
        code("```toml\n[a]\nb = \"c\"\n```\n", &BTreeMap::new(), true),
        "<pre><code class=\"language-toml\">\
         <span class=\"trug-code-punctuation\">[</span>\
         <span class=\"trug-code-type\">a</span>\
         <span class=\"trug-code-punctuation\">]</span>\n\
         <span class=\"trug-code-member\">b</span> \
         <span class=\"trug-code-punctuation\">=</span> \
         <span class=\"trug-code-string\">\"c\"</span>\n\
         </code></pre>\n"
    );
}

#[test]
fn other_blocks_stay_plain() {
    for body in [
        "```\na < b && \"c\"\n```\n",
        "```text\nfn main() {}\n```\n",
        "```nosuch\nfn main() {}\n\n\tx\n```\n",
        "```,rust\nfn main() {}\n```\n",
        "```rust\n```\n",
        "    fn main() {}\n",
        "> ```nosuch\n> a\n> b\n> ```\n\nAfter.\n",
    ] {
        assert_eq!(code(body, &BTreeMap::new(), true), plain(body), "{body}");
    }
}

#[test]
fn highlighting_turns_off() {
    let body = "```rust\nfn main() {}\n```\n";
    assert_eq!(code(body, &BTreeMap::new(), false), plain(body));
    assert_ne!(code(body, &BTreeMap::new(), true), plain(body));
}

#[test]
fn fences_win_over_highlighting() {
    let fences = BTreeMap::from([(
        String::from("rust"),
        Template {
            html: String::from("<i>{name}</i>"),
            file: None,
        },
    )]);
    assert_eq!(code("```rust\nfn\n```\n", &fences, true), "<i>fn</i>");
}
