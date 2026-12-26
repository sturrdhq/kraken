//! Characters in code that nobody can see, or that look like a normal space. They come with code that is
//! copied from a web page or a chat.

use std::collections::HashSet;

use super::lex_with_recovery;
use crate::lint;
use crate::parser;
use crate::span::{Diagnostic, Span};
use crate::token::{Token, TokenKind};

/// The codes of the errors about them. Only a direction mark is a mistake in a comment or a text too.
const IN_CODE: &str = "invisible-character";
const IN_COMMENT: &str = "direction-mark-in-comment";
const IN_TEXT: &str = "direction-mark-in-text";

/// What belongs there instead.
#[derive(Clone, Copy, PartialEq)]
enum Instead {
    Space,
    LineBreak,
    Nothing,
}

/// What such a character is called, and what belongs there instead.
fn known(c: char) -> Option<(&'static str, Instead)> {
    use Instead::*;
    Some(match c {
        '\u{B}' => ("a vertical tab", Space),
        '\u{C}' => ("a form feed", Space),
        '\u{A0}' => ("a no-break space", Space),
        '\u{1680}' => ("an Ogham space mark", Space),
        '\u{2000}' => ("an en quad", Space),
        '\u{2001}' => ("an em quad", Space),
        '\u{2002}' => ("an en space", Space),
        '\u{2003}' => ("an em space", Space),
        '\u{2004}' => ("a three-per-em space", Space),
        '\u{2005}' => ("a four-per-em space", Space),
        '\u{2006}' => ("a six-per-em space", Space),
        '\u{2007}' => ("a figure space", Space),
        '\u{2008}' => ("a punctuation space", Space),
        '\u{2009}' => ("a thin space", Space),
        '\u{200A}' => ("a hair space", Space),
        '\u{202F}' => ("a narrow no-break space", Space),
        '\u{205F}' => ("a mathematical space", Space),
        '\u{2800}' => ("a braille blank", Space),
        '\u{3000}' => ("an ideographic space", Space),
        '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' => ("a Hangul filler", Space),
        '\u{85}' => ("a next line character", LineBreak),
        '\u{2028}' => ("a line separator", LineBreak),
        '\u{2029}' => ("a paragraph separator", LineBreak),
        '\u{AD}' => ("a soft hyphen", Nothing),
        '\u{200B}' => ("a zero-width space", Nothing),
        '\u{200C}' => ("a zero-width non-joiner", Nothing),
        '\u{200D}' => ("a zero-width joiner", Nothing),
        '\u{2060}' => ("a word joiner", Nothing),
        '\u{FEFF}' => ("a byte order mark", Nothing),
        '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => {
            ("a text direction mark", Nothing)
        }
        '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}' | '\u{180B}'..='\u{180D}' | '\u{180F}' => {
            ("a variation selector", Nothing)
        }
        '\u{34F}' => ("a combining grapheme joiner", Nothing),
        '\u{1D173}'..='\u{1D17A}' => ("a musical format character", Nothing),
        '\u{180E}' | '\u{2061}'..='\u{2065}' | '\u{206A}'..='\u{206F}' | '\u{FFF9}'..='\u{FFFB}' => {
            ("a format character", Nothing)
        }
        '\u{E0000}'..='\u{E007F}' => ("a tag character", Nothing),
        _ if c.is_control() => ("a control character", Nothing),
        _ => return None,
    })
}

/// The error for the character `c` at `start`. If the same one follows, with only spaces between them, they
/// are one mistake.
pub fn diagnose(src: &str, start: usize, c: char) -> Option<Diagnostic> {
    let (name, instead) = known(c)?;
    let mut end = start + c.len_utf8();
    let mut is_one = true;
    while let Some(rest) = src[end..].trim_start_matches([' ', '\t']).strip_prefix(c) {
        end = src.len() - rest.len();
        is_one = false;
    }
    let number = format!("(U+{:04X})", u32::from(c));
    let what = match is_one {
        true => format!("this is {name} {number}"),
        false => format!("these are {}s {number}", without_article(name)),
    };
    let (message, help) = match (instead, is_one) {
        (Instead::Space, true) => (format!("{what}, not a normal space"), "replace it with a normal space"),
        (Instead::Space, false) => (format!("{what}, not normal spaces"), "replace them with normal spaces"),
        (Instead::LineBreak, true) => (format!("{what}, not a normal line break"), "start a new line instead"),
        (Instead::LineBreak, false) => (format!("{what}, not normal line breaks"), "start new lines instead"),
        (Instead::Nothing, true) if turns_text(c) => (format!("{what}, {TURNS}"), "delete it"),
        (Instead::Nothing, false) if turns_text(c) => (format!("{what}, {TURNS}"), "delete them"),
        (Instead::Nothing, true) => (format!("{what}, which is invisible"), "delete it"),
        (Instead::Nothing, false) => (format!("{what}, which are invisible"), "delete them"),
    };
    let error = Diagnostic::error(message, Span::new(start, end));
    Some(error.with_code(IN_CODE).with_help(help))
}

