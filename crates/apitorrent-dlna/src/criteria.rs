//! What a player searches for (`SearchCriteria`):
//! `upnp:class derivedfrom "object.item.videoItem" and dc:title contains "alps"`.

use unicode_normalization::UnicodeNormalization as _;
use unicode_normalization::char::is_combining_mark;

/// How deep parentheses may go.
const MAX_DEPTH: usize = 16;
/// Longer than any player writes.
const MAX_LENGTH: usize = 4096;

/// The properties that can be searched, for `GetSearchCapabilities`.
pub const CAPABILITIES: &str = "@id,@parentID,@refID,dc:title,upnp:class";

/// What an object has to be like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Criteria(Expr);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expr {
    Any,
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Is(Property, Relation, Value),
    Exists(Property, bool),
}

/// What a property is compared with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Value {
    /// In lower case.
    lower: String,
    /// As [`plain`] makes it.
    plain: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Property {
    Id,
    Parent,
    Title,
    Class,
    /// One no object here has.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Contains,
    DoesNotContain,
    StartsWith,
    DerivedFrom,
}

/// An object, as far as searching goes.
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    pub id: &'a str,
    pub parent: &'a str,
    pub title: &'a str,
    /// Other titles it is found by.
    pub others: [Option<&'a str>; 2],
    pub class: &'a str,
}

/// A title as people type it: lower-case words with one space between them, without accents and
/// punctuation. `Tom.&.Zoë's_Alps` is `tom and zoes alps`.
pub fn plain(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut gap = false;
    for c in title.nfkd().flat_map(char::to_lowercase) {
        if is_combining_mark(c) || matches!(c, '\'' | '’' | '‘' | '`') {
            continue;
        }
        let and = c == '&';
        if !and && !c.is_alphanumeric() {
            gap = true;
            continue;
        }
        if (gap || and) && !out.is_empty() {
            out.push(' ');
        }
        if and {
            out.push_str("and");
        } else {
            out.push(c);
        }
        gap = and;
    }
    out
}

impl Criteria {
    /// Everything.
    pub fn any() -> Self {
        Self(Expr::Any)
    }

    /// `None` when it isn't in the language.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > MAX_LENGTH {
            return None;
        }
        if text.trim() == "*" {
            return Some(Self::any());
        }
        let tokens = tokens(text)?;
        let mut p = Parser {
            tokens: &tokens,
            depth: 0,
        };
        let expr = p.or()?;
        p.tokens.is_empty().then_some(Self(expr))
    }

    pub fn matches(&self, c: Candidate<'_>) -> bool {
        self.0.matches(c)
    }
}

impl Expr {
    fn matches(&self, c: Candidate<'_>) -> bool {
        match self {
            Self::Any => true,
            Self::And(a, b) => a.matches(c) && b.matches(c),
            Self::Or(a, b) => a.matches(c) || b.matches(c),
            Self::Exists(p, wanted) => p.of(c).is_some() == *wanted,
            Self::Is(p, relation, value) => {
                let Some(has) = p.of(c) else {
                    return false;
                };
                if *p != Property::Title {
                    return relation.holds(has, value);
                }
                let mut titles = std::iter::once(has).chain(c.others.into_iter().flatten());
                match relation {
                    Relation::NotEqual | Relation::DoesNotContain => {
                        titles.all(|t| relation.fits(t, value))
                    }
                    _ => titles.any(|t| relation.fits(t, value)),
                }
            }
        }
    }
}

impl Relation {
    /// For titles: dots, dashes, and accents make no difference.
    fn fits(self, has: &str, value: &Value) -> bool {
        let v = value.plain.as_str();
        if v.is_empty() {
            return self.holds(has, value);
        }
        match self {
            Self::Equal => plain(has) == v,
            Self::NotEqual => plain(has) != v,
            Self::Contains => plain(has).contains(v),
            Self::DoesNotContain => !plain(has).contains(v),
            Self::StartsWith => plain(has).starts_with(v),
            _ => self.holds(has, value),
        }
    }

    /// Compared without case.
    fn holds(self, has: &str, value: &Value) -> bool {
        let (has, value) = (has.to_lowercase(), value.lower.as_str());
        match self {
            Self::Equal => has == value,
            Self::NotEqual => has != value,
            Self::Less => *has < *value,
            Self::LessOrEqual => *has <= *value,
            Self::Greater => *has > *value,
            Self::GreaterOrEqual => *has >= *value,
            Self::Contains => has.contains(value),
            Self::DoesNotContain => !has.contains(value),
            Self::StartsWith => has.starts_with(value),
            Self::DerivedFrom => has
                .strip_prefix(value)
                .is_some_and(|r| r.is_empty() || r.starts_with('.')),
        }
    }
}

impl Property {
    fn named(name: &str) -> Self {
        match name {
            "@id" => Self::Id,
            "@parentID" => Self::Parent,
            "dc:title" => Self::Title,
            "upnp:class" => Self::Class,
            _ => Self::Other,
        }
    }

