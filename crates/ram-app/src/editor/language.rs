//! What the editor knows about a language, and the scanner that colours it.
//!
//! A language is plain data. To add one, write a `static` [`Language`] and hand
//! it to the editor; add it to [`LANGUAGES`] to have it found by file name.

use std::ops::Range;
use std::path::Path;

use eframe::egui::Color32;

use crate::theme::Palette;

/// A kind of string.
#[derive(Clone, Copy, Debug)]
pub struct Quote {
    pub open: &'static str,
    pub close: &'static str,
    /// A backslash takes the next character with it.
    pub escapes: bool,
    pub multiline: bool,
}

const fn quote(open: &'static str, close: &'static str) -> Quote {
    Quote {
        open,
        close,
        escapes: true,
        multiline: false,
    }
}

const fn long(open: &'static str, close: &'static str, escapes: bool) -> Quote {
    Quote {
        open,
        close,
        escapes,
        multiline: true,
    }
}

#[derive(Debug)]
pub struct Language {
    pub name: &'static str,
    pub extensions: &'static [&'static str],
    /// Also what Ctrl+/ puts before a line.
    pub line_comment: Option<&'static str>,
    pub block_comment: Option<(&'static str, &'static str)>,
    pub keywords: &'static [&'static str],
    pub constants: &'static [&'static str],
    /// The first that fits wins, so longer ones come first.
    pub quotes: &'static [Quote],
    /// A word or string before this is a key, as in `key = value`.
    pub key: Option<char>,
    /// A line that starts with this is a heading.
    pub heading: Option<char>,
    /// Characters of a word besides letters, digits and `_`.
    pub word: &'static str,
    /// Capitalised words are types, and words before `(` are functions.
    pub code: bool,
    /// `'a` is a lifetime and `'a'` a character.
    pub lifetimes: bool,
    /// Enter after one of these starts a deeper line. Brackets always do.
    pub deeper: &'static str,
}

/// The start of every definition below.
const BASE: Language = Language {
    name: "Plain text",
    extensions: &["txt", "log"],
    line_comment: None,
    block_comment: None,
    keywords: &[],
    constants: &[],
    quotes: &[],
    key: None,
    heading: None,
    word: "",
    code: false,
    lifetimes: false,
    deeper: "",
};

pub static PLAIN: Language = BASE;

pub static RUST: Language = Language {
    name: "Rust",
    extensions: &["rs"],
    line_comment: Some("//"),
    block_comment: Some(("/*", "*/")),
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
        "pub", "ref", "return", "self", "static", "struct", "super", "trait", "type", "unsafe",
        "use", "where", "while",
    ],
    constants: &["true", "false", "Some", "None", "Ok", "Err", "Self"],
    quotes: &[
        long("r##\"", "\"##", false),
        long("r#\"", "\"#", false),
        long("r\"", "\"", false),
        long("b\"", "\"", true),
        long("\"", "\"", true),
    ],
    code: true,
    lifetimes: true,
    ..BASE
};

pub static TOML: Language = Language {
    name: "TOML",
    extensions: &["toml", "ini", "cfg", "lock"],
    line_comment: Some("#"),
    constants: &["true", "false", "inf", "nan"],
    quotes: &[
        long("\"\"\"", "\"\"\"", true),
        long("\'\'\'", "\'\'\'", false),
        quote("\"", "\""),
        Quote {
            escapes: false,
            ..quote("'", "'")
        },
    ],
    key: Some('='),
    heading: Some('['),
    word: "-.",
    ..BASE
};

pub static JSON: Language = Language {
    name: "JSON",
    extensions: &["json", "jsonc"],
    constants: &["true", "false", "null"],
    quotes: &[quote("\"", "\"")],
    key: Some(':'),
    ..BASE
};

pub static YAML: Language = Language {
    name: "YAML",
    extensions: &["yml", "yaml"],
    line_comment: Some("#"),
    constants: &["true", "false", "null", "yes", "no"],
    quotes: &[quote("\"", "\""), quote("'", "'")],
    key: Some(':'),
    word: "-.",
    deeper: ":",
    ..BASE
};

pub static LUAU: Language = Language {
    name: "Luau",
    extensions: &["lua", "luau"],
    line_comment: Some("--"),
    block_comment: Some(("--[[", "]]")),
    keywords: &[
        "and", "break", "continue", "do", "else", "elseif", "end", "export", "for", "function",
        "if", "in", "local", "not", "or", "repeat", "return", "then", "type", "until", "while",
    ],
    constants: &["true", "false", "nil", "self"],
    quotes: &[
        long("[[", "]]", false),
        quote("\"", "\""),
        quote("'", "'"),
        long("`", "`", true),
    ],
    code: true,
    ..BASE
};

