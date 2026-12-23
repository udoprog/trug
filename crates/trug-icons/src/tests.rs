#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use trug_module::{Entry, Error, Kind};

use super::*;
use crate::module::{Files, own_folder};

fn svg(set: Option<&str>, path: &str, bytes: &str) -> Svg {
    let name = path.rsplit('/').next().unwrap();
    Svg {
        set: set.map(str::to_owned),
        stem: name.strip_suffix(".svg").unwrap().to_owned(),
        path: path.to_owned(),
        bytes: bytes.as_bytes().to_vec(),
    }
}

fn options<'a>(dynamic: &'a [String]) -> Options<'a> {
    Options {
        dir: ".",
        out: "icons",
        dynamic,
    }
}

#[test]
fn variant_names_from_stems() {
    assert_eq!(variant_name("x-mark").unwrap(), "XMark");
    assert_eq!(variant_name("arrow-down-24").unwrap(), "ArrowDown24");
    assert_eq!(variant_name("chevron_up").unwrap(), "ChevronUp");
    assert_eq!(variant_name("a--b").unwrap(), "AB");
    assert_eq!(variant_name("eyeSlash").unwrap(), "EyeSlash");
    assert_eq!(variant_name("x").unwrap(), "X");
    for bad in ["", "-", "24-solid", "x.mark", "x mark", "é", "self", "_"] {
        assert!(variant_name(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn an_invalid_stem_names_the_file() {
    let error = plan(
        vec![svg(None, "icons/24-solid.svg", "<svg/>")],
        &options(&[]),
    )
    .unwrap_err();
    assert!(
        error.starts_with("icons/24-solid.svg: has no Rust variant name"),
        "{error}"
    );
}

#[test]
fn a_clash_names_both_files() {
    let error = plan(
        vec![
            svg(None, "icons/x-mark.svg", "a"),
            svg(None, "icons/x_mark.svg", "b"),
        ],
        &options(&[]),
    )
    .unwrap_err();
    assert_eq!(
        error,
        "icons/x-mark.svg and icons/x_mark.svg both give the variant Icon::XMark; rename one"
    );
    let error = plan(
        vec![
            svg(None, "icons/x-mark.svg", "a"),
            svg(Some("kit"), "pkg:kit/icons/x-mark.svg", "b"),
        ],
        &options(&[]),
    )
    .unwrap_err();
    assert!(
        error.ends_with("or leave it out of the set's filter"),
        "{error}"
    );
}

#[test]
fn hashed_names_follow_contents_only() {
    let a = hashed_name("x-mark", b"<svg/>");
    // `printf "<svg/>" | sha256sum`, as trug's own hashed_name gives.
    assert_eq!(a, "x-mark-d4dc56669143034f.svg");
    assert_eq!(hashed_name("x-mark", b"<svg/>"), a);
    assert_ne!(hashed_name("x-mark", b"<svg />"), a);
}

#[test]
fn from_name_only_for_dynamic_icons() {
    let svgs = || {
        vec![
            svg(None, "icons/flag-red.svg", "r"),
            svg(None, "icons/flag-blue.svg", "b"),
            svg(None, "icons/x-mark.svg", "x"),
        ]
    };
    let none = plan(svgs(), &options(&[])).unwrap();
    assert!(!none.section.contains("from_name"), "{}", none.section);
    let dynamic = ["flag-*".to_owned()];
    let some = plan(svgs(), &options(&dynamic)).unwrap();
    assert!(
        some.section
            .contains("\"flag-red\" => Some(Self::FlagRed),")
    );
    assert!(
        some.section
            .contains("\"flag-blue\" => Some(Self::FlagBlue),")
    );
    assert!(!some.section.contains("\"x-mark\""), "{}", some.section);
}

#[test]
fn urls_carry_the_entry_dir_and_out() {
    let svgs = || vec![svg(None, "icons/x.svg", "x")];
    let at = |dir, out| {
        let planned = plan(
            svgs(),
            &Options {
                dir,
                out,
                dynamic: &[],
            },
        )
        .unwrap();
        let (file, _) = planned.files[0].clone();
        let url = planned
            .section
            .lines()
            .find_map(|l| l.trim().strip_prefix("Self::X => \""))
            .unwrap()
            .trim_end_matches("\",")
            .to_owned();
        (file, url)
    };
    let hashed = hashed_name("x", b"x");
    assert_eq!(
        at(".", "icons"),
        (format!("icons/{hashed}"), format!("icons/{hashed}"))
    );
    assert_eq!(
        at("static/app", "icons/"),
        (
            format!("icons/{hashed}"),
            format!("static/app/icons/{hashed}")
        )
    );
    assert_eq!(at(".", "."), (hashed.clone(), hashed.clone()));
    assert_eq!(
        at(".", "./a/./b"),
        (format!("a/b/{hashed}"), format!("a/b/{hashed}"))
    );
}

#[test]
fn urls_are_escaped_literals() {
    let planned = plan(
        vec![svg(None, "icons/x.svg", "x")],
        &Options {
            dir: ".",
            out: "a\"b",
            dynamic: &[],
        },
    )
    .unwrap();
    let hashed = hashed_name("x", b"x");
    assert_eq!(planned.files[0].0, format!("a\"b/{hashed}"));
    assert!(
        planned
            .section
            .contains(&format!(r#"Self::X => "a\"b/{hashed}","#)),
        "{}",
        planned.section
    );
}

#[test]
fn section_snapshot() {
    let dynamic = ["flag".to_owned()];
    let planned = plan(
        vec![
            svg(None, "icons/x-mark.svg", "<svg>x</svg>"),
            svg(None, "icons/flag.svg", "<svg>f</svg>"),
        ],
        &options(&dynamic),
    )
    .unwrap();
    let x = hashed_name("x-mark", b"<svg>x</svg>");
    let f = hashed_name("flag", b"<svg>f</svg>");
    assert_eq!(
        planned.files,
        [
            (format!("icons/{f}"), b"<svg>f</svg>".to_vec()),
            (format!("icons/{x}"), b"<svg>x</svg>".to_vec()),
        ]
    );
    assert_eq!(
        planned.section,
        format!(
            r#"/// The project's icons, each a file in `dist`: render one as an element whose
/// `--icon` custom property is `url(<url>)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Icon {{
    /// `icons/flag.svg`
    Flag,
    /// `icons/x-mark.svg`
    XMark,
}}

impl Icon {{
    /// The icon's URL, relative to the app's public URL.
    pub(crate) const fn url(self) -> &'static str {{
        match self {{
            Self::Flag => "icons/{f}",
            Self::XMark => "icons/{x}",
        }}
    }}

    /// The icon whose file stem is `name`, among those listed in `dynamic`.
    pub(crate) fn from_name(name: &str) -> Option<Self> {{
        match name {{
            "flag" => Some(Self::Flag),
            _ => None,
        }}
    }}
}}
"#
        )
    );
}

#[test]
fn no_icons_is_an_empty_enum() {
    let dynamic = ["flag-*".to_owned()];
    let planned = plan(Vec::new(), &options(&dynamic)).unwrap();
    assert!(planned.files.is_empty());
    // As rustfmt lays it out, so that formatting the app does not make it stale.
    assert_eq!(
        planned.section,
        r#"/// The project's icons, each a file in `dist`: render one as an element whose
/// `--icon` custom property is `url(<url>)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Icon {}

impl Icon {
    /// The icon's URL, relative to the app's public URL.
    pub(crate) const fn url(self) -> &'static str {
        match self {}
    }

    /// The icon whose file stem is `name`, among those listed in `dynamic`.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            _ => None,
        }
    }
}
"#
    );
}

