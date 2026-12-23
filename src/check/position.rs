//! Which string literals of a source sit in a class: the value of something named for one.
//!
//! The reading is lexical. The words around a literal are looked at outwards, group by group:
//! `Some(..)`, tuples, slices and the arms of a `match` or `if` lead on to what holds them, up
//! to an attribute, field, binding or macro named for a class, or a parameter of a source's own
//! `fn` named for one.

use std::collections::BTreeMap;

use crate::source::{CLOSE, OPEN, is_ident, leading};

/// The words of `code`'s class-like literals in a [class position](class_literals): lowercase
/// words and `{}` placeholders only. A literal with a word holding a placeholder is left out.
pub(crate) fn bare_words<'a>(code: &'a str, helpers: &Helpers) -> Vec<&'a str> {
    let class_like = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_lowercase())
            && part
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    };
    let placeholder = |part: &str| part.starts_with('{') && part.ends_with('}');
    let literals = class_literals(code, helpers, |literal| {
        literal
            .split_whitespace()
            .all(|part| class_like(part) || placeholder(part))
    });
    literals
        .into_iter()
        .flat_map(str::split_whitespace)
        .filter(|part| class_like(part))
        .collect()
}

/// For each `fn` in the sources (a method's name led by `.`), which of its parameters past
/// `self` are named for a class.
pub(crate) type Helpers = BTreeMap<String, Vec<bool>>;

pub(crate) fn helpers(code: &str, helpers: &mut Helpers) {
    let mut rest = code;
    while let Some(at) = rest.find("fn ") {
        let before_ok = rest
            .get(..at)
            .and_then(|head| head.chars().next_back())
            .is_none_or(|c| !is_ident(c));
        rest = rest.get(at.saturating_add(3)..).unwrap_or_default();
        let name_end = rest.find(|c: char| !is_ident(c)).unwrap_or(rest.len());
        let name = rest.get(..name_end).unwrap_or_default();
        let Some(open) = rest.find('(') else {
            break;
        };
        let between = rest.get(name_end..open).unwrap_or_default();
        if !before_ok || name.is_empty() || between.contains([';', '{']) {
            continue;
        }
        let mut depth = 0usize;
        let mut params = Vec::new();
        let mut start = open.saturating_add(1);
        for (i, c) in rest.get(open..).unwrap_or_default().char_indices() {
            let i = open.saturating_add(i);
            match c {
                '(' | '[' | '<' => depth = depth.saturating_add(1),
                '>' if rest.get(..i).is_some_and(|head| head.ends_with('-')) => {}
                ')' | ']' | '>' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        params.extend(rest.get(start..i));
                        break;
                    }
                }
                ',' if depth == 1 => {
                    params.extend(rest.get(start..i));
                    start = i.saturating_add(1);
                }
                _ => {}
            }
        }
        let is_self = |param: &str| {
            param
                .split(':')
                .next()
                .unwrap_or("")
                .split(|c: char| !is_ident(c))
                .any(|word| word == "self")
        };
        let method = params.first().is_some_and(|param| is_self(param));
        let flags: Vec<bool> = params
            .iter()
            .map(|param| param.trim())
            .filter(|param| !param.is_empty() && !is_self(param))
            .map(|param| names_class(param.split(':').next().unwrap_or("")))
            .collect();
        let key = if method {
            format!(".{name}")
        } else {
            name.to_owned()
        };
        let known = helpers.entry(key).or_default();
        known.resize(known.len().max(flags.len()), false);
        for (known, flag) in known.iter_mut().zip(flags) {
            *known |= flag;
        }
    }
}

/// The identifier (or kebab word) `head` ends with, past any trailing space and `!`.
fn ident_before(head: &str) -> &str {
    let head = head.trim_end().trim_end_matches('!');
    let at = head
        .char_indices()
        .rev()
        .find(|(_, c)| !(is_ident(*c) || *c == '-'))
        .map_or(0, |(at, c)| at.saturating_add(c.len_utf8()));
    head.get(at..).unwrap_or_default()
}

fn names_class(name: &str) -> bool {
    name.to_ascii_lowercase().contains("class")
}

/// How the way out of a group, from where the source has been read to back to the group's
/// opening, ends.
#[derive(Clone, Copy, Debug)]
enum Way<'a> {
    /// At the opening.
    Out,
    /// At the `:` after a field's name: in a class when it is named for one, and no `,` has
    /// followed.
    Field(bool),
    /// At the `=` of the binding to this pattern.
    Binding(&'a str),
    /// At something else, in a class or not.
    End(bool),
}

/// What opened a group.
#[derive(Clone, Copy, Debug)]
enum Opening<'a> {
    /// Nothing: the source itself.
    Source,
    /// A `{`: whether it is an arm's, or what an attribute or binding is set to.
    Block(bool),
    /// A `(` or `[` after a name, or none, with which of its parameters are named for a class
    /// when it calls a source's own `fn`.
    Call {
        name: &'a str,
        params: Option<&'a [bool]>,
        round: bool,
    },
}