pub static PYTHON: Language = Language {
    name: "Python",
    extensions: &["py", "pyi"],
    line_comment: Some("#"),
    keywords: &[
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
        "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is",
        "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with",
        "yield",
    ],
    constants: &["True", "False", "None", "self"],
    quotes: &[
        long("\"\"\"", "\"\"\"", true),
        long("\'\'\'", "\'\'\'", true),
        quote("\"", "\""),
        quote("'", "'"),
    ],
    code: true,
    deeper: ":",
    ..BASE
};

pub static JAVASCRIPT: Language = Language {
    name: "JavaScript",
    extensions: &["js", "mjs", "jsx", "ts", "tsx"],
    line_comment: Some("//"),
    block_comment: Some(("/*", "*/")),
    keywords: &[
        "as",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "finally",
        "for",
        "from",
        "function",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "new",
        "of",
        "return",
        "static",
        "super",
        "switch",
        "throw",
        "try",
        "type",
        "typeof",
        "var",
        "void",
        "while",
        "yield",
    ],
    constants: &["true", "false", "null", "undefined", "this", "NaN"],
    quotes: &[quote("\"", "\""), quote("'", "'"), long("`", "`", true)],
    word: "$",
    code: true,
    ..BASE
};

pub static C: Language = Language {
    name: "C/C++",
    extensions: &["c", "h", "cpp", "hpp", "cc", "cs", "java"],
    line_comment: Some("//"),
    block_comment: Some(("/*", "*/")),
    keywords: &[
        "auto",
        "bool",
        "break",
        "case",
        "catch",
        "char",
        "class",
        "const",
        "constexpr",
        "continue",
        "default",
        "delete",
        "do",
        "double",
        "else",
        "enum",
        "extern",
        "float",
        "for",
        "goto",
        "if",
        "inline",
        "int",
        "long",
        "namespace",
        "new",
        "operator",
        "private",
        "protected",
        "public",
        "return",
        "short",
        "signed",
        "sizeof",
        "static",
        "struct",
        "switch",
        "template",
        "throw",
        "try",
        "typedef",
        "typename",
        "union",
        "unsigned",
        "using",
        "virtual",
        "void",
        "volatile",
        "while",
    ],
    constants: &["true", "false", "nullptr", "NULL", "null", "this"],
    quotes: &[quote("\"", "\""), quote("'", "'")],
    code: true,
    ..BASE
};

pub static MARKDOWN: Language = Language {
    name: "Markdown",
    extensions: &["md", "markdown"],
    quotes: &[long("```", "```", false), quote("`", "`")],
    heading: Some('#'),
    ..BASE
};

pub static LANGUAGES: [&Language; 10] = [
    &PLAIN,
    &RUST,
    &TOML,
    &JSON,
    &YAML,
    &LUAU,
    &PYTHON,
    &JAVASCRIPT,
    &C,
    &MARKDOWN,
];

impl Language {
    /// By the ending of the file name. [`PLAIN`] when nothing fits.
    pub fn of(path: &Path) -> &'static Self {
        let ending = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let fits = |l: &&&Self| l.extensions.iter().any(|e| e.eq_ignore_ascii_case(ending));
        LANGUAGES.iter().find(fits).copied().unwrap_or(&PLAIN)
    }

    /// Whether typing `c` starts a string.
    pub(super) fn quotes_with(&self, c: char) -> bool {
        let mut simple = self.quotes.iter().filter(|q| q.open == q.close);
        simple.any(|q| q.open.chars().eq([c]))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Comment,
    Keyword,
    Text,
    Number,
    Constant,
    Type,
    Function,
    Key,
    Heading,
    /// How many brackets are open around it. A pair has the same number.
    Bracket(u16),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Span {
    pub range: Range<usize>,
    pub kind: Kind,
}

/// Everything that is not plain, in order.
pub(super) fn scan(text: &str, language: &Language) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut depth = 0u16;
    let mut at = 0;
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || language.word.contains(c);
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let line_start = at == 0 || text.as_bytes()[at - 1] == b'\n';
        let line = || rest.find('\n').unwrap_or(rest.len());
        let (length, kind) = if line_start && language.heading == Some(c) {
            (line(), Some(Kind::Heading))
        } else if let Some((open, close)) = language.block_comment
            && rest.starts_with(open)
        {
            let inside = rest[open.len()..].find(close);
            let length = inside.map_or(rest.len(), |n| open.len() + n + close.len());
            (length, Some(Kind::Comment))
        } else if language.line_comment.is_some_and(|s| rest.starts_with(s)) {
            (line(), Some(Kind::Comment))
        } else if let Some(quote) = language.quotes.iter().find(|q| rest.starts_with(q.open)) {
            let length = quoted(rest, quote);
            let kind = if before_key(&rest[length..], language) {
                Kind::Key
            } else {
                Kind::Text
            };
            (length, Some(kind))
        } else if language.lifetimes && c == '\'' {
            lifetime(rest)
        } else if c.is_ascii_digit() {
            (number(rest), Some(Kind::Number))
        } else if c.is_alphabetic() || c == '_' {
            let length = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            (length, word(&rest[..length], &rest[length..], language))
        } else if "([{".contains(c) {
            depth = depth.saturating_add(1);
            (1, Some(Kind::Bracket(depth)))
        } else if ")]}".contains(c) {
            let kind = Kind::Bracket(depth);
            depth = depth.saturating_sub(1);
            (1, Some(kind))
        } else {
            (c.len_utf8(), None)
        };
        if let Some(kind) = kind {
            let range = at..at + length;
            spans.push(Span { range, kind });
        }
        at += length;
    }
    spans
}

