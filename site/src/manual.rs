use std::rc::Rc;

use yew::prelude::*;

use sockel::{Gap, LoadState, Loadable, NavItem, NavList, PageHead, SectionHead, Stack};
use trug_manual::{Item, Manual};

use crate::class;

/// The manual as the app has it: fetched once, at startup.
#[derive(Clone, PartialEq)]
pub enum Loaded {
    Loading,
    Ready(Rc<Manual>),
    Failed(AttrValue),
}

impl Loaded {
    pub fn manual(&self) -> Option<&Manual> {
        match self {
            Loaded::Ready(manual) => Some(manual),
            _ => None,
        }
    }
}

#[derive(Properties, PartialEq)]
pub struct ManualProps {
    pub loaded: Loaded,
    pub route: AttrValue,
}

#[function_component]
pub fn ManualPage(props: &ManualProps) -> Html {
    let (state, nav, article) = match &props.loaded {
        Loaded::Loading => (LoadState::Loading, Html::default(), Html::default()),
        Loaded::Failed(..) => (LoadState::Error, Html::default(), Html::default()),
        Loaded::Ready(manual) => (
            LoadState::Ready,
            navigation(manual, &props.route),
            article(manual, &props.route),
        ),
    };

    let error = match &props.loaded {
        Loaded::Failed(error) => Some(error.clone()),
        _ => None,
    };

    html! {
        <div class={class::MANUAL}>
            <aside class={class::MANUAL_NAV}>{ nav }</aside>
            <main class={class::MANUAL_PAGE}>
                <Loadable {state} rows={12} error="The manual could not be loaded." error_cause={error}>
                    <Stack gap={Gap::Loose}>{ article }</Stack>
                </Loadable>
            </main>
        </div>
    }
}

fn article(manual: &Manual, route: &str) -> Html {
    let Some(page) = manual.page(route) else {
        return html! {
            <>
                <PageHead title={html! { "Page not found" }} />
                <p>
                    { "There is no such page in the manual. Start from " }
                    <a href={manual.href("")}>{ "its contents" }</a>
                    { "." }
                </p>
            </>
        };
    };

    html! {
        <>
            if !page.heading {
                <PageHead title={html! { page.title.clone() }} />
            }
            <div class={class::MARKDOWN}>
                { Html::from_html_unchecked(AttrValue::from(page.html.clone())) }
            </div>
            if let Some(blob) = &page.blob {
                <a href={blob.clone()} class={class::MUTED}>{ "View this page on GitHub" }</a>
            }
        </>
    }
}

fn navigation(manual: &Manual, route: &AttrValue) -> Html {
    html! {
        <Stack gap={Gap::Loose}>
            <NavList label="The manual" value={route.clone()}
                items={vec![NavItem::new("", "Contents").href(manual.href(""))]} />
            { for manual.navigation.iter().map(|group| html! {
                <Stack gap={Gap::Snug}>
                    <SectionHead title={html! { group.title.clone() }} class={sockel::class::LABEL} />
                    { nav_tree(manual, &group.title, &group.items, route) }
                </Stack>
            }) }
        </Stack>
    }
}

/// `items` as navigation lists, the pages under an item in an indented branch
/// after it.
fn nav_tree(manual: &Manual, label: &str, items: &[Item], current: &AttrValue) -> Html {
    let mut parts = Vec::new();
    let mut run = Vec::new();

    let list = |run: &mut Vec<NavItem>| {
        html! {
            <NavList label={label.to_owned()} value={current.clone()} items={std::mem::take(run)} />
        }
    };

    for item in items {
        run.push(
            NavItem::new(item.route.clone(), item.label.clone()).href(manual.href(&item.route)),
        );

        if !item.children.is_empty() {
            parts.push(list(&mut run));
            parts.push(html! {
                <Stack gap={Gap::Snug} class={class::NAV_BRANCH}>
                    { nav_tree(manual, &item.label, &item.children, current) }
                </Stack>
            });
        }
    }

    if !run.is_empty() {
        parts.push(list(&mut run));
    }

    html! { <Stack gap={Gap::Snug}>{ for parts }</Stack> }
}