#[test]
fn glob_matching() {
    assert!(matches("chevron-*", "chevron-up"));
    assert!(matches("*", "x"));
    assert!(matches("a*b*c", "abxc"));
    assert!(!matches("chevron-*", "x-mark"));
    assert!(matches("x-mark", "x-mark"));
    assert!(!matches("x-mark", "x-mark-2"));
}

#[test]
fn a_clash_with_a_set_names_both_files_and_the_filter() {
    let error = plan(
        vec![
            svg(None, "icons/x-mark.svg", "a"),
            svg(Some("kit"), "pkg:kit/icons/x-mark.svg", "b"),
        ],
        &options(&[]),
    )
    .unwrap_err();
    assert_eq!(
        error,
        "icons/x-mark.svg and pkg:kit/icons/x-mark.svg both give the variant Icon::XMark; \
         rename one or leave it out of the set's filter"
    );
}

#[test]
fn unmatched_patterns() {
    let patterns = [
        "x-mark".to_owned(),
        "chevron-*".to_owned(),
        "nope-*".to_owned(),
    ];
    assert_eq!(
        unmatched(&patterns, &["x-mark", "chevron-up", "bell"]),
        ["nope-*"]
    );
    assert!(unmatched(&patterns[..1], &["x-mark"]).is_empty());
    assert_eq!(unmatched(&patterns[..1], &[]), ["x-mark"]);
}

