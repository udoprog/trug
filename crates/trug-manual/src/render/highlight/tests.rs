use super::*;

const SASS: &str = include_str!("../../../style/_index.scss");

/// The text of each run of `token` in `code`.
fn texts(lang: &str, code: &str, token: Token) -> Vec<String> {
    Highlighter::new()
        .runs(lang, code)
        .unwrap()
        .into_iter()
        .filter(|(run, _)| *run == Some(token))
        .map(|(_, text)| text.trim().to_owned())
        .collect()
}

#[test]
fn runs_join_back_to_the_code() {
    let mut highlighter = Highlighter::new();

    for (lang, code) in [
        (
            "rust",
            "/* a\n b */ fn main() { \"å\\n{x}\"; 'c' }\n\n\t<&>",
        ),
        ("toml", "# c\n[[a.b]]\nc = { d = \"e\", f = [1, true] }\n"),
        ("sh", "FOO=1 cargo run --x \"$HOME\" | cat << E\nhi\nE\n"),
        ("scss", "@use \"pkg:a\" as b;\n.a { --x: #{$y}; }\n"),
        (
            "html",
            "<a href='x'>&amp;</a><script>let x = `a${b}`;</script>",
        ),
        ("json", "{\"a\": [1, null"),
        ("rust", "\" never closed\n } ) ]"),
        ("rust", ""),
    ] {
        let runs = highlighter.runs(lang, code).unwrap();
        let joined = runs.iter().map(|(_, text)| &**text).collect::<String>();
        assert_eq!(joined, code);

        for pair in runs.windows(2) {
            assert_ne!(pair[0].0, pair[1].0, "{lang}: {pair:?} is one run");
        }
    }
}

#[test]
fn unknown_languages_have_no_runs() {
    let mut highlighter = Highlighter::new();
    assert_eq!(highlighter.runs("", "x"), None);
    assert_eq!(highlighter.runs("nosuch", "x"), None);
    assert!(highlighter.runs("shell", "x").is_some());
}

#[test]
fn sigils_belong_to_their_token() {
    let sh = "cargo run --release \"$HOME\"\n";
    assert_eq!(texts("sh", sh, Token::Function), ["cargo"]);
    assert_eq!(texts("sh", sh, Token::Member), ["--release"]);
    assert_eq!(texts("sh", sh, Token::Name), ["$HOME"]);

    let scss = "a { @include b; color: var(--c, #fff); }\n";
    assert_eq!(texts("scss", scss, Token::Keyword), ["a", "@include"]);
    assert_eq!(texts("scss", scss, Token::Member), ["color", "--c"]);
    assert_eq!(texts("scss", scss, Token::Number), ["#fff"]);
}

#[test]
fn every_scope_parses() {
    assert_eq!(Highlighter::new().scopes.len(), SCOPES.len());
}

#[test]
fn every_class_has_a_rule() {
    for token in Token::ALL {
        let class = token.class();
        let property = class.replace("trug-code-", "--code-");
        assert!(
            SASS.contains(&format!(".{class} {{\n    color: var({property}, ")),
            "{class}"
        );
    }

    assert_eq!(SASS.matches("\n.").count(), Token::ALL.len());
}
