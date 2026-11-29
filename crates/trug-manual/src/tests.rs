use crate::{Group, Item, Manual, Page};

fn sample() -> Manual {
    Manual {
        prefix: String::from("#/docs/"),
        pages: vec![Page {
            route: String::from("reference/"),
            path: String::from("reference/README.md"),
            title: String::from("Reference \"quoted\""),
            heading: true,
            html: String::from("<h1>Reference</h1>\n<p>a\\b\t\u{7f} ✓</p>\n"),
            blob: Some(String::from(
                "https://example.com/blob/main/manual/reference/README.md",
            )),
        }],
        navigation: vec![Group {
            title: String::from("Chapters"),
            items: vec![Item {
                route: String::from("reference/"),
                label: String::from("Reference"),
                children: vec![Item {
                    route: String::from("reference/config"),
                    label: String::from("Config"),
                    children: Vec::new(),
                }],
            }],
        }],
    }
}

#[cfg(feature = "module")]
#[test]
fn generates_the_sample() {
    let generated = crate::__include::generate(&sample());
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/sample.rs");
    if std::env::var_os("TRUG_MANUAL_BLESS").is_some() {
        std::fs::write(path, &generated).unwrap();
    }
    assert_eq!(
        generated,
        include_str!("tests/sample.rs"),
        "rerun with TRUG_MANUAL_BLESS=1"
    );
}

#[test]
fn includes_the_sample() {
    let manual: &'static Manual =
        crate::__include_file!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/sample.rs"));
    assert_eq!(*manual, sample());
}

#[test]
fn an_empty_file_is_an_empty_manual() {
    let manual: &'static Manual =
        crate::__include_file!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/empty.rs"));
    assert_eq!(*manual, Manual::empty());
}