#[test]
fn arms_too_long_for_one_line_are_wrapped_as_rustfmt_does() {
    let long = "a".repeat(60);
    let variant = format!("A{}", "a".repeat(59));
    let dynamic = ["*".to_owned()];
    let planned = plan(
        vec![svg(None, &format!("icons/{long}.svg"), "x")],
        &options(&dynamic),
    )
    .unwrap();
    let file = hashed_name(&long, b"x");
    assert!(
        planned.section.contains(&format!(
            "            Self::{variant} => {{\n                \"icons/{file}\"\n            }}\n"
        )),
        "{}",
        planned.section
    );
    assert!(
        planned.section.contains(&format!(
            "            \"{long}\" => {{\n                Some(Self::{variant})\n            }}\n"
        )),
        "{}",
        planned.section
    );
}

#[test]
fn set_keys_name_the_crate_and_the_set() {
    assert_eq!(set_key("sockel").unwrap(), ("sockel".to_owned(), None));
    assert_eq!(set_key("icon_kit").unwrap(), ("icon-kit".to_owned(), None));
    assert_eq!(
        set_key("sockel:github").unwrap(),
        ("sockel".to_owned(), Some("github"))
    );
    // Only the crate's name is spelled as trug keys packages; the set's is the crate's own.
    assert_eq!(
        set_key("icon_kit:brand_logos").unwrap(),
        ("icon-kit".to_owned(), Some("brand_logos"))
    );
    for bad in ["", ":github", "sockel:"] {
        let error = set_key(bad).unwrap_err();
        assert!(
            error.starts_with(&format!("set {bad}: name a crate's default set")),
            "{error}"
        );
    }
}

fn icon_sets(sets: &[(&str, &str)]) -> BTreeMap<String, String> {
    sets.iter()
        .map(|(name, folder)| ((*name).to_owned(), (*folder).to_owned()))
        .collect()
}

#[test]
fn set_folders_come_from_icons_and_icon_sets() {
    let sets = icon_sets(&[("github", "brands/github/"), ("gitlab", "brands/gitlab")]);
    assert_eq!(
        set_folder("sockel", "sockel", None, Some("/icons/"), &sets).unwrap(),
        "icons"
    );
    assert_eq!(
        set_folder(
            "sockel:github",
            "sockel",
            Some("github"),
            Some("icons"),
            &sets
        )
        .unwrap(),
        "brands/github"
    );
    for (folder, expected) in [(".", ""), ("./", ""), ("./icons", "icons")] {
        assert_eq!(
            set_folder("sockel", "sockel", None, Some(folder), &sets).unwrap(),
            expected
        );
    }
    // A crate may ship only named sets.
    assert_eq!(
        set_folder("sockel:gitlab", "sockel", Some("gitlab"), None, &sets).unwrap(),
        "brands/gitlab"
    );
}

