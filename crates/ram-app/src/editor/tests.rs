use super::change::*;
use super::language::{self, *};

/// `|` is the cursor; `<` and `>` are the ends of the selection.
fn read(marked: &str) -> (String, Selection) {
    let find = |c| marked.find(c);
    let text = marked.replace(['|', '<', '>'], "");
    let selection = match (find('<'), find('>')) {
        (Some(from), Some(to)) => Selection {
            anchor: from,
            head: to - 1,
        },
        _ => Selection::at(find('|').unwrap()),
    };
    (text, selection)
}

fn check(from: &str, to: &str, change: impl FnOnce(&mut String, &mut Selection)) {
    let (mut text, mut selection) = read(from);
    change(&mut text, &mut selection);
    assert_eq!((text, selection), read(to), "{from:?}");
}

#[test]
fn brackets_and_quotes_close_themselves() {
    let typed = |from, new, to| check(from, to, |t, s| type_text(t, s, new, &RUST));
    typed("f|", "(", "f(|)");
    typed("f(|)", ")", "f()|");
    typed("|abc", "(", "(|abc");
    typed("a |", "\"", "a \"|\"");
    typed("it|", "\"", "it\"|");
    typed("a <bc> d", "[", "a [<bc>] d");
    typed("<bc>", "x", "x|");
    typed("|", "é", "é|");
    check("f(|)", "f|", |t, s| assert!(backspace(t, s, "    ", &RUST)));
    check("ab|", "ab|", |t, s| {
        assert!(!backspace(t, s, "    ", &RUST))
    });
    check("      |x", "    |x", |t, s| {
        assert!(backspace(t, s, "    ", &RUST));
    });
}

#[test]
fn a_new_line_keeps_the_depth() {
    let enter = |from, to| check(from, to, |t, s| new_line(t, s, "    ", &RUST));
    enter("  a|b", "  a\n  |b");
    enter("fn a() {|}", "fn a() {\n    |\n}");
    enter("  [|", "  [\n      |");
    check("key:|", "key:\n  |", |t, s| new_line(t, s, "  ", &YAML));
}

#[test]
fn lines_are_indented_commented_and_moved() {
    check("a<b\n\nc>d", "    a<b\n\n    c>d", |t, s| {
        indent(t, s, "    ")
    });
    check("    a<b\n  c>d", "a<b\nc>d", |t, s| outdent(t, s, "    "));
    // The cursor of a short line stays on it.
    check("x\n|  c", "x\n|c", |t, s| outdent(t, s, "    "));
    check("  a|\n    b", "  // a|\n    b", |t, s| {
        toggle_comment(t, s, "//");
    });
    check("  <a\n    b>", "  // <a\n  //   b>", |t, s| {
        toggle_comment(t, s, "//");
    });
    check("  // <a\n  //   b>", "  <a\n    b>", |t, s| {
        toggle_comment(t, s, "//");
    });
    check("a\nb|\nc", "b|\na\nc", |t, s| move_lines(t, s, false));
    check("a\nb|\nc", "a\nc\nb|", |t, s| move_lines(t, s, true));
    check("a|\nb", "a|\nb", |t, s| move_lines(t, s, false));
    check("a|\nb", "a\na|\nb", |t, s| copy_lines(t, s, true));
    check("a\nb|\nc", "a\n|c", |t, s| {
        assert_eq!(cut_lines(t, s), "b\n");
    });
    check("a\nb|", "|a", |t, s| {
        assert_eq!(cut_lines(t, s), "b\n");
    });
}

#[test]
fn text_is_found() {
    assert_eq!(find("Aa aA", "aa", false), [0..2, 3..5]);
    assert_eq!(find("Aa aA", "aA", true), vec![3..5; 1]);
    assert_eq!(find("éÉé", "é", false), [0..2, 4..6]);
    assert!(find("abc", "", false).is_empty());
}

fn kinds(text: &str, language: &Language) -> Vec<(String, Kind)> {
    let spans = scan(text, language);
    let words = spans.iter().map(|s| text[s.range.clone()].to_owned());
    words.zip(spans.iter().map(|s| s.kind)).collect()
}

fn has(text: &str, language: &Language, word: &str, kind: Kind) {
    let found = kinds(text, language);
    assert!(
        found.contains(&(word.to_owned(), kind)),
        "{word}: {found:?}"
    );
}

#[test]
fn words_get_their_colours() {
    let rust = "fn go<'a>(x: &'a Str) { let c = '\\n'; call(1.5e3, r#\"a\"b\"#); } // end\n1..2";
    has(rust, &RUST, "fn", Kind::Keyword);
    has(rust, &RUST, "'a", Kind::Constant);
    has(rust, &RUST, "'\\n'", Kind::Text);
    has(rust, &RUST, "call", Kind::Function);
    has(rust, &RUST, "1.5e3", Kind::Number);
    has(rust, &RUST, "r#\"a\"b\"#", Kind::Text);
    has(rust, &RUST, "// end", Kind::Comment);
    has(rust, &RUST, "2", Kind::Number);
    has("[a.b]\nkey-x = \"v\" # c", &TOML, "[a.b]", Kind::Heading);
    has("[a.b]\nkey-x = \"v\" # c", &TOML, "key-x", Kind::Key);
    has("{\"a\": \"b\"}", &JSON, "\"a\"", Kind::Key);
    has("{\"a\": \"b\"}", &JSON, "\"b\"", Kind::Text);
    has("--[[ a\nb ]] local x", &LUAU, "--[[ a\nb ]]", Kind::Comment);
}

#[test]
fn no_text_breaks_the_scanner() {
    let pieces = [
        "\"", "'", "\\", "é", "/*", "r#\"", "[[", "\n", "(", "]", "1.", "```", "日本",
    ];
    let mut seed = 7_usize;
    for _ in 0..4000 {
        let mut text = String::new();
        for _ in 0..12 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
            text.push_str(pieces[(seed >> 8) % pieces.len()]);
        }
        for language in language::LANGUAGES {
            let mut end = 0;
            for span in scan(&text, language) {
                assert!(span.range.start >= end && !text[span.range.clone()].is_empty());
                end = span.range.end;
            }
        }
    }
}

#[test]
fn brackets_find_their_partner() {
    let text = "a(b[c]\")\")";
    let spans = scan(text, &RUST);
    assert_eq!(bracket_pair(text, &spans, 1), Some([1, 9]));
    assert_eq!(bracket_pair(text, &spans, 10), Some([9, 1]));
    assert_eq!(bracket_pair(text, &spans, 5), Some([5, 3]));
    assert_eq!(bracket_pair("(]", &scan("(]", &RUST), 0), None);
    assert_eq!(bracket_pair(text, &spans, 0), None);
}
