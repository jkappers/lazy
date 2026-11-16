//! Colors for code in a page (D55, task 8.2): a small scanner that finds comments, strings, numbers,
//! and keywords for the languages a page's code blocks offer, and marks added and removed lines of a
//! diff. It is a reader for color, not a parser: a wrong guess colors a word wrongly and nothing
//! else, and text it does not understand comes back plain.
//!
//! Pure, and over the code as bytes of valid UTF-8, so every range it returns is on a character
//! boundary and the ranges never overlap.

use std::ops::Range;

/// What a stretch of code is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Keyword,
    String,
    Comment,
    Number,
    /// A line a diff adds.
    Added,
    /// A line a diff removes.
    Removed,
    /// A diff's `@@` line, or an XML tag.
    Marker,
}

/// The languages a code block can name, and the names they go by.
const LANGUAGES: &[(&[&str], Rules)] = &[
    (&["rust", "rs"], Rules::C_LIKE_RUST),
    (&["js", "javascript", "jsx", "mjs"], Rules::C_LIKE_JS),
    (&["ts", "typescript", "tsx"], Rules::C_LIKE_TS),
    (&["go", "golang"], Rules::C_LIKE_GO),
    (&["php"], Rules::C_LIKE_PHP),
    (&["css", "scss"], Rules::CSS),
    (&["python", "py"], Rules::PYTHON),
    (&["bash", "sh", "shell", "zsh"], Rules::SHELL),
    (&["yaml", "yml"], Rules::YAML),
    (&["sql"], Rules::SQL),
    (&["json"], Rules::JSON),
];

#[derive(Clone, Copy)]
struct Rules {
    line_comment: Option<&'static str>,
    block_comment: Option<(&'static str, &'static str)>,
    quotes: &'static [char],
    keywords: &'static [&'static str],
    ignore_case: bool,
}