    fn of(self, c: Candidate<'_>) -> Option<&str> {
        match self {
            Self::Id => Some(c.id),
            Self::Parent => Some(c.parent),
            Self::Title => Some(c.title),
            Self::Class => Some(c.class),
            Self::Other => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Open,
    Close,
    Word(String),
    Text(String),
}

fn is_symbol(c: char) -> bool {
    matches!(c, '=' | '!' | '<' | '>')
}

fn tokens(text: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '(' || c == ')' {
            chars.next();
            out.push(if c == '(' { Token::Open } else { Token::Close });
        } else if c == '"' {
            chars.next();
            let mut value = String::new();
            loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => value.push(chars.next()?),
                    c => value.push(c),
                }
            }
            out.push(Token::Text(value));
        } else {
            // `dc:title="x"` has no spaces.
            let mut word = String::new();
            while let Some(c) = chars.next_if(|&n| {
                !n.is_whitespace() && !matches!(n, '(' | ')' | '"') && is_symbol(n) == is_symbol(c)
            }) {
                word.push(c);
            }
            out.push(Token::Word(word));
        }
    }
    Some(out)
}

struct Parser<'a> {
    tokens: &'a [Token],
    depth: usize,
}

impl<'a> Parser<'a> {
    fn next(&mut self) -> Option<&'a Token> {
        let (first, rest) = self.tokens.split_first()?;
        self.tokens = rest;
        Some(first)
    }

    fn word(&mut self, word: &str) -> bool {
        let found =
            matches!(self.tokens.first(), Some(Token::Word(w)) if w.eq_ignore_ascii_case(word));
        if found {
            self.tokens = &self.tokens[1..];
        }
        found
    }

    fn or(&mut self) -> Option<Expr> {
        let mut left = self.and()?;
        while self.word("or") {
            left = Expr::Or(Box::new(left), Box::new(self.and()?));
        }
        Some(left)
    }

    fn and(&mut self) -> Option<Expr> {
        let mut left = self.one()?;
        while self.word("and") {
            left = Expr::And(Box::new(left), Box::new(self.one()?));
        }
        Some(left)
    }

    fn one(&mut self) -> Option<Expr> {
        let property = match self.next()? {
            Token::Open => {
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    return None;
                }
                let inner = self.or()?;
                self.depth -= 1;
                return matches!(self.next()?, Token::Close).then_some(inner);
            }
            Token::Word(name) => Property::named(name),
            _ => return None,
        };
        let Token::Word(relation) = self.next()? else {
            return None;
        };
        let relation = match relation.to_ascii_lowercase().as_str() {
            "exists" => {
                let (Token::Word(wanted) | Token::Text(wanted)) = self.next()? else {
                    return None;
                };
                let wanted = wanted.to_ascii_lowercase().parse().ok()?;
                return Some(Expr::Exists(property, wanted));
            }
            "=" => Relation::Equal,
            "!=" => Relation::NotEqual,
            "<" => Relation::Less,
            "<=" => Relation::LessOrEqual,
            ">" => Relation::Greater,
            ">=" => Relation::GreaterOrEqual,
            "contains" => Relation::Contains,
            "doesnotcontain" => Relation::DoesNotContain,
            "startswith" => Relation::StartsWith,
            "derivedfrom" => Relation::DerivedFrom,
            _ => return None,
        };
        match self.next()? {
            Token::Text(value) => {
                let value = Value {
                    lower: value.to_lowercase(),
                    plain: plain(value),
                };
                Some(Expr::Is(property, relation, value))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn found(criteria: &str) -> bool {
        Criteria::parse(criteria)
            .unwrap_or_else(|| panic!("{criteria}"))
            .matches(Candidate {
                id: "a.b",
                parent: "a",
                title: "The \"Alps\"",
                others: [Some("Zoë.&.Tom's_S01E02"), None],
                class: "object.item.videoItem",
            })
    }

    #[test]
    fn what_players_ask() {
        for yes in [
            "*",
            r#"upnp:class derivedfrom "object.item.videoItem""#,
            r#"upnp:class derivedfrom "object.item" and @refID exists false"#,
            r#"(upnp:class = "object.item.audioItem" or dc:title contains "alps")"#,
            r#"dc:title="the \"alps\"""#,
            r#"upnp:class derivedFrom "object.item.videoItem" and (dc:title contains "x" or dc:title startsWith "the")"#,
            r#"dc:title doesNotContain "sea""#,
            r#"dc:title contains "zoe and toms s01e02""#,
            r#"dc:title contains "tom's.s01""#,
            r#"dc:title startsWith "zoe""#,
            r#"dc:title contains """#,
        ] {
            assert!(found(yes), "{yes}");
        }
        for no in [
            r#"upnp:class derivedfrom "object.item.video""#,
            r#"upnp:artist contains "alps""#,
            r#"dc:title contains "alps" and dc:title contains "sea""#,
            "upnp:artist exists true",
            r#"dc:title doesNotContain "zoe""#,
            r#"dc:title != "the alps""#,
        ] {
            assert!(!found(no), "{no}");
        }
    }

    #[test]
    fn nonsense_is_refused() {
        let term = r#"dc:title contains "alps""#;
        let deep = format!("{}{term}{}", "(".repeat(50), ")".repeat(50));
        for bad in [
            "",
            "dc:title",
            "dc:title contains",
            "dc:title contains alps",
            r#"dc:title contains "alps"#,
            r#"(dc:title contains "alps""#,
            r#"dc:title contains "alps" or"#,
            r#"dc:title like "alps""#,
            &deep,
            &"x".repeat(10_000),
        ] {
            assert_eq!(Criteria::parse(bad), None, "{bad}");
        }
    }

    proptest! {
        #[test]
        fn never_panics(text in any::<String>()) {
            let _ = Criteria::parse(&text);
        }
    }
}
