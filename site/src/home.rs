use wasm_bindgen_futures::{JsFuture, spawn_local};
use yew::prelude::*;

use sockel::{
    Button, ButtonVariant, Card, CardGrid, Cluster, CodeSnippet, Gap, GridSize, Inset, SectionHead,
    Stack,
};

use crate::{GITHUB, class};

const INSTALL: &str = "curl -fsSL https://udoprog.github.io/trug/install.sh | sh";
const FROM_SOURCE: &str = "cargo install trug";

/// The strengths, as the crate docs give them.
const STRENGTHS: &[(&str, &str)] = &[
    (
        "Crates ship their own styles",
        "A component crate keeps its Sass beside its Rust code, and the app pulls it in with @use \"pkg:<crate>\". Styles follow your dependency graph, and a stylesheet tied to a Cargo feature goes away with it.",
    ),
    (
        "A broken build never breaks your page",
        "Every build goes to a staging directory that replaces dist in one rename, and only if it succeeded. While serving, a failed build keeps the last good page up with cargo's errors over it.",
    ),
    (
        "No toolchain to assemble",
        "One binary: Sass compiles in-process, so there is no Node or dart-sass. wasm-bindgen and wasm-opt are fetched at the right versions and cached, so later builds work offline.",
    ),
    (
        "A dev server for real apps",
        "Live reload after every good build, HTTP and WebSocket proxies to your backend, custom headers, SPA fallback and a public URL prefix.",
    ),
    (
        "Sandboxed build modules",
        "Generate files such as install.sh or this site's manual with wasm modules that only see the files you grant them, and whose runs are cached.",
    ),
    (
        "Three renames from trunk",
        "Trunk.toml becomes Trug.toml and data-trunk becomes data-trug. The rest of your app stays as it is.",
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
            <CodeSnippet code={props.text.clone()} class={classes!(class::TERMINAL, sockel::class::GROW)} />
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
                        { "trug compiles your crate to WebAssembly, runs wasm-bindgen, compiles your \
                           Sass and the Sass your crates ship, and writes a ready-to-serve dist with \
                           content-hashed files. A failed build never replaces the last good one, and \
                           trug serve rebuilds and reloads as you edit." }
                    </p>
                    <Cluster>
                        <Button variant={ButtonVariant::Primary} href="#/manual/">{ "Read the manual" }</Button>
                        <Button href="#install">{ "Install" }</Button>
                        <Button variant={ButtonVariant::Ghost} href={GITHUB}>{ "GitHub" }</Button>
                    </Cluster>
                </Stack>
            </section>

            <section class={class::SECTION}>
                <Stack gap={Gap::Loose}>
                    <SectionHead title={html! { "Why trug" }} />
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
                    <SectionHead title={html! { "See it work" }} />
                    <Card gap={Gap::Tight} inset={Inset::Compact} class={class::MEASURE}>
                        <p class={class::MUTED}>
                            { "An index.html with a rel=\"rust\" link beside your Cargo.toml is all it needs." }
                        </p>
                        <CodeSnippet code={SESSION} class={class::TERMINAL} />
                        <a href="#/manual/first-app">{ "A first app →" }</a>
                    </Card>
                </Stack>
            </section>

            <section class={class::SECTION} id="install">
                <Stack gap={Gap::Loose} flush=true>
                    <SectionHead title={html! { "Install" }} />
                    <p>
                        { "On Linux and macOS, install the latest release into " }
                        <code>{ "~/.local/bin" }</code>
                        { ":" }
                    </p>
                    <Command text={INSTALL} />
                    <p class={class::MUTED}>
                        { "Set " }<code>{ "TRUG_INSTALL_DIR" }</code>{ " to install elsewhere, or " }
                        <code>{ "TRUG_VERSION" }</code>
                        { " to pin a release. On Windows, download the zip from the " }
                        <a href={format!("{GITHUB}/releases")}>{ "releases" }</a>
                        { ". Once installed, " }<code>{ "trug update" }</code>{ " upgrades trug itself." }
                    </p>
                    <p>{ "Or build it from source with cargo:" }</p>
                    <Command text={FROM_SOURCE} />
                    <p>
                        <a href="#/manual/installing">{ "Installing trug →" }</a>
                    </p>
                </Stack>
            </section>
        </main>
    }
}