impl Rules {
    const C_LIKE_RUST: Self = Self {
        line_comment: Some("//"),
        block_comment: Some(("/*", "*/")),
        quotes: &['"'],
        keywords: &[
            "as", "async", "await", "break", "const", "continue", "crate", "else", "enum", "false",
            "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
            "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
            "unsafe", "use", "where", "while",
        ],
        ignore_case: false,
    };
    const C_LIKE_JS: Self = Self {
        line_comment: Some("//"),
        block_comment: Some(("/*", "*/")),
        quotes: &['"', '\'', '`'],
        keywords: &[
            "async",
            "await",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "continue",
            "default",
            "else",
            "export",
            "extends",
            "false",
            "finally",
            "for",
            "function",
            "if",
            "import",
            "in",
            "let",
            "new",
            "null",
            "of",
            "return",
            "static",
            "super",
            "switch",
            "this",
            "throw",
            "true",
            "try",
            "typeof",
            "undefined",
            "var",
            "while",
            "yield",
        ],
        ignore_case: false,
    };
    const C_LIKE_TS: Self = Self {
        keywords: &[
            "abstract",
            "any",
            "as",
            "async",
            "await",
            "boolean",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "continue",
            "default",
            "else",
            "enum",
            "export",
            "extends",
            "false",
            "finally",
            "for",
            "function",
            "if",
            "implements",
            "import",
            "in",
            "interface",
            "let",
            "namespace",
            "new",
            "null",
            "number",
            "of",
            "private",
            "protected",
            "public",
            "readonly",
            "return",
            "static",
            "string",
            "super",
            "switch",
            "this",
            "throw",
            "true",
            "try",
            "type",
            "typeof",
            "undefined",
            "var",
            "void",
            "while",
            "yield",
        ],
        ..Self::C_LIKE_JS
    };
    const C_LIKE_GO: Self = Self {
        line_comment: Some("//"),
        block_comment: Some(("/*", "*/")),
        quotes: &['"', '`'],
        keywords: &[
            "break",
            "case",
            "chan",
            "const",
            "continue",
            "default",
            "defer",
            "else",
            "false",
            "for",
            "func",
            "go",
            "goto",
            "if",
            "import",
            "interface",
            "map",
            "nil",
            "package",
            "range",
            "return",
            "select",
            "struct",
            "switch",
            "true",
            "type",
            "var",
        ],
        ignore_case: false,
    };
    const C_LIKE_PHP: Self = Self {
        line_comment: Some("//"),
        block_comment: Some(("/*", "*/")),
        quotes: &['"', '\''],
        keywords: &[
            "abstract",
            "array",
            "as",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "continue",
            "default",
            "do",
            "echo",
            "else",
            "elseif",
            "extends",
            "false",
            "final",
            "finally",
            "for",
            "foreach",
            "function",
            "if",
            "implements",
            "interface",
            "namespace",
            "new",
            "null",
            "private",
            "protected",
            "public",
            "return",
            "static",
            "switch",
            "throw",
            "true",
            "try",
            "use",
            "while",
        ],
        ignore_case: false,
    };
    const CSS: Self = Self {
        line_comment: None,
        block_comment: Some(("/*", "*/")),
        quotes: &['"', '\''],
        keywords: &["important", "inherit", "initial", "none", "auto"],
        ignore_case: true,
    };
    const PYTHON: Self = Self {
        line_comment: Some("#"),
        block_comment: None,
        quotes: &['"', '\''],
        keywords: &[
            "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
            "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import",
            "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return",
            "True", "try", "while", "with", "yield",
        ],
        ignore_case: false,
    };
    const SHELL: Self = Self {
        line_comment: Some("#"),
        block_comment: None,
        quotes: &['"', '\''],
        keywords: &[
            "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if",
            "in", "local", "return", "select", "then", "until", "while",
        ],
        ignore_case: false,
    };
    const YAML: Self = Self {
        line_comment: Some("#"),
        block_comment: None,
        quotes: &['"', '\''],
        keywords: &["true", "false", "null", "yes", "no"],
        ignore_case: false,
    };
    const SQL: Self = Self {
        line_comment: Some("--"),
        block_comment: Some(("/*", "*/")),
        quotes: &['\'', '"'],
        keywords: &[
            "all", "and", "as", "asc", "between", "by", "case", "create", "delete", "desc",
            "distinct", "drop", "else", "end", "exists", "from", "group", "having", "in", "index",
            "inner", "insert", "into", "is", "join", "left", "like", "limit", "not", "null", "on",
            "or", "order", "outer", "right", "select", "set", "table", "then", "union", "update",
            "values", "when", "where",
        ],
        ignore_case: true,
    };
    const JSON: Self = Self {
        line_comment: None,
        block_comment: None,
        quotes: &['"'],
        keywords: &["true", "false", "null"],
        ignore_case: false,
    };
}

/// Colors `code` written in `language` (a name as it follows the fence: `rust`, `py`, `diff`).
/// Languages it does not know, and none at all, come back with nothing marked.
pub fn highlight(language: Option<&str>, code: &str) -> Vec<(Range<usize>, Token)> {
    let name = language.unwrap_or("").to_ascii_lowercase();
    match name.as_str() {
        "diff" | "patch" => diff(code),
        "xml" | "html" | "svg" => xml(code),
        _ => LANGUAGES
            .iter()
            .find(|(names, _)| names.contains(&name.as_str()))
            .map_or_else(Vec::new, |(_, rules)| scan(code, rules)),
    }
}

fn diff(code: &str) -> Vec<(Range<usize>, Token)> {
    let mut out = Vec::new();
    let mut start = 0;
    for line in code.split_inclusive('\n') {
        let end = start + line.len();
        let body = line.trim_end_matches('\n');
        let token = if body.starts_with("@@") {
            Some(Token::Marker)
        } else if body.starts_with("+++") || body.starts_with("---") {
            Some(Token::Comment)
        } else if body.starts_with('+') {
            Some(Token::Added)
        } else if body.starts_with('-') {
            Some(Token::Removed)
        } else {
            None
        };
        if let Some(token) = token {
            out.push((start..start + body.len(), token));
        }
        start = end;
    }
    out
}

