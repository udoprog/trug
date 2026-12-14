//! Code blocks marked up with a class per kind of token.

use std::collections::HashMap;

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

use self::Meaning::{Is, Outer, Plain};

/// What a token is. The classes are public: apps style them, and the Sass in
/// `style/` has a rule for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Token {
    Keyword,
    Name,
    Member,
    Type,
    Function,
    Number,
    String,
    Comment,
    Operator,
    Punctuation,
}

impl Token {
    #[cfg(test)]
    const ALL: [Token; 10] = [
        Token::Keyword,
        Token::Name,
        Token::Member,
        Token::Type,
        Token::Function,
        Token::Number,
        Token::String,
        Token::Comment,
        Token::Operator,
        Token::Punctuation,
    ];

    pub(super) fn class(self) -> &'static str {
        match self {
            Token::Keyword => "trug-code-keyword",
            Token::Name => "trug-code-name",
            Token::Member => "trug-code-member",
            Token::Type => "trug-code-type",
            Token::Function => "trug-code-function",
            Token::Number => "trug-code-number",
            Token::String => "trug-code-string",
            Token::Comment => "trug-code-comment",
            Token::Operator => "trug-code-operator",
            Token::Punctuation => "trug-code-punctuation",
        }
    }
}

/// What a scope says about its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Meaning {
    Is(Token),
    /// Plain text, for code nested in a token such as a string.
    Plain,
    /// Whatever the scope around it says.
    Outer,
}

/// The scopes of the grammars by prefix: the longest prefix of a scope wins,
/// and the innermost scope with a meaning decides.
const SCOPES: &[(&str, Meaning)] = &[
    ("comment", Is(Token::Comment)),
    ("constant", Is(Token::Number)),
    ("constant.character", Is(Token::String)),
    ("constant.other.placeholder", Is(Token::String)),
    ("entity.name", Is(Token::Type)),
    ("entity.name.function", Is(Token::Function)),
    ("entity.name.tag", Is(Token::Keyword)),
    // The keys of TOML and YAML.
    ("entity.name.tag.toml", Is(Token::Member)),
    ("entity.name.tag.yaml", Is(Token::Member)),
    ("entity.other", Is(Token::Member)),
    ("keyword", Is(Token::Keyword)),
    ("keyword.operator", Is(Token::Operator)),
    ("markup.deleted", Is(Token::Keyword)),
    ("markup.inserted", Is(Token::String)),
    ("meta.interpolation", Plain),
    ("punctuation", Is(Token::Punctuation)),
    // The sigils and quotes of a token, such as `$` and `--`.
    ("punctuation.definition.comment", Outer),
    ("punctuation.definition.constant", Outer),
    ("punctuation.definition.custom-property", Outer),
    ("punctuation.definition.entity", Outer),
    ("punctuation.definition.keyword", Outer),
    ("punctuation.definition.parameter", Outer),
    ("punctuation.definition.string", Outer),
    ("punctuation.definition.variable", Is(Token::Name)),
    ("punctuation.terminator.entity", Outer),
    ("source", Plain),
    ("storage", Is(Token::Keyword)),
    ("string", Is(Token::String)),
    ("support.class", Is(Token::Type)),
    ("support.constant", Is(Token::Number)),
    ("support.function", Is(Token::Function)),
    ("support.macro", Is(Token::Function)),
    ("support.type", Is(Token::Type)),
    ("support.type.custom-property", Is(Token::Member)),
    ("support.type.property-name", Is(Token::Member)),
    ("text", Plain),
    ("variable", Is(Token::Name)),
    ("variable.function", Is(Token::Function)),
    ("variable.language", Is(Token::Keyword)),
    ("variable.other.member", Is(Token::Member)),
    ("variable.parameter.option", Is(Token::Member)),
];

/// Text of one kind, `None` for plain text.
pub(super) type Run = (Option<Token>, String);

/// The grammars, loaded for the first block that names a language.
pub(super) struct Highlighter {
    syntaxes: SyntaxSet,
    /// [`SCOPES`], the longest first.
    scopes: Vec<(Scope, Meaning)>,
    /// The meaning of each scope seen so far.
    seen: HashMap<Scope, Meaning>,
}

impl Highlighter {
    pub(super) fn new() -> Self {
        let mut scopes = SCOPES
            .iter()
            .filter_map(|(scope, meaning)| Some((Scope::new(scope).ok()?, *meaning)))
            .collect::<Vec<_>>();
        scopes.sort_by_key(|(scope, _)| std::cmp::Reverse(scope.len()));

        Self {
            syntaxes: two_face::syntax::extra_newlines(),
            scopes,
            seen: HashMap::new(),
        }
    }

    fn syntax(&self, lang: &str) -> Option<&SyntaxReference> {
        match lang {
            "" => None,
            "shell" => self.syntaxes.find_syntax_by_token("sh"),
            lang => self.syntaxes.find_syntax_by_token(lang),
        }
    }

    /// `code` in runs that join back to it. `None` for a language without a
    /// grammar, or code its grammar fails on.
    pub(super) fn runs(&mut self, lang: &str, code: &str) -> Option<Vec<Run>> {
        let mut state = ParseState::new(self.syntax(lang)?);
        let mut stack = ScopeStack::new();
        let mut runs = Vec::<Run>::new();

        for line in code.split_inclusive('\n') {
            let ops = state.parse_line(line, &self.syntaxes).ok()?;
            let mut at = 0usize;

            for (to, op) in &ops {
                self.push(&mut runs, &stack, line.get(at..*to)?);
                at = *to;
                stack.apply(op).ok()?;
            }

            self.push(&mut runs, &stack, line.get(at..)?);
        }

        Some(runs)
    }

    fn push(&mut self, runs: &mut Vec<Run>, stack: &ScopeStack, text: &str) {
        if text.is_empty() {
            return;
        }

        let token = self.token(stack);

        match runs.last_mut() {
            Some((last, run)) if *last == token => run.push_str(text),
            _ => runs.push((token, text.to_owned())),
        }
    }

    fn token(&mut self, stack: &ScopeStack) -> Option<Token> {
        let scopes = &self.scopes;

        for scope in stack.as_slice().iter().rev() {
            let meaning = *self.seen.entry(*scope).or_insert_with(|| {
                scopes
                    .iter()
                    .find(|(prefix, _)| prefix.is_prefix_of(*scope))
                    .map_or(Outer, |(_, meaning)| *meaning)
            });

            match meaning {
                Is(token) => return Some(token),
                Plain => return None,
                Outer => {}
            }
        }

        None
    }
}

#[cfg(test)]
mod tests;
