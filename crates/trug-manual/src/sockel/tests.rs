use crate::Manual;

fn sample() -> &'static Manual {
    crate::__include_file!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/sample.rs"))
}

/// The tests for one sockel-core.
macro_rules! tests {
    ($sockel_core:ident) => {
        use yew023::html::IntoPropValue;
        use $sockel_core::{ManualGroup, ManualItem, ManualPage, ManualRef, ManualSource};

        use super::sample;
        use crate::Manual;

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
                    .heading(true)
                    .blob("https://example.com/blob/main/manual/reference/README.md")
                )
            );
            assert_eq!(manual.page("missing"), None);
            assert_eq!(
                manual.navigation(),
                vec![ManualGroup::new(
                    "Chapters",
                    vec![
                        ManualItem::new("reference/", "Reference")
                            .children(vec![ManualItem::new("reference/config", "Config")])
                    ]
                )]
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
            let owned = prop(sample().clone());
            assert_eq!(
                owned.get().map(|manual| manual.href("")),
                Some(String::from("#/docs/"))
            );
            assert_ne!(owned, ManualRef::NONE);
            assert_ne!(ManualRef::from(Some(Manual::empty())), ManualRef::NONE);
            assert_eq!(ManualRef::from(None::<Manual>), ManualRef::NONE);
            assert_ne!(prop(std::rc::Rc::new(Manual::empty())), ManualRef::NONE);
        }
    };
}

#[cfg(feature = "sockel-core024")]
mod core024 {
    tests!(sockel_core024);
}

#[cfg(feature = "sockel-core026")]
mod core026 {
    tests!(sockel_core026);
}
