use std::sync::Arc;

use sockel_core::{ManualGroup, ManualItem, ManualNavigation, ManualPage, ManualRef, ManualSource};

use crate::Manual;

fn sample() -> &'static Manual {
    crate::__include_file!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/sample.rs"))
}

#[test]
fn a_manual_is_a_manual_source() {
    let manual: &dyn ManualSource = sample();

    assert_eq!(manual.href("reference/"), "#/docs/reference/");
    assert_eq!(
        manual.page("reference/"),
        Some(
            ManualPage::new(
                "Reference \"quoted\"",
                "<h1>Reference</h1>\n<p>a\\b\t\u{7f} ✓</p>\n"
            )
            .with_heading(true)
            .with_blob("https://example.com/blob/main/manual/reference/README.md")
        )
    );
    assert_eq!(manual.page("missing"), None);
    assert_eq!(
        manual.navigation(),
        ManualNavigation::from_iter([ManualGroup::new("Chapters").with_items([ManualItem::new(
            "reference/",
            "Reference"
        )
        .with_children([ManualItem::new("reference/config", "Config")])])])
    );
}

#[test]
fn a_page_without_a_blob_has_none() {
    let mut manual = sample().clone();

    for page in &mut manual.pages {
        page.blob = None;
        page.heading = false;
    }

    let page = ManualSource::page(&manual, "reference/");
    assert_eq!(
        page,
        Some(ManualPage::new(
            "Reference \"quoted\"",
            "<h1>Reference</h1>\n<p>a\\b\t\u{7f} ✓</p>\n"
        ))
    );
}

#[test]
fn a_manual_crosses_threads() {
    fn crosses<T: Send + Sync>() {}

    crosses::<Manual>();
}

#[test]
fn an_owned_manual_is_shared() {
    let owned = ManualRef::from(sample().clone());
    assert_eq!(
        owned.get().map(|manual| manual.href("")),
        Some(String::from("#/docs/"))
    );
    assert_eq!(owned, owned.clone());
    assert_ne!(owned, ManualRef::from(sample()));
    assert_ne!(ManualRef::from(Arc::new(Manual::empty())), ManualRef::NONE);
    assert_ne!(ManualRef::from(Some(Manual::empty())), ManualRef::NONE);
    assert_eq!(ManualRef::from(None::<Manual>), ManualRef::NONE);
}

#[cfg(feature = "yew023")]
mod yew {
    use yew023::html::IntoPropValue;

    use super::*;

    /// What `manual={...}` does with each value in sockel's `Manual` component.
    fn prop(value: impl IntoPropValue<ManualRef>) -> ManualRef {
        value.into_prop_value()
    }

    #[test]
    fn an_included_manual_is_a_prop_value() {
        let manual = sample();
        assert_eq!(prop(manual), ManualRef::from(manual));
        assert_eq!(prop(Some(manual)), ManualRef::from(manual));
        assert_eq!(prop(None::<&'static Manual>), ManualRef::NONE);
    }

    #[test]
    fn an_owned_manual_is_a_prop_value() {
        assert_ne!(prop(sample().clone()), ManualRef::NONE);
        assert_ne!(prop(Arc::new(Manual::empty())), ManualRef::NONE);
    }
}
