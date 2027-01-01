//! trug's site: what trug is for, and its manual rendered from `manual/` by
//! the trug-manual module and compiled in.

mod home;
mod manual;
mod route;

#[path = "style.rs"]
mod class;

pub const GITHUB: &str = "https://github.com/udoprog/trug";

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use yew::prelude::*;

use sockel_yew023::{BrandLogo, Cluster, Gap, Justify};

use manual::ManualPage;
use route::Route;

/// GitHub's logo, for a link whose label already names it.
fn github_logo() -> Html {
    let light = class::Icon::GithubInvertocatBlack.url();
    let dark = class::Icon::GithubInvertocatWhite.url();

    html! { <BrandLogo src={light} dark={dark} alt="" /> }
}

/// The label of a text link to the repository. The text stays inline, so that the
/// link's underline reaches it.
fn github_label() -> Html {
    html! {
        <>
            { github_logo() }
            { "\u{a0}GitHub" }
        </>
    }
}

fn current_route() -> Route {
    let hash = web_sys::window()
        .and_then(|w| w.location().hash().ok())
        .unwrap_or_default();
    Route::parse(&hash)
}

/// Names the page in the window's title and shows its anchor, else its top.
fn show(route: &Route) {
    let Some(window) = web_sys::window() else {
        return;
    };

    let document = window.document();

    if let Some(document) = &document {
        document.set_title(&route.title(trug_manual::include!()));
    }

    let target = route
        .anchor()
        .and_then(|id| document?.get_element_by_id(id));

    match target {
        Some(target) => target.scroll_into_view(),
        None => window.scroll_to_with_x_and_y(0.0, 0.0),
    }
}

#[function_component]
fn App() -> Html {
    let route = use_state(current_route);
    {
        let route = route.clone();

        use_effect_with((), move |()| {
            let listener = Closure::<dyn Fn()>::new(move || route.set(current_route()));
            let window = web_sys::window();

            if let Some(window) = &window {
                let _ = window.add_event_listener_with_callback(
                    "hashchange",
                    listener.as_ref().unchecked_ref(),
                );
            }

            move || {
                if let Some(window) = window {
                    let _ = window.remove_event_listener_with_callback(
                        "hashchange",
                        listener.as_ref().unchecked_ref(),
                    );
                }
            }
        });
    }

    use_effect_with((*route).clone(), show);

    let page = match &*route {
        Route::Home { .. } => html! { <home::Home /> },
        Route::Manual { page, .. } => html! {
            <ManualPage manual={trug_manual::include!()} route={AttrValue::from(page.clone())} />
        },
    };

    let in_manual = matches!(&*route, Route::Manual { .. });

    html! {
        <>
            <header class={class::BAR}>
                <Cluster justify={Justify::Between} class={class::BAR_INNER}>
                    <a href="#/" class={class::BRAND}>
                        <Cluster tag="span" gap={Gap::Tight} inline=true nowrap=true>
                            <img src="icon.svg" alt="" width="28" height="28" />
                            { "trug" }
                        </Cluster>
                    </a>
                    <Cluster tag="nav" gap={Gap::Loose}>
                        <a href="#/manual/" class={class::BAR_LINK}
                            aria-current={in_manual.then_some("page")}>{ "Manual" }</a>
                        <a href="#install" class={class::BAR_LINK}>{ "Install" }</a>
                        <a href="https://docs.rs/trug" class={class::BAR_LINK}>{ "API" }</a>
                        <a href={GITHUB} class={class::BAR_LINK}>{ github_label() }</a>
                    </Cluster>
                </Cluster>
            </header>
            { page }
            <footer class={class::FOOTER}>
                <Cluster gap={Gap::Loose} justify={Justify::Center}>
                    <a href="#/manual/">{ "Manual" }</a>
                    <a href={GITHUB}>{ github_label() }</a>
                    <a href={format!("{GITHUB}/releases")}>{ "Releases" }</a>
                    <span>{ "MIT or Apache-2.0" }</span>
                </Cluster>
            </footer>
        </>
    }
}

fn main() {
    // Decoded before the first render, which then fits in one of yew's frames: past its 16 ms
    // deadline yew paints before running effects, and a deep link would show the page's top
    // before scrolling to its heading.
    let _ = trug_manual::include!();
    yew::Renderer::<App>::new().render();
}
