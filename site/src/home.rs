use wasm_bindgen_futures::{JsFuture, spawn_local};
use yew::prelude::*;

use sockel_yew023::{
    Button, ButtonVariant, Card, CardGrid, Cluster, CodeSnippet, Gap, GridSize, Inset, SectionHead,
    Stack,
};

use crate::{GITHUB, class, github_logo};

const INSTALL: &str = "curl -fsSL https://udoprog.github.io/trug/install.sh | sh";
const FROM_SOURCE: &str = "cargo install trug";

/// The strengths, as the crate docs give them.
const STRENGTHS: &[(&str, &str)] = &[
    (
        "Crates can ship their own styles",
        "A UI crate can keep its Sass beside its Rust code. Your app imports those styles with @use \"pkg:<crate>\" without npm or copied files, and stylesheets tied to a Cargo feature drop out when that feature is off.",
    ),
    (
        "Failed builds leave your site intact",
        "Each build writes into a temporary staging directory and replaces dist only after every step succeeds. While serving, a failed build keeps the last working page up and shows build errors in an overlay.",
    ),
    (
        "One binary alongside Rust",
        "Sass compiles inside trug itself, with no Node or dart-sass to install. trug downloads and caches the matching wasm-bindgen and wasm-opt tools automatically, so later builds work offline.",
    ),
    (
        "Built-in dev server",
        "Rebuilds and reloads the browser after each successful build, proxies HTTP and WebSocket routes to your backend, adds custom response headers, supports client-side routing, and serves under a URL prefix.",
    ),
    (
        "Sandboxed build modules",
        "Generate extra files during a build—such as an install script or this site's manual—using WebAssembly modules that can only read the files you grant them, with outputs cached between builds.",
    ),
    (
        "Familiar if you know trunk",
        "Uses the same config layout and HTML directive style: rename Trunk.toml to Trug.toml, data-trunk to data-trug, and data-trunk-public-url to data-trug-public-url. Unknown options are reported as errors rather than ignored.",
    ),
];

/// The commands of a first session, from the manual's first chapters.
const SESSION: &str = "rustup target add wasm32-unknown-unknown
trug serve            # build, serve on 127.0.0.1:8080, rebuild on change
trug build --release  # optimized build into dist";

#[derive(Properties, PartialEq)]
struct CopyProps {
    text: AttrValue,
}

#[function_component]
fn CopyButton(props: &CopyProps) -> Html {
    let label = use_state(|| "Copy");

    let onclick = {
        let label = label.clone();
        let text = props.text.clone();

        Callback::from(move |_: MouseEvent| {
            let Some(window) = web_sys::window() else {
                return;
            };

            let promise = window.navigator().clipboard().write_text(&text);
            let label = label.clone();

            spawn_local(async move {
                match JsFuture::from(promise).await {
                    Ok(_) => label.set("Copied"),
                    Err(_) => label.set("Press Ctrl+C"),
                }
            });
        })
    };

    html! {
        <Button {onclick}>{ *label }</Button>
    }
}

#[derive(Properties, PartialEq)]
struct CommandProps {
    text: AttrValue,
}

/// A command beside the button that copies it.
#[function_component]
fn Command(props: &CommandProps) -> Html {
    html! {
        <Cluster nowrap=true class={class::MEASURE}>
            <CodeSnippet code={props.text.clone()} class={classes!(class::TERMINAL, sockel_yew023::class::GROW)} />
            <CopyButton text={props.text.clone()} />
        </Cluster>
    }
}

#[function_component]
pub fn Home() -> Html {
    html! {
        <main class={class::HOME}>
            <section class={class::HERO}>
                <Stack gap={Gap::Loose}>
                    <h1 class={class::HERO_TITLE}>{ "Build Rust apps for the browser" }</h1>
                    <p class={class::LEAD}>
                        { "trug is a build tool and dev server for Rust web apps. Point it at an \
                           index.html and it compiles your Rust crate to WebAssembly, builds your \
                           Sass stylesheets, and writes a ready-to-serve dist directory. Failed \
                           builds leave the last working output intact, and trug serve rebuilds \
                           and reloads as you edit." }
                    </p>
                    <Cluster>
                        <Button variant={ButtonVariant::Primary} href="#/manual/">{ "Read the manual" }</Button>
                        <Button href="#install">{ "Install" }</Button>
                        <Button variant={ButtonVariant::Ghost} href={GITHUB} icon={github_logo()}>{ "GitHub" }</Button>
                    </Cluster>
                </Stack>
            </section>

            <section class={class::SECTION}>
                <Stack gap={Gap::Loose}>
                    <SectionHead title={html! { "What trug does" }} />
                    <CardGrid size={GridSize::Wide}>
                        { for STRENGTHS.iter().map(|(title, text)| html! {
                            <Card tag="li" gap={Gap::Snug}>
                                <strong>{ *title }</strong>
                                <p class={class::MUTED}>{ *text }</p>
                            </Card>
                        }) }
                    </CardGrid>
                </Stack>
            </section>

            <section class={class::SECTION}>
                <Stack gap={Gap::Loose}>
                    <SectionHead title={html! { "Quick start" }} />
                    <Card gap={Gap::Tight} inset={Inset::Compact} class={class::MEASURE}>
                        <p class={class::MUTED}>
                            { "Add an index.html beside your Cargo.toml with a <link data-trug rel=\"rust\"> tag, then run:" }
                        </p>
                        <CodeSnippet code={SESSION} class={class::TERMINAL} />
                        <a href="#/manual/first-app">{ "Walk through a first app →" }</a>
                    </Card>
                </Stack>
            </section>

            <section class={class::SECTION} id="install">
                <Stack gap={Gap::Loose} flush=true>
                    <SectionHead title={html! { "Install" }} />
                    <p>
                        { "On Linux (x86_64) and macOS (aarch64), install the latest release into " }
                        <code>{ "~/.local/bin" }</code>
                        { ":" }
                    </p>
                    <Command text={INSTALL} />
                    <p class={class::MUTED}>
                        { "Set " }<code>{ "TRUG_INSTALL_DIR" }</code>{ " to install elsewhere, or " }
                        <code>{ "TRUG_VERSION" }</code>
                        { " to pin a release. On Windows, download the zip from the " }
                        <a href={format!("{GITHUB}/releases")}>{ "releases page" }</a>
                        { ". Once installed, " }<code>{ "trug update" }</code>{ " upgrades trug itself." }
                    </p>
                    <p>{ "Or build it from source with cargo:" }</p>
                    <Command text={FROM_SOURCE} />
                    <p>
                        <a href="#/manual/installing">{ "Full installation guide →" }</a>
                    </p>
                </Stack>
            </section>
        </main>
    }
}
