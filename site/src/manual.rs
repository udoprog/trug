use yew::prelude::*;

use trug_manual::Manual;

use crate::class;

#[derive(Properties, PartialEq)]
pub struct ManualProps {
    pub manual: &'static Manual,
    pub route: AttrValue,
}

/// The manual in the site's `<main>`: sockel's `Manual`, its navigation
/// beside the page.
#[function_component]
pub fn ManualPage(props: &ManualProps) -> Html {
    html! {
        <main class={class::MANUAL}>
            <sockel_yew023::Manual manual={props.manual} route={props.route.clone()} />
        </main>
    }
}