fn xml(code: &str) -> Vec<(Range<usize>, Token)> {
    let mut out = Vec::new();
    let bytes = code.as_bytes();
    let mut at = 0;
    while let Some(open) = code[at..].find('<').map(|n| at + n) {
        if code[open..].starts_with("<!--") {
            let end = code[open..]
                .find("-->")
                .map_or(code.len(), |n| open + n + 3);
            out.push((open..end, Token::Comment));
            at = end;
            continue;
        }
        let Some(close) = code[open..].find('>').map(|n| open + n + 1) else {
            break;
        };
        out.push((open..close, Token::Marker));
        at = close;
        if at >= bytes.len() {
            break;
        }
    }
    out
}

fn scan(code: &str, rules: &Rules) -> Vec<(Range<usize>, Token)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < code.len() {
        let rest = &code[at..];
        let c = rest.chars().next().unwrap_or(' ');
        // Comments.
        if let Some(marker) = rules.line_comment
            && rest.starts_with(marker)
        {
            let end = rest.find('\n').map_or(code.len(), |n| at + n);
            out.push((at..end, Token::Comment));
            at = end;
            continue;
        }
        if let Some((open, close)) = rules.block_comment
            && rest.starts_with(open)
        {
            let end = rest[open.len()..]
                .find(close)
                .map_or(code.len(), |n| at + open.len() + n + close.len());
            out.push((at..end, Token::Comment));
            at = end;
            continue;
        }
        // Strings, with a backslash escaping the next character, ending at the same quote.
        if rules.quotes.contains(&c) {
            let mut end = at + c.len_utf8();
            let mut chars = code[end..].char_indices();
            let mut closed = false;
            while let Some((offset, ch)) = chars.next() {
                if ch == '\\' {
                    chars.next();
                } else if ch == c {
                    end += offset + ch.len_utf8();
                    closed = true;
                    break;
                } else if ch == '\n' && c != '`' {
                    end += offset;
                    closed = true;
                    break;
                }
            }
            if !closed {
                end = code.len();
            }
            out.push((at..end, Token::String));
            at = end;
            continue;
        }
        // Numbers: digits, with a dot, an underscore, hex letters, or an exponent inside.
        if c.is_ascii_digit() {
            let end = rest
                .char_indices()
                .find(|(_, ch)| !(ch.is_ascii_alphanumeric() || *ch == '.' || *ch == '_'))
                .map_or(code.len(), |(n, _)| at + n);
            out.push((at..end, Token::Number));
            at = end;
            continue;
        }
        // Words: a keyword if it is one, and never from the middle of a longer word.
        if c.is_alphabetic() || c == '_' {
            let end = rest
                .char_indices()
                .find(|(_, ch)| !(ch.is_alphanumeric() || *ch == '_'))
                .map_or(code.len(), |(n, _)| at + n);
            let word = &code[at..end];
            let is_keyword = if rules.ignore_case {
                rules
                    .keywords
                    .iter()
                    .any(|keyword| keyword.eq_ignore_ascii_case(word))
            } else {
                rules.keywords.contains(&word)
            };
            if is_keyword {
                out.push((at..end, Token::Keyword));
            }
            at = end;
            continue;
        }
        at += c.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The marked pieces as (text, token).
    fn marks<'a>(language: &str, code: &'a str) -> Vec<(&'a str, Token)> {
        highlight(Some(language), code)
            .into_iter()
            .map(|(range, token)| (&code[range], token))
            .collect()
    }

    #[test]
    fn rust_has_keywords_strings_numbers_and_comments() {
        assert_eq!(
            marks("rust", "let x = 42; // answer\nfn f() { \"hi\" }"),
            [
                ("let", Token::Keyword),
                ("42", Token::Number),
                ("// answer", Token::Comment),
                ("fn", Token::Keyword),
                ("\"hi\"", Token::String),
            ]
        );
    }

    #[test]
    fn a_keyword_inside_a_longer_word_or_a_string_is_not_one() {
        assert_eq!(marks("rust", "letter format"), []);
        assert_eq!(marks("js", "\"if for\""), [("\"if for\"", Token::String)]);
        assert_eq!(marks("py", "# if else\nx"), [("# if else", Token::Comment)]);
        assert_eq!(
            marks("rust", "/* fn */ fn"),
            [("/* fn */", Token::Comment), ("fn", Token::Keyword)]
        );
    }

    #[test]
    fn strings_end_at_their_quote_an_escape_or_a_line() {
        assert_eq!(
            marks("js", r#"'it\'s' + "a\"b""#),
            [("'it\\'s'", Token::String), ("\"a\\\"b\"", Token::String)]
        );
        // An unclosed one ends with its line, not the rest of the code.
        assert_eq!(
            marks("py", "x = 'oops\nif y"),
            [("'oops", Token::String), ("if", Token::Keyword)]
        );
        // A template string may span lines.
        assert_eq!(marks("js", "`a\nb`"), [("`a\nb`", Token::String)]);
    }

    #[test]
    fn languages_go_by_their_names_and_unknown_ones_are_plain() {
        for (name, code) in [
            ("py", "def f(): pass"),
            ("PYTHON", "def f(): pass"),
            ("golang", "func main() {}"),
            ("typescript", "interface A {}"),
            ("sh", "if true; then fi"),
            ("yml", "a: true"),
            ("SQL", "SELECT 1 FROM t"),
            ("json", "{\"a\": null}"),
            ("css", "a { color: red !important }"),
            ("php", "function f() {}"),
        ] {
            assert!(!marks(name, code).is_empty(), "{name}");
        }
        assert_eq!(marks("brainfuck", "+++[->+<]"), []);
        assert_eq!(highlight(None, "fn main() {}"), []);
        assert_eq!(marks("markdown", "# heading"), []);
        // SQL keywords match in any case.
        assert_eq!(
            marks("sql", "select a From t")
                .iter()
                .filter(|(_, t)| *t == Token::Keyword)
                .count(),
            2
        );
    }

    #[test]
    fn a_diff_marks_added_removed_and_hunk_lines() {
        assert_eq!(
            marks("diff", "--- a\n+++ b\n@@ -1 +1 @@\n-old\n+new\n same\n"),
            [
                ("--- a", Token::Comment),
                ("+++ b", Token::Comment),
                ("@@ -1 +1 @@", Token::Marker),
                ("-old", Token::Removed),
                ("+new", Token::Added),
            ]
        );
    }

    #[test]
    fn xml_marks_tags_and_comments() {
        assert_eq!(
            marks("xml", "<a href=\"x\">hi</a><!-- note -->"),
            [
                ("<a href=\"x\">", Token::Marker),
                ("</a>", Token::Marker),
                ("<!-- note -->", Token::Comment),
            ]
        );
    }

    #[test]
    fn ranges_are_ordered_apart_and_on_character_boundaries() {
        let code = "let é = \"ü\"; // ñ\nfn 日本() { 1_000 }";
        for language in ["rust", "js", "py", "sql", "diff", "xml", "yaml"] {
            let found = highlight(Some(language), code);
            let mut last = 0;
            for (range, _) in &found {
                assert!(range.start >= last, "{language}: overlapping ranges");
                assert!(code.is_char_boundary(range.start) && code.is_char_boundary(range.end));
                last = range.end;
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn any_code_scans_without_panicking_and_stays_in_bounds(
            code in "\\PC{0,300}",
            language in "(rust|js|py|go|sql|json|css|diff|xml|sh|yaml|php|ts|none)"
        ) {
            for (range, _) in highlight(Some(&language), &code) {
                proptest::prop_assert!(range.start <= range.end && range.end <= code.len());
                proptest::prop_assert!(code.is_char_boundary(range.start));
                proptest::prop_assert!(code.is_char_boundary(range.end));
            }
        }
    }
}