fn quoted(rest: &str, quote: &Quote) -> usize {
    let mut at = quote.open.len();
    while let Some(c) = rest[at..].chars().next() {
        if rest[at..].starts_with(quote.close) {
            return at + quote.close.len();
        }
        if c == '\n' && !quote.multiline {
            return at;
        }
        at += c.len_utf8();
        if c == '\\' && quote.escapes {
            let next = rest[at..].chars().next().filter(|c| *c != '\n');
            at += next.map_or(0, char::len_utf8);
        }
    }
    at
}

fn lifetime(rest: &str) -> (usize, Option<Kind>) {
    let mut inside = rest[1..].chars();
    let first = inside.next();
    let second = inside.next();
    if first == Some('\\') || (first.is_some() && second == Some('\'')) {
        return (quoted(rest, &quote("'", "'")), Some(Kind::Text));
    }
    let name = rest[1..].find(|c: char| !c.is_alphanumeric() && c != '_');
    (name.map_or(rest.len(), |n| n + 1), Some(Kind::Constant))
}

fn number(rest: &str) -> usize {
    let mut chars = rest.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let point = c == '.' && chars.peek().is_some_and(|(_, next)| next.is_ascii_digit());
        if !(c.is_ascii_alphanumeric() || c == '_' || point) {
            return at;
        }
    }
    rest.len()
}

fn before_key(after: &str, language: &Language) -> bool {
    let after = after.trim_start_matches([' ', '\t']);
    language.key.is_some_and(|key| after.starts_with(key))
}

fn word(word: &str, after: &str, language: &Language) -> Option<Kind> {
    if before_key(after, language) {
        Some(Kind::Key)
    } else if language.keywords.contains(&word) {
        Some(Kind::Keyword)
    } else if language.constants.contains(&word) {
        Some(Kind::Constant)
    } else if !language.code {
        None
    } else if after.starts_with('(') || (after.starts_with('!') && !after.starts_with("!=")) {
        Some(Kind::Function)
    } else if word.starts_with(char::is_uppercase) {
        Some(Kind::Type)
    } else {
        None
    }
}

/// Where the partner of the bracket next to `at` is, and the bracket itself.
pub(super) fn bracket_pair(text: &str, spans: &[Span], at: usize) -> Option<[usize; 2]> {
    let next = spans.partition_point(|s| s.range.start < at);
    let bracket = |i: usize| match spans.get(i)?.kind {
        Kind::Bracket(depth) => Some((i, depth)),
        _ => None,
    };
    let touches = |i: usize| spans[i].range.contains(&at) || spans[i].range.end == at;
    let after = bracket(next).filter(|(i, _)| touches(*i));
    let (here, depth) = after.or_else(|| {
        let before = next.checked_sub(1)?;
        bracket(before).filter(|(i, _)| touches(*i))
    })?;
    let same = |s: &&Span| s.kind == Kind::Bracket(depth);
    let first = &text[spans[here].range.clone()];
    let opens = "([{".contains(first);
    let other = if opens {
        spans[here + 1..].iter().find(same)?
    } else {
        spans[..here].iter().rev().find(same)?
    };
    let second = &text[other.range.clone()];
    let pair = if opens {
        [first, second]
    } else {
        [second, first]
    };
    let fits = [["(", ")"], ["[", "]"], ["{", "}"]].contains(&pair);
    fits.then_some([spans[here].range.start, other.range.start])
}

const fn rgb(c: u32) -> Color32 {
    let [_, r, g, b] = c.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

pub(super) fn colour(kind: Kind, p: &Palette) -> Color32 {
    let (dark, light) = match kind {
        Kind::Comment => (0x8b_8d95, 0x6a_6e75),
        Kind::Keyword => (0xc4_a7e7, 0x7a_3ea8),
        Kind::Text => (0xa6_d189, 0x1c_7a3e),
        Kind::Number | Kind::Constant => (0xf0_b27a, 0xa3_4700),
        Kind::Type => (0x7f_c8d8, 0x0b_6e80),
        Kind::Function | Kind::Key => (0x8a_b8f5, 0x1f_5fbf),
        Kind::Heading => (0xf5_b14c, 0x8f_5200),
        Kind::Bracket(depth) => match depth % 3 {
            1 => (0xe5_c07b, 0x8a_6100),
            2 => (0xc4_a7e7, 0x7a_3ea8),
            _ => (0x7f_c8d8, 0x0b_6e80),
        },
    };
    rgb(if p.dark { dark } else { light })
}