/// The literals which are a pattern's or its guard's if the arm they are in goes on to its
/// `=>`, by index, as seen from the group they are in now.
#[derive(Debug, Default)]
struct Pending {
    /// Of the element, or arm, being read.
    here: Vec<usize>,
    /// Of it too, with a `|` or `if` after them: a block that follows is still the pattern's.
    more: Vec<usize>,
    /// Before its last `,`: only a pattern's if the group closes, as a tuple does.
    before: Vec<usize>,
}

/// An open group.
#[derive(Debug)]
struct Group<'a> {
    opening: Opening<'a>,
    /// Its `,`s so far.
    commas: usize,
    /// The way out for a literal in it, and for one which came out of a block or arm: the last
    /// `if` or `match` heads that, and otherwise its condition holds the literal.
    way: Way<'a>,
    way_headed: Way<'a>,
    pending: Pending,
    /// The last character read in it.
    last: char,
}

impl<'a> Group<'a> {
    fn new(opening: Opening<'a>) -> Self {
        Self {
            opening,
            commas: 0,
            way: Way::Out,
            way_headed: Way::Out,
            pending: Pending::default(),
            last: ' ',
        }
    }

    fn ends(&mut self, way: Way<'a>) {
        self.way = way;
        self.way_headed = way;
    }
}

/// The literals of `code` which `accept` takes and which sit in a class. A tuple's element
/// counts only when bound by a tuple pattern naming it. A pattern, a comparison and what is in
/// the condition of an `if` or `match` do not count.
fn class_literals<'a>(
    code: &'a str,
    helpers: &Helpers,
    accept: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    // The literals found, and whether each has turned out to be a pattern's.
    let mut found: Vec<(&str, bool)> = Vec::new();
    let mut outer: Vec<Group<'_>> = Vec::new();
    let mut group = Group::new(Opening::Source);
    let mut literal = None;
    // Where the statement being read starts, after the last `;`, `{` or `}`, and its last `let`.
    let mut statement = 0usize;
    let mut last_let = None;
    for (i, c) in code.char_indices() {
        let after = i.saturating_add(c.len_utf8());
        let head = code.get(..i).unwrap_or_default();
        let rest = code.get(after..).unwrap_or_default();
        let sentence = code.get(statement..i).unwrap_or_default();
        match c {
            CLOSE => {
                if let Some(start) = literal.take() {
                    let text = code.get(start..i).unwrap_or_default();
                    let next = rest.trim_start();
                    if accept(text)
                        && !next.starts_with("==")
                        && !next.starts_with("!=")
                        && in_class(&group, &outer)
                    {
                        group.pending.here.push(found.len());
                        found.push((text, false));
                    }
                    group.last = ' ';
                }
            }
            OPEN => literal = Some(after),
            _ if literal.is_some() => {}
            '(' | '[' | '{' => {
                let head = head.trim_end();
                let opening = if c == '{' {
                    group.pending.here.clear();
                    let arm = sentence.trim() == "else"
                        || sentence
                            .split(|c: char| !is_ident(c))
                            .any(|word| word == "match" || word == "if");
                    Opening::Block(arm || (head.ends_with('=') && !head.ends_with("==")))
                } else {
                    let name = ident_before(head);
                    Opening::Call {
                        name,
                        params: params(head, name, c, helpers),
                        round: c == '(',
                    }
                };
                group.last = c;
                outer.push(std::mem::replace(&mut group, Group::new(opening)));
            }
            ')' | ']' | '}' => {
                // After a struct pattern the arm goes on; after a block, another may start.
                let next = rest.trim_start();
                let goes_on = c != '}'
                    || next.starts_with([')', ']', '}', ',', '|'])
                    || next.starts_with("=>")
                    || leading(next) == "if";
                let Pending {
                    mut here,
                    mut more,
                    mut before,
                } = std::mem::take(&mut group.pending);
                here.append(&mut more);
                here.append(&mut before);
                if !goes_on {
                    here.clear();
                }
                match outer.pop() {
                    Some(parent) => {
                        let closed = std::mem::replace(&mut group, parent);
                        if matches!(closed.opening, Opening::Block(_)) {
                            group.way = group.way_headed;
                        }
                    }
                    // Nothing leads past a stray bracket.
                    None => group.ends(Way::End(false)),
                }
                group.pending.here.append(&mut here);
            }
            ';' => {
                group.pending = Pending::default();
                group.ends(Way::End(false));
            }
            ',' => {
                group.commas = group.commas.saturating_add(1);
                for way in [&mut group.way, &mut group.way_headed] {
                    if matches!(way, Way::Field(_)) {
                        *way = Way::End(false);
                    }
                }
                let Pending { here, more, before } = &mut group.pending;
                before.append(here);
                before.append(more);
                group.last = c;
            }
            '=' if rest.starts_with('>') => {
                let Pending { here, more, .. } = std::mem::take(&mut group.pending);
                for index in here.into_iter().chain(more) {
                    if let Some((_, pattern)) = found.get_mut(index) {
                        *pattern = true;
                    }
                }
                group.way = group.way_headed;
                group.last = c;
            }
            '=' => {
                group.last = c;
                if head.ends_with(['=', '!', '<', '>']) || rest.starts_with('=') {
                    group.ends(Way::End(false));
                } else if last_let.is_some_and(|at| is_condition(code, statement, at)) {
                    group.way = Way::End(false);
                } else if names_class(ident_before(head)) {
                    group.ends(Way::End(true));
                } else {
                    group.ends(binding(sentence).map_or(Way::End(false), Way::Binding));
                }
            }
            ':' => {
                group.last = c;
                if !head.ends_with(':') && !rest.starts_with(':') {
                    group.ends(Way::Field(names_class(ident_before(head))));
                }
            }
            _ => {
                let starts = !is_ident(group.last);
                group.last = c;
                if c == '|' || (c == 'i' && starts && is_word(rest, "f")) {
                    let Pending { here, more, .. } = &mut group.pending;
                    more.append(here);
                }
                if is_ident(c)
                    && !rest.starts_with(is_ident)
                    && matches!(
                        code.get(..after).map(ident_before),
                        Some("if" | "match" | "while")
                    )
                {
                    group.way_headed = group.way;
                    group.way = Way::End(false);
                }
            }
        }
        if matches!(c, ';' | '{' | '}') {
            statement = after;
            last_let = None;
        } else if c == 't' && !rest.starts_with(is_ident) {
            let sentence = code.get(statement..after).unwrap_or_default();
            if let Some(before) = sentence.strip_suffix("let")
                && !before.ends_with(is_ident)
            {
                last_let = Some(statement.saturating_add(before.len()));
            }
        }
    }
    found
        .into_iter()
        .filter(|(_, pattern)| !pattern)
        .map(|(literal, _)| literal)
        .collect()
}

