use std::fmt;

use crate::span::Span;

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

impl Token {
    pub fn new(kind: TokenKind, span: Span) -> Self {
        Self { kind, span }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntSuffix {
    I8,
    I16,
    I32,
    I64,
    I128,
    Isize,
    U8,
    U16,
    U32,
    U64,
    U128,
    Usize,
    Int,
}

impl IntSuffix {
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "i8" => Some(Self::I8),
            "i16" => Some(Self::I16),
            "i32" => Some(Self::I32),
            "i64" => Some(Self::I64),
            "i128" => Some(Self::I128),
            "isize" => Some(Self::Isize),
            "u8" => Some(Self::U8),
            "u16" => Some(Self::U16),
            "u32" => Some(Self::U32),
            "u64" => Some(Self::U64),
            "u128" => Some(Self::U128),
            "usize" => Some(Self::Usize),
            "int" => Some(Self::Int),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::I128 => "i128",
            Self::Isize => "isize",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::U128 => "u128",
            Self::Usize => "usize",
            Self::Int => "int",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatSuffix {
    F32,
    F64,
    Float,
}

impl FloatSuffix {
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "f32" => Some(Self::F32),
            "f64" => Some(Self::F64),
            "float" => Some(Self::Float),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Float => "float",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Keywords (23)
    Struct,
    Enum,
    Fn,
    Let,
    Mut,
    In,
    If,
    Else,
    When,
    For,
    While,
    Break,
    Continue,
    Return,
    Fails,
    Fail,
    Try,
    True,
    False,
    None,
    As,
    Pub,
    Import,

    // Identifiers and literals
    Ident(String),
    Int {
        value: u128,
        suffix: Option<IntSuffix>,
    },
    Float {
        value: f64,
        /// See `Literal::Float` in `ast.rs`.
        single: f32,
        suffix: Option<FloatSuffix>,
    },
    Char(char),
    Str(String),

    // Formatted text. `f"{a} b"` is FStart, LBrace, the tokens of `a`, RBrace, FText and FEnd.
    // An optional format specifier `:.2` before `}` is lexed as `FSpec(".2")`. The lexer always
    // closes what it opens, also after a mistake.
    FStart,        // f"
    FText(String), // the text between two values
    FSpec(String), // :.2, :x, :04, :04x, etc.
    FEnd,          // "

    // Multi-character operators
    Arrow,     // ->
    DotDot,    // ..
    DotDotEq,  // ..=
    LtLtEq,    // <<=
    GtGtEq,    // >>=
    LtLt,      // <<
    GtGt,      // >>
    EqEq,      // ==
    BangEq,    // !=
    LtEq,      // <=
    GtEq,      // >=
    AmpAmp,    // &&
    PipePipe,  // ||
    PlusEq,    // +=
    MinusEq,   // -=
    StarEq,    // *=
    SlashEq,   // /=
    PercentEq, // %=
    AmpEq,     // &=
    PipeEq,    // |=
    CaretEq,   // ^=

    // Single-character operators and punctuation
    Plus,     // +
    Minus,    // -
    Star,     // *
    Slash,    // /
    Percent,  // %
    Amp,      // &
    Pipe,     // |
    Caret,    // ^
    Tilde,    // ~
    Eq,       // =
    Bang,     // !
    Lt,       // <
    Gt,       // >
    Question, // ?
    Dot,      // .
    Comma,     // ,
    Colon,     // :
    Semicolon, // ;
    LParen,    // (
    RParen,   // )
    LBrace,   // {
    RBrace,   // }
    LBracket, // [
    RBracket, // ]

    // Structure
    Newline,
    Eof,
}

impl TokenKind {
    pub fn keyword(word: &str) -> Option<Self> {
        match word {
            "struct" => Some(Self::Struct),
            "enum" => Some(Self::Enum),
            "fn" => Some(Self::Fn),
            "let" => Some(Self::Let),
            "mut" => Some(Self::Mut),
            "in" => Some(Self::In),
            "if" => Some(Self::If),
            "else" => Some(Self::Else),
            "when" => Some(Self::When),
            "for" => Some(Self::For),
            "while" => Some(Self::While),
            "break" => Some(Self::Break),
            "continue" => Some(Self::Continue),
            "return" => Some(Self::Return),
            "fails" => Some(Self::Fails),
            "fail" => Some(Self::Fail),
            "try" => Some(Self::Try),
            "true" => Some(Self::True),
            "false" => Some(Self::False),
            "none" => Some(Self::None),
            "as" => Some(Self::As),
            "pub" => Some(Self::Pub),
            "import" => Some(Self::Import),
            _ => None,
        }
    }

    /// The word itself, if it is one that no name in Kraken can have.
    pub fn word(&self) -> Option<String> {
        let shown = self.to_string();
        shown.strip_prefix("kw(")?.strip_suffix(')').map(str::to_string)
    }

    /// Human-readable token description for compiler diagnostics (distinct from `Display` used by `kraken lex`).
    pub fn describe(&self) -> String {
        match self {
            Self::Struct => "`struct`".into(),
            Self::Enum => "`enum`".into(),
            Self::Fn => "`fn`".into(),
            Self::Let => "`let`".into(),
            Self::Mut => "`mut`".into(),
            Self::In => "`in`".into(),
            Self::If => "`if`".into(),
            Self::Else => "`else`".into(),
            Self::When => "`when`".into(),
            Self::For => "`for`".into(),
            Self::While => "`while`".into(),
            Self::Break => "`break`".into(),
            Self::Continue => "`continue`".into(),
            Self::Return => "`return`".into(),
            Self::Fails => "`fails`".into(),
            Self::Fail => "`fail`".into(),
            Self::Try => "`try`".into(),
            Self::True => "`true`".into(),
            Self::False => "`false`".into(),
            Self::None => "`none`".into(),
            Self::As => "`as`".into(),
            Self::Pub => "`pub`".into(),
            Self::Import => "`import`".into(),
            Self::Ident(s) => format!("`{s}`"),
            Self::Int { .. } => "integer literal".into(),
            Self::Float { .. } => "float literal".into(),
            Self::Char(_) => "character literal".into(),
            Self::Str(_) => "string literal".into(),
            Self::FStart | Self::FText(_) => "formatted text".into(),
            Self::FSpec(s) => format!("format specifier `:{s}`"),
            Self::FEnd => "the end of the formatted text".into(),
            Self::Newline => "end of line".into(),
            Self::Eof => "end of file".into(),
            other => format!("`{other}`"),
        }
    }
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Struct => write!(f, "kw(struct)"),
            Self::Enum => write!(f, "kw(enum)"),
            Self::Fn => write!(f, "kw(fn)"),
            Self::Let => write!(f, "kw(let)"),
            Self::Mut => write!(f, "kw(mut)"),
            Self::In => write!(f, "kw(in)"),
            Self::If => write!(f, "kw(if)"),
            Self::Else => write!(f, "kw(else)"),
            Self::When => write!(f, "kw(when)"),
            Self::For => write!(f, "kw(for)"),
            Self::While => write!(f, "kw(while)"),
            Self::Break => write!(f, "kw(break)"),
            Self::Continue => write!(f, "kw(continue)"),
            Self::Return => write!(f, "kw(return)"),
            Self::Fails => write!(f, "kw(fails)"),
            Self::Fail => write!(f, "kw(fail)"),
            Self::Try => write!(f, "kw(try)"),
            Self::True => write!(f, "kw(true)"),
            Self::False => write!(f, "kw(false)"),
            Self::None => write!(f, "kw(none)"),
            Self::As => write!(f, "kw(as)"),
            Self::Pub => write!(f, "kw(pub)"),
            Self::Import => write!(f, "kw(import)"),
            Self::Ident(s) => write!(f, "ident({s})"),
            Self::Int { value, suffix } => match suffix {
                Some(suf) => write!(f, "int({value}_{})", suf.as_str()),
                None => write!(f, "int({value})"),
            },
            Self::Float { value, suffix, .. } => match suffix {
                Some(suf) => write!(f, "float({value}_{})", suf.as_str()),
                None => write!(f, "float({value})"),
            },
            Self::Char(c) => write!(f, "char({c:?})"),
            Self::Str(s) => write!(f, "str({s:?})"),
            Self::FStart => write!(f, "fstart"),
            Self::FText(s) => write!(f, "ftext({s:?})"),
            Self::FSpec(s) => write!(f, "fspec({s:?})"),
            Self::FEnd => write!(f, "fend"),
            Self::Arrow => write!(f, "->"),
            Self::DotDot => write!(f, ".."),
            Self::DotDotEq => write!(f, "..="),
            Self::LtLtEq => write!(f, "<<="),
            Self::GtGtEq => write!(f, ">>="),
            Self::LtLt => write!(f, "<<"),
            Self::GtGt => write!(f, ">>"),
            Self::EqEq => write!(f, "=="),
            Self::BangEq => write!(f, "!="),
            Self::LtEq => write!(f, "<="),
            Self::GtEq => write!(f, ">="),
            Self::AmpAmp => write!(f, "&&"),
            Self::PipePipe => write!(f, "||"),
            Self::PlusEq => write!(f, "+="),
            Self::MinusEq => write!(f, "-="),
            Self::StarEq => write!(f, "*="),
            Self::SlashEq => write!(f, "/="),
            Self::PercentEq => write!(f, "%="),
            Self::AmpEq => write!(f, "&="),
            Self::PipeEq => write!(f, "|="),
            Self::CaretEq => write!(f, "^="),
            Self::Plus => write!(f, "+"),
            Self::Minus => write!(f, "-"),
            Self::Star => write!(f, "*"),
            Self::Slash => write!(f, "/"),
            Self::Percent => write!(f, "%"),
            Self::Amp => write!(f, "&"),
            Self::Pipe => write!(f, "|"),
            Self::Caret => write!(f, "^"),
            Self::Tilde => write!(f, "~"),
            Self::Eq => write!(f, "="),
            Self::Bang => write!(f, "!"),
            Self::Lt => write!(f, "<"),
            Self::Gt => write!(f, ">"),
            Self::Question => write!(f, "?"),
            Self::Dot => write!(f, "."),
            Self::Comma => write!(f, ","),
            Self::Colon => write!(f, ":"),
            Self::Semicolon => write!(f, ";"),
            Self::LParen => write!(f, "("),
            Self::RParen => write!(f, ")"),
            Self::LBrace => write!(f, "{{"),
            Self::RBrace => write!(f, "}}"),
            Self::LBracket => write!(f, "["),
            Self::RBracket => write!(f, "]"),
            Self::Newline => write!(f, "NEWLINE"),
            Self::Eof => write!(f, "EOF"),
        }
    }
}