/// True for the marks that turn the direction of the text after them. With one of them in a comment, a line of
/// code can look like a comment, or the other way round. Rust refuses the same ones.
fn turns_text(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Adds an error for each mark in a comment or a text that turns the direction of the text after it. The ones
/// in code are in `errors` already.
pub fn find_direction_marks(src: &str, tokens: &[Token], errors: &mut Vec<Diagnostic>) {
    let in_code: Vec<Span> = errors.iter().filter(|e| is_invisible(e)).map(|e| e.span).collect();
    let is_known = |at: usize| {
        let next = in_code.partition_point(|span| span.start <= at);
        next > 0 && at < in_code[next - 1].end
    };
    let before = errors.len();
    // Each of them starts with this byte. Most files have none, and then this costs almost nothing.
    let starts = src.bytes().enumerate().filter(|(_, byte)| *byte == 0xE2);
    let marks = starts.filter_map(|(at, _)| Some((at, src[at..].chars().next().filter(|c| turns_text(*c))?)));
    for (at, c) in marks.filter(|(at, _)| !is_known(*at)) {
        let next = tokens.partition_point(|token| token.span.start <= at);
        let around = next.checked_sub(1).map(|i| &tokens[i]).filter(|token| at < token.span.end);
        let is_text = |kind: &TokenKind| matches!(kind, TokenKind::Str(_) | TokenKind::FText(_) | TokenKind::Char(_));
        let (code, help) = match around {
            Some(token) if is_text(&token.kind) => (IN_TEXT, format!("write `{}` instead, or delete it", escape(c))),
            _ => (IN_COMMENT, "delete it".to_string()),
        };
        let message = format!("this is a text direction mark (U+{:04X}), {TURNS}", u32::from(c));
        errors.push(Diagnostic::error(message, Span::new(at, at + c.len_utf8())).with_code(code).with_help(help));
    }
    if errors.len() > before {
        errors.sort_by_key(|error| error.span.start);
    }
}

const TURNS: &str = "which can make code look different from what it does";

/// How a character is written in a text, so that everybody can see it.
fn escape(c: char) -> String {
    format!("\\u{{{:X}}}", u32::from(c))
}

fn without_article(name: &str) -> &str {
    name.split_once(' ').map_or(name, |(_, name)| name)
}

/// The changes that put right what `error` is about, with a title for them.
pub fn made_visible(src: &str, error: &Diagnostic) -> Option<(String, Vec<(Span, String)>)> {
    let text = src.get(error.span.start..error.span.end)?;
    let first = text.chars().next().filter(|_| is_invisible(error))?;
    if error.code == Some(IN_TEXT) {
        let new = escape(first);
        return Some((format!("Write the text direction mark as `{new}`"), vec![(error.span, new)]));
    }
    let (name, instead) = known(first)?;
    let new = match instead {
        Instead::Space => " ",
        Instead::LineBreak => "\n",
        Instead::Nothing => "",
    };
    let places = text.match_indices(first).map(|(at, _)| error.span.start + at);
    let edits: Vec<_> = places.map(|at| (Span::new(at, at + first.len_utf8()), new.to_string())).collect();
    let verb = if instead == Instead::Nothing { "Delete" } else { "Replace" };
    let many = if edits.len() == 1 { "" } else { "s" };
    Some((format!("{verb} the {}{many}", without_article(name)), edits))
}

/// The file `src` with all its invisible characters put right, and how many there were. `errors` are the
/// mistakes that the lexer found in it.
///
/// None if there is nothing to do, or if the syntax is still wrong after it. If a quote is missing, a part of
/// a text looks like code, and nothing may change in a text. `"he said "hi" to me"` looks fine to the lexer,
/// but not to the parser.
pub fn put_right(src: &str, errors: &[Diagnostic]) -> Option<(String, usize)> {
    if errors.is_empty() || !errors.iter().all(is_invisible) {
        return None;
    }
    let fixes = errors.iter().filter_map(|error| made_visible(src, error));
    let edits: Vec<_> = fixes.flat_map(|(_, edits)| edits).collect();
    let count = edits.len();
    let new = lint::apply(src, edits);
    let (tokens, errors) = lex_with_recovery(&new);
    let is_right = errors.is_empty() && parser::parse(&tokens).is_ok();
    is_right.then_some((new, count))
}

fn is_invisible(error: &Diagnostic) -> bool {
    matches!(error.code, Some(IN_CODE | IN_COMMENT | IN_TEXT))
}

/// Leaves out what the parser found right behind an invisible character. `us|er` with one at the `|` is two
/// names for the parser, but only one mistake.
pub fn without_cuts(errors: &[Diagnostic], wrong: &mut Vec<Diagnostic>) {
    let cuts: HashSet<usize> = errors.iter().filter(|e| e.code == Some(IN_CODE)).map(|e| e.span.end).collect();
    wrong.retain(|error| !cuts.contains(&error.span.start));
}

/// The mistakes in the syntax of a file that the terminal shows: `errors` of the lexer and `wrong` of the
/// parser. `can_be_put_right` says whether `put_right` gives something for this file.
///
/// Only the first invisible character is shown, with the number of the others. A program that is copied from
/// a web page can have hundreds, and all of them have the same answer.
pub fn to_show(mut errors: Vec<Diagnostic>, mut wrong: Vec<Diagnostic>, can_be_put_right: bool) -> Vec<Diagnostic> {
    // A character that can't be read makes the parser stumble too, and says more by itself. But if only
    // invisible ones are wrong, and it doesn't help to put them right, then there is another mistake.
    if !can_be_put_right && errors.iter().all(is_invisible) {
        without_cuts(&errors, &mut wrong);
        errors.append(&mut wrong);
    }
    let more = errors.iter().filter(|e| is_invisible(e)).count().saturating_sub(1);
    let mut is_first = true;
    errors.retain(|error| !is_invisible(error) || std::mem::take(&mut is_first));
    if more > 0
        && let Some(first) = errors.iter_mut().find(|e| is_invisible(e))
    {
        let places = if more == 1 { "1 more place".to_string() } else { format!("{more} more places") };
        first.notes.push(format!("there are invisible characters in {places} in this file"));
        let help = match can_be_put_right {
            true => "`kraken lint --fix` puts them all right",
            false => "repair the other mistakes in this file first, then `kraken lint --fix` puts all of these right",
        };
        first.help = Some(help.to_string());
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    /// Every error in `src`: the marked text, the message and the help.
    fn errors(src: &str) -> Vec<(&str, String, String)> {
        let found = lex_with_recovery(src).1.into_iter();
        found.map(|e| (&src[e.span.start..e.span.end], e.message, e.help.unwrap_or_default())).collect()
    }

    #[test]
    fn each_one_has_a_name() {
        for (c, message, help) in [
            ("\u{A0}", "this is a no-break space (U+00A0), not a normal space", "replace it with a normal space"),
            ("\u{3000}", "this is an ideographic space (U+3000), not a normal space", "replace it with a normal space"),
            ("\u{2028}", "this is a line separator (U+2028), not a normal line break", "start a new line instead"),
            ("\u{200B}", "this is a zero-width space (U+200B), which is invisible", "delete it"),
            ("\u{FEFF}", "this is a byte order mark (U+FEFF), which is invisible", "delete it"),
            ("\u{200F}", "this is a text direction mark (U+200F), which is invisible", "delete it"),
            ("\0", "this is a control character (U+0000), which is invisible", "delete it"),
            ("\u{E0041}", "this is a tag character (U+E0041), which is invisible", "delete it"),
        ] {
            assert_eq!(errors(&format!("let x{c}= 1")), [(c, message.to_string(), help.to_string())]);
        }
        // Something that can be seen, and text, where all of them are allowed.
        assert_eq!(errors("let é = 1")[0].1, "unexpected character `é`");
        assert_eq!(errors("// a\u{A0}b\u{200B}\nlet x = \"a\u{A0}b\u{200B}\" /* \u{2028} */"), []);
        assert_eq!(errors("let x = '\u{A0}'"), []);
    }

    /// Whatever Unicode calls white space can't be seen, so it has a name here too.
    #[test]
    fn all_white_space_is_known() {
        for c in ('\0'..=char::MAX).filter(|c| c.is_whitespace() || c.is_control()) {
            let is_allowed = matches!(c, ' ' | '\t' | '\n' | '\r');
            assert_eq!(errors(&format!("a{c}b")).len(), usize::from(!is_allowed), "{c:?}");
            assert!(is_allowed || known(c).is_some(), "{c:?}");
        }
    }

    #[test]
    fn many_are_one_mistake() {
        let wide = "\u{A0} \u{A0}\u{A0}";
        let found = errors("fn f() {\n\u{A0} \u{A0}\u{A0} let x = 1\n}");
        let message = "these are no-break spaces (U+00A0), not normal spaces";
        assert_eq!(found, [(wide, message.to_string(), "replace them with normal spaces".to_string())]);
        // Two kinds are two mistakes, and so are two places.
        assert_eq!(errors("a\u{A0}\u{200B}b\u{A0}c").len(), 3);

        let first = lex("const\u{A0}X:\u{A0}int = 1\u{200B}").expect_err("three mistakes");
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].notes, ["there are invisible characters in 2 more places in this file"]);
        assert_eq!(first[0].help.as_deref(), Some("`kraken lint --fix` puts them all right"));
        let only = lex("const\u{A0}X: int = 1").expect_err("one mistake");
        assert_eq!((only[0].notes.len(), only[0].help.as_deref()), (0, Some("replace it with a normal space")));
    }

    /// They could show a program as something else than it is, so they are a mistake everywhere.
    #[test]
    fn direction_marks() {
        let what = "this is a text direction mark (U+202E), which can make code look different from what it does";
        let (delete, write) = ("delete it", "write `\\u{202E}` instead, or delete it");
        for (src, help) in [
            ("const X: int = 1 // a\u{202E}b\n", delete),
            ("/* /* \u{202E} */ */\nconst X: int = 1\n", delete),
            ("const X:\u{202E} int = 1\n", delete),
            ("const X: &str = \"a\u{202E}b\"\n", write),
            ("const X: &str = \"\"\"\n    a\u{202E}b\n    \"\"\"\n", write),
            ("const X: char = '\u{202E}'\n", write),
            ("fn f() -> str { return f\"a\u{202E}{1}\" }\n", write),
            ("fn f() -> str { return f\"a{1 /* \u{202E} */}\" }\n", delete),
        ] {
            assert_eq!(errors(src), [("\u{202E}", what.to_string(), help.to_string())], "{src}");
            let new = if help == delete { "" } else { "\\u{202E}" };
            let fixed = put_right(src, &lex_with_recovery(src).1);
            assert_eq!(fixed, Some((src.replace('\u{202E}', new), 1)));
        }
        // The ones that belong between Arabic or Hebrew words turn nothing.
        assert_eq!(errors("// a\u{200E}b\u{200F}c\u{61C}\nconst X: &str = \"\\u{202E}\u{200F}\"\n"), []);
        let many = "// \u{202A}\nlet\u{A0}x = \"\u{2066}\u{2069}\"\u{202C}\u{202C}\n";
        let places: Vec<&str> = errors(many).iter().map(|(place, ..)| *place).collect();
        assert_eq!(places, ["\u{202A}", "\u{A0}", "\u{2066}", "\u{2069}", "\u{202C}\u{202C}"]);
    }

    /// If a quote is missing or too much, a part of a text looks like code. It has to stay as it is.
    #[test]
    fn only_in_a_file_without_other_mistakes() {
        const LATER: &str = "repair the other mistakes in this file first, then `kraken lint --fix` puts all of these right";
        let fixed = |src: &str| put_right(src, &lex_with_recovery(src).1);
        let right = "const X: int = 1\nconst Y: &str = \"a\u{A0}b\"\n";
        let copied = "const\u{A0}X: int = \u{200B}1\u{2028}const Y: &str = \"a\u{A0}b\"\n";
        assert_eq!(fixed(copied), Some((right.to_string(), 3)));
        assert_eq!(fixed(right), None);
        for (src, others) in [
            ("const A: &str = \"x\nconst B: &str = \"10\u{A0}km\u{A0}far\"\n", 1),
            ("const A: &str = \"\"\"\n    one\nconst B: &str = \"\"\"\n    10\u{A0}km\u{A0}far\n    \"\"\"\n", 2),
            ("const A: &str = “10\u{A0}km\u{A0}far”\n", 2),
            ("const A: &str = '10\u{A0}km\u{A0}far'\n", 1),
            // Only the parser sees these.
            ("const A: &str = \"it is \"10\u{A0}km\u{A0}far\" away\"\n", 1),
            ("const\u{A0}A: int\u{A0}=\n", 1),
        ] {
            assert_eq!(fixed(src), None, "{src}");
            let shown = lex(src).expect_err(src);
            let hidden: Vec<_> = shown.iter().filter(|e| is_invisible(e)).collect();
            assert!(hidden.iter().all(|e| e.help.as_deref() == Some(LATER)), "{shown:?}");
            assert_eq!(shown.len() - hidden.len(), others, "{src}: {shown:?}");
        }
    }
}