/// Whether a literal just read in `group`, with `outer` around it, is in a class.
fn in_class(group: &Group<'_>, outer: &[Group<'_>]) -> bool {
    let mut headed = false;
    // Which element of the innermost tuple it is.
    let mut element = None;
    for group in std::iter::once(group).chain(outer.iter().rev()) {
        match if headed { group.way_headed } else { group.way } {
            Way::Out => {}
            Way::Field(class) | Way::End(class) => return class,
            Way::Binding(pattern) => {
                return match (pattern.strip_prefix('('), element) {
                    (Some(tuple), Some(at)) => tuple
                        .trim_end_matches(')')
                        .split(',')
                        .nth(at)
                        .is_some_and(names_class),
                    (None, Some(_)) => false,
                    _ => names_class(pattern),
                };
            }
        }
        match group.opening {
            Opening::Source => return false,
            Opening::Block(false) => return false,
            Opening::Block(true) => headed = true,
            Opening::Call {
                name,
                params,
                round,
            } => {
                if round && name.is_empty() && element.is_none() {
                    element = Some(group.commas);
                }
                if let Some(params) = params {
                    return params.get(group.commas).copied().unwrap_or(false);
                }
                if names_class(name) {
                    return true;
                }
                headed = false;
            }
        }
    }
    false
}

/// The parameters of the source's own `fn` a bracket `open` after `head`, which ends with
/// `name`, calls.
fn params<'a>(head: &str, name: &str, open: char, helpers: &'a Helpers) -> Option<&'a [bool]> {
    if open != '(' || name.is_empty() || head.ends_with('!') {
        return None;
    }
    let method = head
        .strip_suffix(name)
        .is_some_and(|head| head.trim_end().ends_with('.'));
    let params = if method {
        helpers.get(&format!(".{name}"))
    } else {
        helpers.get(name)
    };
    params.map(Vec::as_slice)
}

/// Whether the `let` at `at` in the statement from `start` is a condition's: `if let`,
/// `while let`, `&& let`.
fn is_condition(code: &str, start: usize, at: usize) -> bool {
    let before = code.get(start..at).unwrap_or_default().trim_end();
    before.ends_with("&&") || matches!(ident_before(before), "if" | "while")
}

/// The pattern `statement`, up to its `=`, binds: a `let`'s, `const`'s or `static`'s.
fn binding(statement: &str) -> Option<&str> {
    let statement = statement
        .trim_start()
        .trim_start_matches("pub(crate)")
        .trim_start_matches("pub")
        .trim_start();
    let pattern = ["let", "const", "static"]
        .iter()
        .find_map(|word| statement.strip_prefix(word))
        .filter(|rest| rest.starts_with([' ', '(']))?;
    let pattern = pattern.split(':').next().unwrap_or(pattern).trim();
    Some(pattern.strip_prefix("mut ").unwrap_or(pattern))
}

/// Whether `text` starts with the rest of a word, `end`.
fn is_word(text: &str, end: &str) -> bool {
    text.strip_prefix(end)
        .is_some_and(|after| !after.starts_with(is_ident))
}
