//! The `sockel` feature: a [`Manual`] is a [sockel] manual, and with the
//! `yew023` feature it goes straight into the `manual` prop of sockel's
//! `Manual` component for Yew.
//!
//! [sockel]: https://docs.rs/sockel-core

use std::sync::Arc;

use sockel_core::{ManualGroup, ManualItem, ManualNavigation, ManualPage, ManualRef, ManualSource};
#[cfg(feature = "yew023")]
use yew023::html::IntoPropValue;

use crate::{Item, Manual};

impl ManualSource for Manual {
    fn href(&self, route: &str) -> String {
        Manual::href(self, route)
    }

    fn page(&self, route: &str) -> Option<ManualPage<'_>> {
        let page = Manual::page(self, route)?;
        let view = ManualPage::new(&page.title, &page.html).with_heading(page.heading);

        Some(match &page.blob {
            Some(blob) => view.with_blob(blob),
            None => view,
        })
    }

    fn navigation(&self) -> ManualNavigation<'_> {
        self.navigation
            .iter()
            .map(|group| ManualGroup::new(&group.title).with_items(items(&group.items)))
            .collect()
    }
}

fn items(items_: &[Item]) -> Vec<ManualItem<'_>> {
    items_
        .iter()
        .map(|item| ManualItem::new(&item.route, &item.label).with_children(items(&item.children)))
        .collect()
}

/// An owned manual, shared from here on. An `Option<Manual>` converts too, with
/// `ManualRef::from`; the orphan rule keeps it from being a prop value.
impl From<Manual> for ManualRef {
    fn from(manual: Manual) -> Self {
        ManualRef::from(Arc::new(manual))
    }
}

/// The manual [`include!`](crate::include!) gives.
#[cfg(feature = "yew023")]
impl IntoPropValue<ManualRef> for &'static Manual {
    fn into_prop_value(self) -> ManualRef {
        ManualRef::from(self)
    }
}

#[cfg(feature = "yew023")]
impl IntoPropValue<ManualRef> for Manual {
    fn into_prop_value(self) -> ManualRef {
        ManualRef::from(self)
    }
}

#[cfg(test)]
mod tests;
