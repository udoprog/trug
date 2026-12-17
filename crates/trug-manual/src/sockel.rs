//! The `sockel-core024` and `sockel-core026` features: a [`Manual`] is a
//! [sockel] manual, so it goes straight into the `manual` prop of sockel's
//! `Manual` component.
//!
//! [sockel]: https://docs.rs/sockel

/// The implementation for one sockel-core.
macro_rules! implement {
    ($sockel_core:ident) => {
        use std::rc::Rc;

        use yew023::html::IntoPropValue;
        use $sockel_core::{ManualGroup, ManualItem, ManualPage, ManualRef, ManualSource};

        use crate::{Item, Manual};

        impl ManualSource for Manual {
            fn href(&self, route: &str) -> String {
                Manual::href(self, route)
            }

            fn page(&self, route: &str) -> Option<ManualPage<'_>> {
                let page = Manual::page(self, route)?;
                let view = ManualPage::new(&page.title, &page.html).heading(page.heading);

                Some(match &page.blob {
                    Some(blob) => view.blob(blob),
                    None => view,
                })
            }

            fn navigation(&self) -> Vec<ManualGroup<'_>> {
                self.navigation
                    .iter()
                    .map(|group| ManualGroup::new(&group.title, items(&group.items)))
                    .collect()
            }
        }

        fn items(items_: &[Item]) -> Vec<ManualItem<'_>> {
            items_
                .iter()
                .map(|item| {
                    ManualItem::new(&item.route, &item.label).children(items(&item.children))
                })
                .collect()
        }

        /// An owned manual, shared from here on. An `Option<Manual>` converts too, with
        /// `ManualRef::from`; the orphan rule keeps it from being a prop value.
        impl From<Manual> for ManualRef {
            fn from(manual: Manual) -> Self {
                ManualRef::from(Rc::new(manual))
            }
        }

        /// The manual [`include!`](crate::include!) gives.
        impl IntoPropValue<ManualRef> for &'static Manual {
            fn into_prop_value(self) -> ManualRef {
                ManualRef::from(self)
            }
        }

        impl IntoPropValue<ManualRef> for Manual {
            fn into_prop_value(self) -> ManualRef {
                ManualRef::from(self)
            }
        }
    };
}

#[cfg(feature = "sockel-core024")]
mod core024 {
    implement!(sockel_core024);
}

#[cfg(feature = "sockel-core026")]
mod core026 {
    implement!(sockel_core026);
}

#[cfg(test)]
mod tests;