#[test]
fn an_unknown_set_lists_the_sets_the_crate_ships() {
    let sets = icon_sets(&[("github", "brands/github")]);
    assert_eq!(
        set_folder(
            "sockel:bitbucket",
            "sockel",
            Some("bitbucket"),
            Some("icons"),
            &sets
        )
        .unwrap_err(),
        "set sockel:bitbucket: the crate's [package.metadata.trug.icon-sets] has no set \
         \"bitbucket\"; it ships sockel, sockel:github"
    );
    assert_eq!(
        set_folder("sockel", "sockel", None, None, &sets).unwrap_err(),
        "set sockel: the crate's [package.metadata.trug] has no `icons` folder; it ships \
         sockel:github"
    );
    assert_eq!(
        set_folder("kit:x", "kit", Some("x"), None, &BTreeMap::new()).unwrap_err(),
        "set kit:x: the crate's [package.metadata.trug.icon-sets] has no set \"x\"; it ships none"
    );
}

#[test]
fn a_clash_with_a_named_set_names_both_files() {
    let error = plan(
        vec![
            svg(Some("sockel"), "pkg:sockel/icons/github.svg", "a"),
            svg(
                Some("sockel:github"),
                "pkg:sockel/brands/github/github.svg",
                "b",
            ),
        ],
        &options(&[]),
    )
    .unwrap_err();
    assert_eq!(
        error,
        "pkg:sockel/icons/github.svg and pkg:sockel/brands/github/github.svg both give the \
         variant Icon::Github; rename one or leave it out of the set's filter"
    );
}

/// A project whose every folder holds `x.svg`, listed only when granted.
struct Project {
    granted: bool,
}

impl Files for Project {
    fn list(&mut self, dir: &str) -> Result<Vec<Entry>, Error> {
        if !self.granted {
            return Err(Error::Denied(format!("{dir:?} is not covered")));
        }
        Ok(vec![Entry {
            name: "x.svg".to_owned(),
            kind: Kind::File,
        }])
    }

    fn read(&mut self, _: &str) -> Result<Vec<u8>, Error> {
        Ok(b"<svg/>".to_vec())
    }

    fn warn(&mut self, message: &str) {
        panic!("{message}");
    }
}

#[test]
fn folders_may_be_written_with_dots() {
    let mut project = Project { granted: true };
    for (dir, path) in [
        (".", "x.svg"),
        ("./", "x.svg"),
        ("./icons", "icons/x.svg"),
        ("/art/./new/", "art/new/x.svg"),
    ] {
        assert_eq!(
            own_folder(&mut project, Some(dir), false),
            Ok(vec![svg(None, path, "<svg/>")]),
            "{dir}"
        );
    }
    let mut project = Project { granted: false };
    let error = own_folder(&mut project, Some("."), false).unwrap_err();
    assert!(error.contains("read = [\"*.svg\"]"), "{error}");
}

#[test]
fn sets_need_no_grant_for_the_default_folder() {
    let mut project = Project { granted: false };
    assert_eq!(own_folder(&mut project, None, true), Ok(Vec::new()));
}

#[test]
fn a_granted_default_folder_joins_the_sets() {
    let mut project = Project { granted: true };
    assert_eq!(
        own_folder(&mut project, None, true),
        Ok(vec![svg(None, "icons/x.svg", "<svg/>")])
    );
}

#[test]
fn without_sets_the_default_folder_needs_a_grant() {
    let mut project = Project { granted: false };
    let error = own_folder(&mut project, None, false).unwrap_err();
    assert!(
        error.contains("grant it with read = [\"icons/*.svg\"]"),
        "{error}"
    );
}

#[test]
fn a_named_folder_needs_a_grant_even_with_sets() {
    let mut project = Project { granted: false };
    for dir in ["icons", "art"] {
        let error = own_folder(&mut project, Some(dir), true).unwrap_err();
        assert!(
            error.contains(&format!("grant it with read = [\"{dir}/*.svg\"]")),
            "{error}"
        );
    }
}
