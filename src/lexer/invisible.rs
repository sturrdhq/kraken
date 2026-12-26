//! Characters in code that nobody can see, or that look like a normal space. They come with code that is
//! copied from a web page or a chat.

use crate::span::{Diagnostic, Span};

/// The code of the error about them.
pub const INVISIBLE: &str = "invisible-character";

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
        '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}' => ("a variation selector", Nothing),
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
        (Instead::Nothing, true) => (format!("{what}, which is invisible"), "delete it"),
        (Instead::Nothing, false) => (format!("{what}, which are invisible"), "delete them"),
    };
    let error = Diagnostic::error(message, Span::new(start, end));
    Some(error.with_code(INVISIBLE).with_help(help))
}

fn without_article(name: &str) -> &str {
    name.split_once(' ').map_or(name, |(_, name)| name)
}

/// The changes that put right what `error` is about, with a title for them.
pub fn made_visible(src: &str, error: &Diagnostic) -> Option<(String, Vec<(Span, String)>)> {
    let text = src.get(error.span.start..error.span.end)?;
    let first = text.chars().next().filter(|_| error.code == Some(INVISIBLE))?;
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

/// Keeps only the first of these errors, and says how many more there are. A program that is copied from a
/// web page can have hundreds, and all of them have the same answer.
pub fn first_invisible(mut found: Vec<Diagnostic>) -> Vec<Diagnostic> {
    let is_invisible = |error: &Diagnostic| error.code == Some(INVISIBLE);
    let more = found.iter().filter(|e| is_invisible(e)).count().saturating_sub(1);
    let mut is_first = true;
    found.retain(|error| !is_invisible(error) || std::mem::take(&mut is_first));
    if more > 0
        && let Some(first) = found.iter_mut().find(|e| is_invisible(e))
    {
        let places = if more == 1 { "1 more place".to_string() } else { format!("{more} more places") };
        first.notes.push(format!("there are invisible characters in {places} in this file"));
        first.help = Some("`kraken lint --fix` puts them all right".to_string());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::{lex, lex_with_recovery};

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
            ("\u{202E}", "this is a text direction mark (U+202E), which is invisible", "delete it"),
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

        let first = lex("a\u{A0}b\u{A0}c\u{200B}d @").expect_err("four mistakes");
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].notes, ["there are invisible characters in 2 more places in this file"]);
        assert_eq!(first[0].help.as_deref(), Some("`kraken lint --fix` puts them all right"));
        assert_eq!(first[1].message, "unexpected character `@`");
        let only = lex("a\u{A0}b").expect_err("one mistake");
        assert_eq!((only[0].notes.len(), only[0].help.as_deref()), (0, Some("replace it with a normal space")));
    }
}
