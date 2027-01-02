//! Looks up every name in a program and works out simple types. The linter and the language server
//! share this.
//!
//! It is not the type checker. When a type isn't obvious it is `Ty::Unknown`, and nothing is
//! reported about it. Lints with `Severity::Error` are advice for errors that `checker.rs` finds:
//! `lint::check` only shows them when the checker reports the same place.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::ast::*;
use crate::checker::{bracket_types, copied_by, fits_several_types, has_only_quoted, is_name_of, json_functions_of};
use crate::lint::{Fix, Lint, Severity};
use crate::modules::{LANGUAGE_MODULE, LANGUAGE_TRAITS, LoadedFile, Project};
use crate::names::{name_before, without_modules};
use crate::span::Span;
use crate::types::{HASHABLE, NumberOp, built_in_members};

pub type SymbolId = usize;

/// The language server puts this name after a dot to ask what type comes before it.
pub const PROBE: &str = "__kraken_probe";

pub const PRIMITIVES: [&str; 19] = [
    "int", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
    "float", "f32", "f64", "char", "bool", "str",
];

pub const BUILTIN_FUNCTIONS: [(&str, &str, &str); 6] = [
    (
        "assert",
        "assert(cond: bool, msg?: &str)",
        "Stops the program if the condition is false.",
    ),
    ("print", "print(...)", "Prints its values on one line."),
    (
        "read_file",
        "read_file(path: &str) -> str fails &str",
        "Reads a whole text file.",
    ),
    (
        "replace",
        "replace(place: &mut T, value: T) -> T",
        "Puts a new value in a place, like a variable or a field, and returns the old one.",
    ),
    (
        "same_place",
        "same_place(a: &T, b: &T) -> bool",
        "Whether two pointers lead to the same place in memory. `==` compares the values there.",
    ),
    (
        "str",
        "str(text: &str) -> str",
        "Makes an owned `str` from a `&str`.",
    ),
];

/// The values a built-in method works on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    Any,
    /// Everything that can't be `none`.
    Value,
    Text,
    List,
    TextList,
    /// A list or an array of numbers.
    Numbers,
    /// A list or an array of numbers or `char`.
    Ordered,
    /// A list or an array of `str` or `&str`.
    Texts,
    /// A list or an array of `u8`.
    Bytes,
    Array,
    /// A list or an array.
    Items,
    Map,
    Optional,
    Float,
    SignedInt,
    UnsignedInt,
    Int,
    /// A `char` or a `u8`.
    Letter,
    /// The type `char` itself, as in `char.from(65)`.
    CharType,
    /// The type `str` itself, as in `str.from_utf8(bytes)`.
    StrType,
}

pub struct Method {
    pub on: On,
    pub name: &'static str,
    pub signature: &'static str,
    pub doc: &'static str,
    /// True when the method changes the value it's called on.
    pub changes: bool,
}

/// What the first or the last item is called here, for a `name` from another language or from another type: a list has
/// `first` and `last`, and a `Deque` has `front` and `back`.
pub fn name_of_end(name: &str, is_known: impl Fn(&str) -> bool) -> Option<&'static str> {
    let names = match name {
        "first" | "front" | "head" | "begin" => ["first", "front"],
        "last" | "back" | "end" | "peek" => ["last", "back"],
        _ => return None,
    };
    names.into_iter().find(|other| *other != name && is_known(other))
}

const fn method(
    on: On,
    name: &'static str,
    signature: &'static str,
    changes: bool,
    doc: &'static str,
) -> Method {
    Method {
        on,
        name,
        signature,
        doc,
        changes,
    }
}

pub const METHODS: &[Method] = &[
    method(
        On::Text,
        "len",
        "len() -> usize",
        false,
        "The length in bytes.",
    ),
    method(
        On::Text,
        "is_empty",
        "is_empty() -> bool",
        false,
        "True when there is no text.",
    ),
    method(
        On::Text,
        "trim",
        "trim() -> &str",
        false,
        "The text without the white space at both ends: spaces, tabs, line ends and all others that Unicode has.",
    ),
    method(
        On::Text,
        "lines",
        "lines() -> [&str]",
        false,
        "The text split into lines.",
    ),
    method(
        On::Text,
        "slice",
        "slice(start: usize, end: usize) -> &str?",
        false,
        "Part of the text, or `none` if it's out of range.",
    ),
    method(
        On::Text,
        "byte",
        "byte(index: usize) -> u8?",
        false,
        "One byte of the text, or `none` after the end. The index can have any integer type.",
    ),
    method(
        On::Text,
        "push",
        "push(c: char)",
        true,
        "Adds a character to the end.",
    ),
    method(
        On::Text,
        "reserve",
        "reserve(n: usize)",
        true,
        "Makes room for `n` more bytes. Nothing is added. Adding them afterwards is faster and takes less memory.",
    ),
    method(
        On::Text,
        "push_str",
        "push_str(text: &str)",
        true,
        "Adds a text to the end.",
    ),
    method(
        On::Text,
        "contains",
        "contains(text: &str) -> bool",
        false,
        "True if the other text is somewhere in this one.",
    ),
    method(
        On::Text,
        "starts_with",
        "starts_with(text: &str) -> bool",
        false,
        "True if this text starts with the other one.",
    ),
    method(
        On::Text,
        "ends_with",
        "ends_with(text: &str) -> bool",
        false,
        "True if this text ends with the other one.",
    ),
    method(
        On::Text,
        "strip_prefix",
        "strip_prefix(text: &str) -> &str?",
        false,
        "What comes after the other text, or `none` if this text doesn't start with it.",
    ),
    method(
        On::Text,
        "strip_suffix",
        "strip_suffix(text: &str) -> &str?",
        false,
        "What comes before the other text, or `none` if this text doesn't end with it.",
    ),
    method(
        On::Text,
        "find",
        "find(text: &str) -> usize?",
        false,
        "The byte where the other text first starts, or `none` if it isn't there.",
    ),
    method(
        On::Text,
        "split",
        "split(separator: &str) -> [&str]",
        false,
        "The parts between the separators, without copying them.",
    ),
    method(
        On::Text,
        "replace",
        "replace(from: &str, to: &str) -> str",
        false,
        "A new text with every `from` replaced by `to`.",
    ),
    method(
        On::Text,
        "to_lower",
        "to_lower() -> str",
        false,
        "A new text in small letters. Only `A` to `Z` change.",
    ),
    method(
        On::Text,
        "to_upper",
        "to_upper() -> str",
        false,
        "A new text in capitals. Only `a` to `z` change.",
    ),
    method(
        On::Text,
        "parse_int",
        "parse_int() -> int?",
        false,
        "The number that this text is, or `none`. All of the text has to be the number.",
    ),
    method(
        On::Text,
        "parse_float",
        "parse_float() -> float?",
        false,
        "The number that this text is, or `none`. All of the text has to be the number.",
    ),
    method(
        On::Text,
        "bytes",
        "bytes() -> &[u8]",
        false,
        "The bytes of the text, without copying them.",
    ),
    method(
        On::StrType,
        "from_utf8",
        "from_utf8(bytes: &[u8]) -> str?",
        false,
        "A new text with a copy of these bytes, or `none` if they aren't valid UTF-8.",
    ),
    method(
        On::CharType,
        "from",
        "from(n: u32) -> char?",
        false,
        "The character with this number, or `none` if there isn't one.",
    ),
    method(
        On::List,
        "len",
        "len() -> usize",
        false,
        "How many items the list holds.",
    ),
    method(
        On::List,
        "is_empty",
        "is_empty() -> bool",
        false,
        "True when the list holds nothing.",
    ),
    method(
        On::Items,
        "filter",
        "filter(f: &mut fn(&T) -> bool) -> [&T]",
        false,
        "The items that `f` says yes to: `users.filter(|u| u.age > 17)`. Numbers and other small values are copied.",
    ),
    method(
        On::Items,
        "map",
        "map(f: &mut fn(&T) -> R) -> [R]",
        false,
        "What `f` gives for each item: `users.map(|u| u.name.len())`.",
    ),
    method(
        On::Items,
        "find",
        "find(f: &mut fn(&T) -> bool) -> &T?",
        false,
        "The first item that `f` says yes to, or `none`.",
    ),
    method(
        On::Items,
        "any",
        "any(f: &mut fn(&T) -> bool) -> bool",
        false,
        "True when `f` says yes to at least one item. It stops at the first one.",
    ),
    method(
        On::Items,
        "all",
        "all(f: &mut fn(&T) -> bool) -> bool",
        false,
        "True when `f` says yes to every item, and for an empty list. It stops at the first no.",
    ),
    method(
        On::Items,
        "count",
        "count(f: &mut fn(&T) -> bool) -> usize",
        false,
        "How many items `f` says yes to.",
    ),
    method(On::Numbers, "sum", "sum() -> T", false, "All items added up, with `+`. 0 if there are none."),
    method(On::Ordered, "min", "min() -> T?", false, "The smallest item, or `none` if there are no items. A `nan` doesn't count."),
    method(On::Ordered, "max", "max() -> T?", false, "The largest item, or `none` if there are no items. A `nan` doesn't count."),
    method(On::Texts, "min", "min() -> &str?", false, "Borrows the first text in the order of `<`, or `none` if there are no items."),
    method(On::Texts, "max", "max() -> &str?", false, "Borrows the last text in the order of `<`, or `none` if there are no items."),
    method(
        On::List,
        "retain",
        "retain(f: &mut fn(&T) -> bool)",
        true,
        "Keeps the items that `f` says yes to, and closes the others: `users.retain(|u| u.age > 17)`.",
    ),
    method(
        On::Items,
        "sort_by",
        "sort_by(f: &mut fn(&T, &T) -> bool)",
        true,
        "Sorts the list. `f` says whether its first item comes before the second: `users.sort_by(|a, b| a.age < b.age)`. \
         Equal items keep their order.",
    ),
    method(
        On::List,
        "contains",
        "contains(value: T) -> bool",
        false,
        "True when the list holds this item. If the items are `str`, a `&str` works too. In a `[u8]`, it can also be \
         several bytes: `contains(\"GET\")`.",
    ),
    method(
        On::List,
        "index_of",
        "index_of(value: T) -> usize?",
        false,
        "The position of the first item that is equal to this one, or `none`. If the items are `str`, a \
         `&str` works too. For `u8`, it can also be several bytes: `index_of(\"\\r\\n\")`.",
    ),
    method(
        On::TextList,
        "join",
        "join(separator: &str) -> str",
        false,
        "Joins the items into one new `str`, with `separator` between them.",
    ),
    method(
        On::List,
        "push",
        "push(item: T)",
        true,
        "Adds an item to the end.",
    ),
    method(
        On::List,
        "pop",
        "pop() -> T?",
        true,
        "Removes the last item and returns it, or `none` if the list is empty.",
    ),
    method(
        On::List,
        "get",
        "get(index: usize) -> &T?",
        false,
        "Borrows an item, or `none` if it's out of range.",
    ),
    method(
        On::List,
        "first",
        "first() -> &T?",
        false,
        "Borrows the first item, or `none` if the list is empty.",
    ),
    method(
        On::List,
        "last",
        "last() -> &T?",
        false,
        "Borrows the last item, or `none` if the list is empty.",
    ),
    method(
        On::List,
        "slice",
        "slice(start: usize, end: usize) -> &[T]?",
        false,
        "Part of the list, or `none` if it's out of range. The items aren't copied.",
    ),
    method(
        On::List,
        "swap",
        "swap(i: usize, j: usize)",
        true,
        "Swaps two items. Stops the program if either is out of range.",
    ),
    method(
        On::List,
        "insert",
        "insert(index: usize, item: T)",
        true,
        "Puts an item at this position and moves the ones after it up. Stops the program if the index is \
         bigger than the length.",
    ),
    method(
        On::List,
        "remove",
        "remove(index: usize) -> T?",
        true,
        "Takes out the item at this position and moves the ones after it down, or gives `none` if there \
         is no such item.",
    ),
    method(
        On::List,
        "append",
        "append(list: [T])",
        true,
        "Moves all items of another list to the end of this one.",
    ),
    method(
        On::List,
        "extend",
        "extend(items: &[T])",
        true,
        "Adds a copy of each item of another list, or of a part of one, to the end.",
    ),
    method(
        On::List,
        "truncate",
        "truncate(len: usize)",
        true,
        "Keeps the first `len` items and removes the others.",
    ),
    method(
        On::List,
        "remove_range",
        "remove_range(start: usize, end: usize)",
        true,
        "Removes the items from `start` to just before `end`. A range outside of the list stops the program.",
    ),
    method(
        On::List,
        "reserve",
        "reserve(n: usize)",
        true,
        "Makes room for `n` more items. Nothing is added. Adding them afterwards is faster and takes less memory.",
    ),
    method(On::List, "clear", "clear()", true, "Removes all items."),
    method(
        On::List,
        "reverse",
        "reverse()",
        true,
        "Turns the order of the items around.",
    ),
    method(
        On::Array,
        "len",
        "len() -> usize",
        false,
        "How many items the array holds. This is fixed by its type.",
    ),
    method(
        On::Array,
        "is_empty",
        "is_empty() -> bool",
        false,
        "True when the array has no items.",
    ),
    method(
        On::Array,
        "contains",
        "contains(value: T) -> bool",
        false,
        "True when the array holds this item. If the items are `str`, a `&str` works too. In a `[u8; N]`, it can also be \
         several bytes: `contains(\"GET\")`.",
    ),
    method(
        On::Array,
        "index_of",
        "index_of(value: T) -> usize?",
        false,
        "The position of the first item that is equal to this one, or `none`. If the items are `str`, a \
         `&str` works too. For `u8`, it can also be several bytes: `index_of(\"\\r\\n\")`.",
    ),
    method(
        On::Array,
        "get",
        "get(index: usize) -> &T?",
        false,
        "Borrows an item, or `none` if it's out of range.",
    ),
    method(
        On::Array,
        "first",
        "first() -> &T?",
        false,
        "Borrows the first item, or `none` if the array is empty.",
    ),
    method(
        On::Array,
        "last",
        "last() -> &T?",
        false,
        "Borrows the last item, or `none` if the array is empty.",
    ),
    method(
        On::Array,
        "slice",
        "slice(start: usize, end: usize) -> &[T]?",
        false,
        "Part of the array, or `none` if it's out of range. The items aren't copied.",
    ),
    method(
        On::Array,
        "swap",
        "swap(i: usize, j: usize)",
        true,
        "Swaps two items. Stops the program if either is out of range.",
    ),
    method(
        On::Bytes,
        "text",
        "text() -> &str?",
        false,
        "The same bytes as text, without copying them, or `none` if they aren't valid UTF-8.",
    ),
    method(
        On::Bytes,
        "starts_with",
        "starts_with(bytes: &[u8]) -> bool",
        false,
        "True if these bytes start with the other ones: `line.starts_with(\"GET\")`.",
    ),
    method(
        On::Bytes,
        "ends_with",
        "ends_with(bytes: &[u8]) -> bool",
        false,
        "True if these bytes end with the other ones.",
    ),
    method(
        On::Bytes,
        "split",
        "split(separator: &[u8]) -> [&[u8]]",
        false,
        "The parts between the separators, without copying them: `line.split(\",\")`.",
    ),
    method(
        On::Bytes,
        "trim",
        "trim() -> &[u8]",
        false,
        "The bytes without the white space of ASCII at both ends: spaces, tabs and line ends.",
    ),
    method(
        On::Bytes,
        "lines",
        "lines() -> [&[u8]]",
        false,
        "The bytes split into lines, without copying them.",
    ),
    method(
        On::Bytes,
        "read_u16_le",
        "read_u16_le(at: usize) -> u16",
        false,
        "Two bytes from `at` on as one number, the smallest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "read_u16_be",
        "read_u16_be(at: usize) -> u16",
        false,
        "Two bytes from `at` on as one number, the largest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "read_u32_le",
        "read_u32_le(at: usize) -> u32",
        false,
        "Four bytes from `at` on as one number, the smallest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "read_u32_be",
        "read_u32_be(at: usize) -> u32",
        false,
        "Four bytes from `at` on as one number, the largest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "read_u64_le",
        "read_u64_le(at: usize) -> u64",
        false,
        "Eight bytes from `at` on as one number, the smallest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "read_u64_be",
        "read_u64_be(at: usize) -> u64",
        false,
        "Eight bytes from `at` on as one number, the largest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "write_u16_le",
        "write_u16_le(at: usize, number: u16)",
        true,
        "Writes `number` into the two bytes from `at` on, the smallest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "write_u16_be",
        "write_u16_be(at: usize, number: u16)",
        true,
        "Writes `number` into the two bytes from `at` on, the largest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "write_u32_le",
        "write_u32_le(at: usize, number: u32)",
        true,
        "Writes `number` into the four bytes from `at` on, the smallest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "write_u32_be",
        "write_u32_be(at: usize, number: u32)",
        true,
        "Writes `number` into the four bytes from `at` on, the largest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "write_u64_le",
        "write_u64_le(at: usize, number: u64)",
        true,
        "Writes `number` into the eight bytes from `at` on, the smallest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Bytes,
        "write_u64_be",
        "write_u64_be(at: usize, number: u64)",
        true,
        "Writes `number` into the eight bytes from `at` on, the largest part first. Stops the program if there are fewer.",
    ),
    method(
        On::Map,
        "len",
        "len() -> usize",
        false,
        "How many entries the map holds.",
    ),
    method(
        On::Map,
        "is_empty",
        "is_empty() -> bool",
        false,
        "True when the map holds nothing.",
    ),
    method(
        On::Map,
        "contains",
        "contains(key: K) -> bool",
        false,
        "True when the map has this key. If the keys are `str`, a `&str` works too.",
    ),
    method(
        On::Map,
        "get",
        "get(key: K) -> &V?",
        false,
        "Borrows the value for a key, or `none`. If the keys are `str`, a `&str` works too.",
    ),
    method(
        On::Map,
        "get_or_insert",
        "get_or_insert(key: K, value: V) -> &mut V",
        true,
        "Borrows the value for a key. If the map doesn't have the key, it gets `value` first. With `str` keys, the copy in `word.copy()` is only made for a new key.",
    ),
    method(
        On::Map,
        "remove",
        "remove(key: K) -> V?",
        true,
        "Removes a key and returns its value, or `none`. If the keys are `str`, a `&str` works too.",
    ),
    method(
        On::Map,
        "reserve",
        "reserve(n: usize)",
        true,
        "Makes room for `n` more entries. Nothing is added. Adding them afterwards is faster and takes less memory.",
    ),
    method(
        On::Map,
        "next_key",
        "next_key(at: &mut usize) -> &K?",
        false,
        "Borrows the next key, or `none` after the last one. `at` starts at 0 and says how far it got.",
    ),
    method(
        On::Optional,
        "take",
        "take() -> T?",
        true,
        "Moves the value out and leaves `none` behind.",
    ),
    method(
        On::Optional,
        "is_some",
        "is_some() -> bool",
        false,
        "True when there is a value.",
    ),
    method(
        On::Optional,
        "is_none",
        "is_none() -> bool",
        false,
        "True when there is no value.",
    ),
    method(
        On::Float,
        "is_nan",
        "is_nan() -> bool",
        false,
        "True when this is `nan`.",
    ),
    method(
        On::Float,
        "is_inf",
        "is_inf() -> bool",
        false,
        "True when this is infinite.",
    ),
    method(
        On::Float,
        "is_finite",
        "is_finite() -> bool",
        false,
        "True when this is a normal number.",
    ),
    method(
        On::Float,
        "abs",
        "abs() -> Self",
        false,
        "The value without its sign.",
    ),
    method(
        On::Float,
        "sqrt",
        "sqrt() -> Self",
        false,
        "The square root.",
    ),
    method(
        On::Float,
        "floor",
        "floor() -> Self",
        false,
        "Rounds down to the nearest whole number.",
    ),
    method(
        On::Float,
        "ceil",
        "ceil() -> Self",
        false,
        "Rounds up to the nearest whole number.",
    ),
    method(
        On::Float,
        "round",
        "round() -> Self",
        false,
        "Rounds to the nearest whole number, halfway cases away from zero.",
    ),
    method(
        On::Float,
        "trunc",
        "trunc() -> Self",
        false,
        "Leaves out the part after the point.",
    ),
    method(
        On::Float,
        "min",
        "min(other: Self) -> Self",
        false,
        "The smaller of the two numbers.",
    ),
    method(
        On::Float,
        "max",
        "max(other: Self) -> Self",
        false,
        "The larger of the two numbers.",
    ),
    method(
        On::Float,
        "clamp",
        "clamp(low: Self, high: Self) -> Self",
        false,
        "This number, or the end of the range that is closest to it. Panics if `low` is above `high`.",
    ),
    method(
        On::Letter,
        "is_digit",
        "is_digit() -> bool",
        false,
        "True for 0 to 9.",
    ),
    method(
        On::Letter,
        "is_letter",
        "is_letter() -> bool",
        false,
        "True for a letter of any language, such as `é` or `中`. For a `u8`, only a to z and A to Z are letters. \
         It looks at one `char`, and words in some languages also have signs that aren't letters.",
    ),
    method(
        On::Letter,
        "is_space",
        "is_space() -> bool",
        false,
        "True for a space, a tab, the end of a line and other white space, as `trim` takes it away. For a `u8`, only \
         white space of ASCII counts.",
    ),
    method(
        On::SignedInt,
        "abs",
        "abs() -> Self",
        false,
        "The value without its sign.",
    ),
    method(
        On::Int,
        "count_ones",
        "count_ones() -> Self",
        false,
        "How many bits of the integer are 1.",
    ),
    method(
        On::Int,
        "leading_zeros",
        "leading_zeros() -> Self",
        false,
        "How many zeros the integer begins with in binary, counted from its highest bit. For 0, all the bits it has.",
    ),
    method(
        On::Int,
        "trailing_zeros",
        "trailing_zeros() -> Self",
        false,
        "How many zeros the integer ends with in binary, which is the place of its lowest 1. For 0, all the bits it has.",
    ),
    method(
        On::Int,
        "min",
        "min(other: Self) -> Self",
        false,
        "The smaller of the two integers.",
    ),
    method(
        On::Int,
        "max",
        "max(other: Self) -> Self",
        false,
        "The larger of the two integers.",
    ),
    method(
        On::Int,
        "clamp",
        "clamp(low: Self, high: Self) -> Self",
        false,
        "This number, or the end of the range that is closest to it. Panics if `low` is above `high`.",
    ),
    method(
        On::Int,
        "wrapping_add",
        "wrapping_add(other: Self) -> Self",
        false,
        "Adds two integers, wrapping around on overflow.",
    ),
    method(
        On::Int,
        "wrapping_sub",
        "wrapping_sub(other: Self) -> Self",
        false,
        "Subtracts two integers, wrapping around on overflow.",
    ),
    method(
        On::Int,
        "wrapping_mul",
        "wrapping_mul(other: Self) -> Self",
        false,
        "Multiplies two integers, wrapping around on overflow.",
    ),
    method(
        On::Int,
        "checked_add",
        "checked_add(other: Self) -> Self?",
        false,
        "Adds two integers, or `none` on overflow.",
    ),
    method(
        On::Int,
        "checked_sub",
        "checked_sub(other: Self) -> Self?",
        false,
        "Subtracts two integers, or `none` on overflow.",
    ),
    method(
        On::Int,
        "checked_mul",
        "checked_mul(other: Self) -> Self?",
        false,
        "Multiplies two integers, or `none` on overflow.",
    ),
    method(
        On::Int,
        "saturating_add",
        "saturating_add(other: Self) -> Self",
        false,
        "Adds two integers, clamping at the type's bounds on overflow.",
    ),
    method(
        On::Int,
        "saturating_sub",
        "saturating_sub(other: Self) -> Self",
        false,
        "Subtracts two integers, clamping at the type's bounds on overflow.",
    ),
    method(
        On::Int,
        "saturating_mul",
        "saturating_mul(other: Self) -> Self",
        false,
        "Multiplies two integers, clamping at the type's bounds on overflow.",
    ),
    method(
        On::Any,
        "copy",
        "copy() -> T",
        false,
        "Makes a separate copy.",
    ),
    method(
        On::Value,
        "string",
        "string() -> str",
        false,
        "The text that `print` and `f\"{value}\"` show for this value.",
    ),
];

/// The other form of `str.from_utf8`, for a list that is given away. It isn't in `METHODS`, where each name is there once.
pub const FROM_OWN_BYTES: Method = method(
    On::StrType,
    "from_utf8",
    "from_utf8(bytes: [u8]) -> str fails [u8]",
    false,
    "Turns a list that you own into text, without copying it. If the bytes aren't valid UTF-8, the error is the list.",
);

/// The built-in methods that can be called on something of this type. A module and the name of a type
/// aren't values, so they have none, except for `char.from` and `str.from_utf8`.
pub fn methods_on(ty: &Ty) -> impl Iterator<Item = &'static Method> {
    let (on, is_value) = match ty {
        Ty::Module(_) => (None, false),
        Ty::TypeName(name, _) => match &name[..] {
            "char" => (Some(On::CharType), false),
            "str" => (Some(On::StrType), false),
            _ => (None, false),
        },
        _ => (Some(ty.receiver()), true),
    };
    let is_text_list = matches!(
        ty.target(),
        Ty::List(inner)
            if matches!(inner.as_ref(), Ty::Named(n) if n == "str")
                || matches!(
                    inner.as_ref(),
                    Ty::Ref { mutable: false, inner: s } if matches!(s.as_ref(), Ty::Named(n) if n == "str")
                )
    );
    let is_bytes = is_bytes(ty.target());
    let item = match ty.target() {
        Ty::List(item) | Ty::Array(item, _) => Some(&**item),
        _ => None,
    };
    let has_numbers = item.is_some_and(is_number);
    let has_letters = item.is_some_and(|item| matches!(item, Ty::Named(name) if name == "char"));
    let has_texts = item.is_some_and(|item| matches!(item, Ty::Named(_) | Ty::Ref { mutable: false, .. }) && item.receiver() == On::Text);
    let is_letter = matches!(ty.target(), Ty::Named(name) if name == "char" || name == "u8");
    let fits = move |m: &&Method| {
        Some(m.on) == on
            || (is_bytes && m.on == On::Bytes)
            || (is_letter && m.on == On::Letter)
            || (is_text_list && m.on == On::TextList)
            || (has_numbers && matches!(m.on, On::Numbers | On::Ordered))
            || (has_letters && m.on == On::Ordered)
            || (has_texts && m.on == On::Texts)
            || (is_value && m.on == On::Any)
            || (is_value && m.on == On::Value && on != Some(On::Optional))
            || (m.on == On::Int && matches!(on, Some(On::SignedInt | On::UnsignedInt)))
            || (m.on == On::Items && matches!(on, Some(On::List | On::Array)))
    };
    METHODS.iter().filter(fits)
}

/// True for a number itself, and not for a pointer to one.
fn is_number(ty: &Ty) -> bool {
    !matches!(ty, Ty::Ref { .. }) && matches!(ty.receiver(), On::Float | On::SignedInt | On::UnsignedInt)
}

/// True for `[u8]` and `[u8; N]`.
fn is_bytes(ty: &Ty) -> bool {
    matches!(ty, Ty::List(item) | Ty::Array(item, _) if **item == Ty::named("u8"))
}

/// True for something that a search in bytes takes as several of them.
fn is_text_or_list(ty: &Ty) -> bool {
    matches!(ty.target(), Ty::List(_) | Ty::Array(..)) || matches!(ty.target(), Ty::Named(name) if name == "str")
}

/// What each type parameter stands for: `T` is `int`.
pub type Types = HashMap<String, Ty>;

/// Why a `Json` is needed somewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonPlace {
    Taken,
    /// A `Json?` is needed, where `none` is no value at all.
    CanBeNone,
    /// It is compared with another one. There, only a literal, a list and an object become a `Json`.
    Compared,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub enum Ty {
    #[default]
    Unknown,
    Void,
    /// The literal `none`.
    None,
    /// A number literal without a suffix.
    AnyInt,
    AnyFloat,
    Named(String),
    /// One version of a generic struct or enum, like `Stack[int]`.
    Generic(String, Vec<Ty>),
    /// The name of a type used as a value, like `Shape` in `Shape.Circle(1.0)`, with the types in
    /// brackets after it.
    TypeName(String, Vec<Ty>),
    /// The name of an imported module used as a value, like `http` in `http.get(url)`.
    Module(String),
    List(Box<Ty>),
    /// A fixed number of items, like `[int; 4]`.
    Array(Box<Ty>, Len),
    Map(Box<Ty>, Box<Ty>),
    Range(Box<Ty>),
    Ref {
        mutable: bool,
        inner: Box<Ty>,
    },
    Opt(Box<Ty>),
    Fails(Box<Ty>, Box<Ty>),
    /// A function as a value: `fn(&str) -> int`.
    Fn(Box<FnTy>),
}

/// The length of an array.
#[derive(Debug, Clone)]
pub enum Len {
    Number(usize),
    /// Made of constants, as in `SIZE * 2`. Only the checker works these out.
    Written(String),
}

impl Len {
    fn new(len: &ArrayLen) -> Len {
        match len {
            ArrayLen::Number(number) => Len::Number(*number),
            ArrayLen::Constant(len) => Len::Written(fmt_len(&len.expr)),
        }
    }
}

impl PartialEq for Len {
    /// True if they can be the same.
    fn eq(&self, other: &Len) -> bool {
        match (self, other) {
            (Len::Number(a), Len::Number(b)) => a == b,
            _ => true,
        }
    }
}

impl fmt::Display for Len {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Len::Number(number) => write!(f, "{number}"),
            Len::Written(text) => write!(f, "{text}"),
        }
    }
}

/// The type of a function that is used as a value.
#[derive(Debug, Default, Clone)]
pub struct FnTy {
    /// The type of each parameter, and what comes after it, as in ` from b`. A name is mostly there
    /// for the `from`, so there may be none.
    pub params: Vec<(Option<String>, Ty, String)>,
    /// What comes after the parameters, as in `Symbol::results`.
    pub results: Vec<(&'static str, Ty, String)>,
    /// The `fn(int)` of a `&fn(int)`, see `FnTypeExpr`.
    is_closure: bool,
}

impl PartialEq for FnTy {
    /// The names of the parameters make no difference. Neither does any `from` here, because only the
    /// checker works out which ones mean the same.
    fn eq(&self, other: &FnTy) -> bool {
        let results = |f: &FnTy| f.results.iter().map(|r| r.0).collect::<Vec<_>>();
        self.params.len() == other.params.len()
            && results(self) == results(other)
            && self.types().eq(other.types())
    }
}

impl FnTy {
    /// The types it is made of: the parameters, the result, and the error.
    fn types(&self) -> impl Iterator<Item = &Ty> {
        let params = self.params.iter().map(|p| &p.1);
        params.chain(self.results.iter().map(|r| &r.1))
    }

    fn map(&self, change: &dyn Fn(&Ty) -> Ty) -> FnTy {
        let mut new = self.clone();
        new.params.iter_mut().for_each(|p| p.1 = change(&p.1));
        new.results.iter_mut().for_each(|r| r.1 = change(&r.1));
        new
    }

    /// The type of a call to this function.
    fn result(&self) -> Ty {
        let part = |word| {
            let found = self.results.iter().find(|r| r.0 == word);
            found.map(|r| r.1.clone())
        };
        let ok = part("->").unwrap_or(Ty::Void);
        match part("fails") {
            Some(err) => Ty::Fails(Box::new(ok), Box::new(err)),
            None => ok,
        }
    }

    /// Each parameter as it is written: `names: &[str]`, or just `int`.
    pub fn param_texts(&self) -> Vec<String> {
        let text = |(name, ty, from): &(Option<String>, Ty, String)| {
            let name = name.as_ref().map_or(String::new(), |n| format!("{n}: "));
            match from.is_empty() {
                true => format!("{name}{ty}"),
                false => format!("{name}{}{from}", ty.before_more()),
            }
        };
        self.params.iter().map(text).collect()
    }
}

impl Ty {
    pub fn from_expr(ty: &TypeExpr) -> Ty {
        match &ty.kind {
            TypeKind::Named(name) if name == "void" => Ty::Void,
            TypeKind::Named(name) => Ty::Named(name.clone()),
            TypeKind::Generic { name, args } => {
                Ty::Generic(name.name.clone(), args.iter().map(Ty::from_expr).collect())
            }
            TypeKind::Qualified { module, item } => match Ty::from_expr(item) {
                Ty::Named(name) => Ty::Named(format!("{}.{name}", module.name)),
                Ty::Generic(name, args) => Ty::Generic(format!("{}.{name}", module.name), args),
                other => other,
            },
            TypeKind::List(inner) => Ty::List(Box::new(Ty::from_expr(inner))),
            TypeKind::Array { elem, len } => Ty::Array(Box::new(Ty::from_expr(elem)), Len::new(len)),
            TypeKind::Map(k, v) => Ty::Map(Box::new(Ty::from_expr(k)), Box::new(Ty::from_expr(v))),
            TypeKind::Ref { mutable, inner } => Ty::reference(*mutable, Ty::from_expr(inner)),
            // The result of a task, `Task[int fails str]`.
            TypeKind::Fails { ok, err } => {
                Ty::Fails(Box::new(Ty::from_expr(ok)), Box::new(Ty::from_expr(err)))
            }
            // It has no parts and no methods, so its name is enough.
            TypeKind::CPtr { .. } | TypeKind::CPart { .. } => Ty::Named(fmt_type(ty)),
            TypeKind::Optional(inner) => Ty::Opt(Box::new(Ty::from_expr(inner))),
            TypeKind::Fn(f) => {
                let param = |p: &FnTypeParam| {
                    let name = p.name.as_ref().map(|n| n.name.clone());
                    (name, Ty::from_expr(&p.ty), from_text(&p.from))
                };
                Ty::function(FnTy {
                    // A program doesn't write the `clicked.data` that C passes on.
                    params: f
                        .params
                        .iter()
                        .filter(|p| !p.ty.is_c_part())
                        .map(param)
                        .collect(),
                    results: results(
                        (&f.return_type, &f.return_from),
                        (&f.error_type, &f.error_from),
                        &Ty::from_expr,
                    ),
                    is_closure: f.is_closure,
                })
            }
        }
    }

    fn function(mut function: FnTy) -> Ty {
        // `-> void` says the same as nothing.
        function.results.retain(|r| r.1 != Ty::Void);
        Ty::Fn(Box::new(function))
    }

    /// The type as it is written in front of a `?`, `from` or `fails`. Those would belong to a
    /// function type at the end of it: `(fn(int) -> int)?`.
    fn before_more(&self) -> String {
        match self.target() {
            Ty::Fn(_) => format!("({self})"),
            _ => self.to_string(),
        }
    }

    pub fn named(name: &str) -> Ty {
        Ty::Named(name.to_string())
    }

    fn reference(mutable: bool, inner: Ty) -> Ty {
        if inner == Ty::Unknown {
            return Ty::Unknown;
        }
        Ty::Ref {
            mutable,
            inner: Box::new(inner),
        }
    }

    pub fn view() -> Ty {
        Ty::reference(false, Ty::named("str"))
    }

    /// What a list or array of this type holds. For an unknown type, that is unknown too.
    fn item(&self) -> Option<Ty> {
        let list = match self {
            Ty::Opt(inner) => inner,
            other => other,
        };
        match list {
            Ty::List(item) | Ty::Array(item, _) => Some((**item).clone()),
            Ty::Unknown => Some(Ty::Unknown),
            _ => None,
        }
    }

    /// The name of a struct or enum, and the types in brackets after it.
    pub fn parts(&self) -> Option<(&str, &[Ty])> {
        match self {
            Ty::Named(name) => Some((name, &[])),
            Ty::Generic(name, args) | Ty::TypeName(name, args) => Some((name, args)),
            _ => None,
        }
    }

    /// Changes every named type inside this one, and leaves the rest as it is.
    fn map(&self, change: &dyn Fn(&Ty) -> Option<Ty>) -> Ty {
        if let Some(new) = change(self) {
            return new;
        }
        let boxed = |ty: &Ty| Box::new(ty.map(change));
        let all = |args: &[Ty]| args.iter().map(|a| a.map(change)).collect();
        match self {
            Ty::Generic(name, args) => Ty::Generic(name.clone(), all(args)),
            Ty::TypeName(name, args) => Ty::TypeName(name.clone(), all(args)),
            Ty::List(inner) => Ty::List(boxed(inner)),
            Ty::Array(inner, len) => Ty::Array(boxed(inner), len.clone()),
            Ty::Map(k, v) => Ty::Map(boxed(k), boxed(v)),
            Ty::Range(inner) => Ty::Range(boxed(inner)),
            Ty::Ref { mutable, inner } => Ty::reference(*mutable, inner.map(change)),
            Ty::Opt(inner) => Ty::opt(inner.map(change)),
            Ty::Fails(ok, err) => Ty::Fails(boxed(ok), boxed(err)),
            Ty::Fn(f) => Ty::Fn(Box::new(f.map(&|ty| ty.map(change)))),
            _ => self.clone(),
        }
    }

    /// Changes the names of the structs and enums in this type.
    fn renamed(&self, change: &dyn Fn(&str) -> Option<String>) -> Ty {
        self.map(&|ty| match ty {
            Ty::Named(name) => change(name).map(Ty::Named),
            Ty::Generic(name, args) => {
                let name = change(name).unwrap_or_else(|| name.clone());
                let args = args.iter().map(|a| a.renamed(change)).collect();
                Some(Ty::Generic(name, args))
            }
            _ => None,
        })
    }

    /// Puts actual types in place of type parameters.
    pub fn fill(&self, types: &Types) -> Ty {
        if types.is_empty() {
            return self.clone();
        }
        let filled = self.map(&|ty| match ty {
            Ty::Named(name) => types.get(name).cloned(),
            _ => None,
        });
        match types.values().any(|ty| *ty == Ty::Void) {
            true => filled.without_empty_errors(),
            false => filled,
        }
    }

    /// With an `E` that is nothing, `fn() -> int fails E` is `fn() -> int`.
    fn without_empty_errors(&self) -> Ty {
        let is_empty = |result: &(&str, Ty, String)| result.0 == "fails" && result.1 == Ty::Void;
        self.map(&|ty| match ty {
            Ty::Fails(ok, err) if **err == Ty::Void => Some(ok.without_empty_errors()),
            Ty::Fn(f) if f.results.iter().any(is_empty) => {
                let mut f = f.clone();
                f.results.retain(|result| !is_empty(result));
                Some(Ty::Fn(f).without_empty_errors())
            }
            _ => None,
        })
    }

    /// A number literal gets its usual type when it decides a type parameter.
    pub fn settled(&self) -> Ty {
        self.map(&|ty| match ty {
            Ty::AnyInt => Some(Ty::named("int")),
            Ty::AnyFloat => Some(Ty::named("float")),
            _ => None,
        })
    }

    /// The type that this one becomes before a value of the type `next`: a `&str` becomes a `str` in `known ? "none" : name`, and
    /// a `&int` an `int` in `[n, 1]`. This follows `follow_next` in the checker.
    fn before(&self, next: &Ty) -> Option<Ty> {
        if *self == Ty::view() {
            return next.is_own_text().then(|| next.clone());
        }
        let number = self.number_behind().filter(|_| !matches!(self, Ty::Ref { mutable: true, .. }))?;
        let mut value = next;
        while let Ty::Opt(inner) = value {
            value = inner;
        }
        match value.is_literal_of(number) {
            true => Some(number.clone()),
            false => (value == number).then(|| next.clone()),
        }
    }

    /// The number, `bool` or `char` that this pointer leads to.
    fn number_behind(&self) -> Option<&Ty> {
        let is_number = |ty: &Ty| matches!(ty, Ty::Named(name) if name != "str" && PRIMITIVES.contains(&name.as_str()));
        Some(self.target()).filter(|ty| matches!(self, Ty::Ref { .. }) && is_number(ty))
    }

    /// What this is where a number is needed, as in `n + 1`: the number itself, if this is a pointer to one.
    fn read(self) -> Ty {
        self.number_behind().cloned().unwrap_or(self)
    }

    /// Whether this is the type of a literal such as `1` or `1.5` that can be a `number`.
    fn is_literal_of(&self, number: &Ty) -> bool {
        let is_float = matches!(number, Ty::Named(name) if matches!(name.as_str(), "float" | "f32" | "f64"));
        let is_other = matches!(number, Ty::Named(name) if matches!(name.as_str(), "bool" | "char"));
        *self == Ty::AnyFloat && is_float || *self == Ty::AnyInt && !is_float && !is_other
    }

    /// `str` or `str?`.
    fn is_own_text(&self) -> bool {
        match self {
            Ty::Opt(inner) => inner.is_own_text(),
            ty => *ty == Ty::named("str"),
        }
    }

    /// Whether an `actual` can go where this type is wanted, or becomes a `str` or a number there.
    fn takes(&self, actual: &Ty) -> bool {
        let mut value = self;
        while let Ty::Opt(inner) = value {
            value = inner;
        }
        self.accepts(actual)
            || self.is_own_text() && *actual.target() == Ty::named("str")
            || actual.number_behind() == Some(value)
    }

    /// True once every part of a type is known. An empty list `[]` isn't.
    pub fn is_known(&self) -> bool {
        match self {
            Ty::Unknown | Ty::Void | Ty::None | Ty::Range(_) | Ty::Fails(..) => false,
            // These aren't values. They only stand in front of a `.` or a `(`.
            Ty::TypeName(..) | Ty::Module(_) => false,
            Ty::List(inner) | Ty::Array(inner, _) | Ty::Opt(inner) => inner.is_known(),
            Ty::Ref { inner, .. } => inner.is_known(),
            Ty::Map(k, v) => k.is_known() && v.is_known(),
            Ty::Generic(_, args) => args
                .iter()
                .all(|arg| arg.is_known() || arg.is_known_outcome()),
            Ty::Fn(f) => f.types().all(Ty::is_known),
            _ => true,
        }
    }

    /// The `int fails str` of `Task[int fails str]`. It isn't the type of a value, so `is_known` says no.
    fn is_known_outcome(&self) -> bool {
        matches!(self, Ty::Fails(ok, err) if (**ok == Ty::Void || ok.is_known()) && err.is_known())
    }

    /// True if a value of this type says what the type of the next branch or item is. A block that
    /// never gets to its end doesn't, and neither does `none`: a branch after it can still find its
    /// own type. An unknown type does, but there is no way to tell what.
    fn decides(&self) -> bool {
        !matches!(self, Ty::Void | Ty::None)
    }

    /// Fits a written type to an actual one, and records what each type parameter has to be. This
    /// follows `fit` in the checker.
    fn fit(&self, actual: &Ty, params: &[String], found: &mut Types) {
        match (self, actual) {
            (Ty::Named(name), _) => {
                if params.contains(name) && !found.contains_key(name) && actual.is_known() {
                    found.insert(name.clone(), actual.settled());
                }
                // `*T` and `*mut tm`. Another pointer behind one is in parentheses, and stays unknown.
                if let (Some(param), Some(ty)) = (name.strip_prefix('*'), actual.behind_c_pointer()) {
                    Ty::named(param).fit(&Ty::named(ty), params, found);
                }
            }
            (Ty::Ref { inner, .. }, Ty::Ref { inner: t, .. }) => inner.fit(t, params, found),
            (Ty::Opt(inner), Ty::Opt(t)) => inner.fit(t, params, found),
            (Ty::Ref { inner, .. } | Ty::Opt(inner), t) => inner.fit(t, params, found),
            (Ty::List(inner) | Ty::Array(inner, _), Ty::List(t) | Ty::Array(t, _)) => {
                inner.fit(t, params, found)
            }
            (Ty::Map(k, v), Ty::Map(kt, vt)) => {
                k.fit(kt, params, found);
                v.fit(vt, params, found);
            }
            (Ty::Generic(name, args), Ty::Generic(n, types)) if name == n => {
                for (arg, t) in args.iter().zip(types) {
                    arg.fit_outcome(t, params, found);
                }
            }
            (Ty::Fn(f), Ty::Fn(t)) => {
                for (param, t) in f.params.iter().zip(&t.params) {
                    param.1.fit(&t.1, params, found);
                }
                for (word, ty, _) in &f.results {
                    let same = t.results.iter().find(|r| r.0 == *word);
                    if let Some((_, t, _)) = same {
                        ty.fit_outcome(t, params, found);
                    }
                }
            }
            _ => {}
        }
    }

    /// Like `fit`, where the type can be that of a result and an error together, `int fails str`.
    fn fit_outcome(&self, actual: &Ty, params: &[String], found: &mut Types) {
        match self {
            Ty::Named(name) if actual.is_known_outcome() && params.contains(name) => {
                found
                    .entry(name.clone())
                    .or_insert_with(|| actual.settled());
            }
            _ => self.fit(actual, params, found),
        }
    }

    fn opt(inner: Ty) -> Ty {
        match inner {
            Ty::Unknown => Ty::Unknown,
            inner => Ty::Opt(Box::new(inner)),
        }
    }

    /// True if a value of type `actual` can go where this type is expected, or if part of a type
    /// isn't known. This follows `is_assignable` in the checker.
    fn accepts(&self, actual: &Ty) -> bool {
        let actual = &actual.settled();
        if self == actual || !self.is_known() || !actual.is_known() || self.is_c_pointer() {
            return true;
        }
        let shared = |wanted: &Ty| match (wanted, actual) {
            (
                Ty::Ref {
                    mutable: false,
                    inner,
                },
                Ty::Ref { inner: t, .. },
            ) => match (&**inner, &**t) {
                // All of a fixed array, as a `&[T]`.
                (Ty::List(item), Ty::Array(of, _)) => item == of,
                (inner, t) => inner == t,
            },
            _ => false,
        };
        match self {
            Ty::Opt(inner) => **inner == *actual || shared(inner),
            _ => shared(self),
        }
    }

    /// True for `*T`, `*mut T` and those with a `?`. In a call to C, many types fit them.
    fn is_c_pointer(&self) -> bool {
        match self {
            Ty::Named(name) => name.starts_with('*'),
            Ty::Opt(inner) => inner.is_c_pointer(),
            _ => false,
        }
    }

    /// The name in `*tm` and `*mut tm`.
    fn behind_c_pointer(&self) -> Option<&str> {
        let Ty::Named(name) = self else { return None };
        let inner = name.strip_prefix('*')?;
        Some(inner.strip_prefix("mut ").unwrap_or(inner)).filter(|inner| !inner.starts_with('('))
    }

    /// Looks through `&` and `&mut`.
    pub fn target(&self) -> &Ty {
        match self {
            Ty::Ref { inner, .. } => inner.target(),
            other => other,
        }
    }

    /// What `.copy()` gives. Copying a `&T` gives a `T`, and copying a `&T?` gives a `T?`. But copying a `&&T`
    /// gives another `&T`.
    pub fn copied(&self) -> Ty {
        match self {
            Ty::Ref { inner, .. } => (**inner).clone(),
            Ty::Opt(some) => match &**some {
                Ty::Ref { mutable: false, inner } => Ty::opt((**inner).clone()),
                _ => self.clone(),
            },
            other => other.clone(),
        }
    }

    /// The kind of value this is for looking up built-in methods.
    pub fn receiver(&self) -> On {
        match self.target() {
            Ty::List(_) => On::List,
            Ty::Array(..) => On::Array,
            Ty::Map(..) => On::Map,
            Ty::Opt(_) => On::Optional,
            Ty::AnyFloat => On::Float,
            Ty::AnyInt => On::SignedInt,
            Ty::Named(name) if name == "str" => On::Text,
            Ty::Named(name) if matches!(name.as_str(), "float" | "f32" | "f64") => On::Float,
            Ty::Named(name)
                if matches!(
                    name.as_str(),
                    "int" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize"
                ) =>
            {
                On::SignedInt
            }
            Ty::Named(name)
                if matches!(
                    name.as_str(),
                    "u8" | "u16" | "u32" | "u64" | "u128" | "usize"
                ) =>
            {
                On::UnsignedInt
            }
            _ => On::Any,
        }
    }

    /// True for numbers and `bool`, which are written in ASCII.
    fn is_plain_value(&self) -> bool {
        let ty = self.target();
        ty.is_primitive() && *ty != Ty::named("char")
    }

    /// Numbers, `char` and `bool` copy themselves, so they never need a borrow.
    fn is_primitive(&self) -> bool {
        match self {
            Ty::AnyInt | Ty::AnyFloat => true,
            Ty::Named(name) => name != "str" && PRIMITIVES.contains(&name.as_str()),
            _ => false,
        }
    }

    /// True for values that are copied when they're used. Everything else moves or is borrowed.
    pub fn copies(&self) -> bool {
        match self {
            Ty::Ref { mutable, .. } => !mutable,
            Ty::Opt(inner) | Ty::Array(inner, _) => inner.copies(),
            Ty::Unknown | Ty::Void | Ty::None | Ty::Range(_) | Ty::Fn(_) => true,
            other => other.is_primitive() || other.is_c_pointer(),
        }
    }

    /// What a loop or an `else` gives for one of these: a copy, or a borrow if it can't be copied.
    fn borrowed(self, mutable: bool) -> Ty {
        match self {
            ty if ty.copies() && !mutable => ty,
            ty => Ty::reference(mutable, ty),
        }
    }

    /// True for values that this variable holds itself, rather than through a pointer.
    pub fn is_owned(&self) -> bool {
        !matches!(
            self,
            Ty::Unknown
                | Ty::Ref { .. }
                | Ty::TypeName(..)
                | Ty::Module(_)
                | Ty::Fails(..)
                | Ty::None
        ) && !matches!(self, Ty::Opt(inner) if matches!(**inner, Ty::Ref { .. }))
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Unknown => write!(f, "?"),
            Ty::Void => write!(f, "void"),
            Ty::None => write!(f, "none"),
            Ty::AnyInt => write!(f, "int"),
            Ty::AnyFloat => write!(f, "float"),
            Ty::Named(name) | Ty::Module(name) => write!(f, "{name}"),
            Ty::Generic(name, args) | Ty::TypeName(name, args) => {
                let args: Vec<String> = args.iter().map(Ty::to_string).collect();
                write!(f, "{name}{}", in_brackets(&args))
            }
            Ty::List(inner) => write!(f, "[{inner}]"),
            Ty::Array(inner, len) => write!(f, "[{inner}; {len}]"),
            Ty::Map(k, v) => write!(f, "[{k}: {v}]"),
            Ty::Range(inner) => write!(f, "{inner}..{inner}"),
            Ty::Ref { mutable, inner } => {
                let sign = if *mutable { "&mut " } else { "&" };
                match &**inner {
                    Ty::Opt(_) => write!(f, "{sign}({inner})"),
                    Ty::Fn(function) if !function.is_closure => write!(f, "{sign}({inner})"),
                    _ => write!(f, "{sign}{inner}"),
                }
            }
            Ty::Opt(inner) => write!(f, "{}?", inner.before_more()),
            Ty::Fails(ok, err) => write!(f, "{} fails {err}", ok.before_more()),
            Ty::Fn(function) => {
                let results = results_text(&function.results, &Types::new());
                write!(f, "fn({}){results}", function.param_texts().join(", "))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Struct,
    Enum,
    Trait,
    Variant,
    Field,
    Fn,
    /// A top-level compile-time constant.
    Const,
    /// A function written inside a struct, an enum, a trait or an `impl`.
    Method,
    /// The `T` in `struct Stack[T]`.
    TypeParam,
    Param,
    Let {
        mutable: bool,
    },
    /// Names from `for`, `else err { ... }` and `when` patterns.
    Binding,
    /// The `http` that `import "net/http"` adds to a file.
    Module,
    /// The `Client` in `import Client from "http"`. It is a type or a function of that module.
    Import,
}

impl Kind {
    pub fn is_local(self) -> bool {
        matches!(self, Kind::Param | Kind::Let { .. } | Kind::Binding)
    }

    /// True for names that can be used as a type. An imported name could also be a function.
    fn is_type(self) -> bool {
        matches!(self, Kind::Struct | Kind::Enum | Kind::Import)
    }

    /// True for what is declared outside of everything else, and has a name.
    pub fn is_item(self) -> bool {
        matches!(
            self,
            Kind::Struct | Kind::Enum | Kind::Trait | Kind::Fn | Kind::Const
        )
    }

    /// True for the parts a type is made of, rather than the functions written inside it.
    fn is_member(self) -> bool {
        matches!(self, Kind::Field | Kind::Variant)
    }
}

/// What an imported name stands for.
#[derive(Debug, Clone)]
pub struct Origin {
    /// The module, as it is written between the quotes.
    pub path: String,
    /// The name it has in that module. A whole module has none.
    pub item: Option<String>,
    /// Where the name or the path ends, before any `as`.
    pub end: usize,
    /// The module that the path leads to, if it was found.
    pub module: Option<usize>,
    /// The item with that name, if the module has one.
    pub target: Option<SymbolId>,
}

impl Origin {
    /// Where the name of the item is written. A module doesn't have one.
    pub fn item_span(&self) -> Option<Span> {
        let item = self.item.as_ref()?;
        Some(Span::new(self.end - item.len(), self.end))
    }

    /// The name without any `as`: `Client`, or `http` for `"net/http"`.
    pub fn own_name(&self) -> &str {
        match &self.item {
            Some(item) => item,
            None => self.path.rsplit('/').next().unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Symbol {
    pub name: String,
    /// The name that a function of the library had before. It still works.
    pub old_name: Option<&'static str>,
    /// How the open file writes this name: `http.Client` for a `Client` in another module.
    pub shown: String,
    pub kind: Kind,
    /// Where its file and its module are in the lists of the program. The open file is the first one.
    pub file: usize,
    pub module: usize,
    /// Where the name is written in the declaration.
    pub span: Span,
    /// The whole declaration.
    pub full: Span,
    /// The struct of a field, the enum of a variant, the type a method is written in, or whatever a
    /// type parameter belongs to.
    pub parent: Option<SymbolId>,
    /// The fields, variants and functions of a type, or the fields of a variant.
    children: Vec<SymbolId>,
    pub ty: Ty,
    /// The names in brackets after a generic type or function. A method doesn't list the ones of its
    /// type.
    pub type_params: Vec<String>,
    /// The `Json` in `parse[T = Json]`, by the name of the type parameter.
    type_defaults: Types,
    /// `8080` for a field or a parameter `port: int = 8080`.
    pub default: Option<String>,
    /// Field types of a variant, or parameter types of a function, with their names. The `self` of
    /// a method isn't one of them.
    pub params: Vec<(Option<String>, Ty)>,
    /// `self`, `&self` or `&mut self`, for a method that's called on a value.
    pub receiver: Option<&'static str>,
    /// A function's first line without its body, with every `from`.
    pub header: String,
    /// What comes after the parameters on that line: the word, the type, and any ` from text`.
    pub results: Vec<(&'static str, Ty, String)>,
    /// The type that a function has as a value. The `self` of a method is its first parameter.
    value: Ty,
    /// True if it is declared with `pub`.
    pub is_pub: bool,
    /// True for an `auto fn close`, which runs by itself.
    pub is_auto: bool,
    /// True for the `encode` and `decode` that JSON calls because of an `impl`.
    pub is_for_json: bool,
    /// True for the `key` that a map calls because of an `impl Hashable`.
    pub is_for_maps: bool,
    /// Its name is from a C header.
    pub is_c: bool,
    /// A `union` of C.
    pub is_union: bool,
    /// The trait that a function is declared in, or that the `impl` around it is about.
    pub of_trait: Option<SymbolId>,
    /// The functions of traits that this one stands for. A function that is written in the type itself can
    /// stand for one of each trait.
    pub stands_for: Vec<SymbolId>,
    /// The traits that a type parameter must have.
    pub limits: Vec<SymbolId>,
    /// For an imported name.
    pub origin: Option<Origin>,
    /// Every use after the declaration.
    pub uses: Vec<Span>,
    /// For locals: the part of the file where the name can be used.
    pub visible: Span,
    reads: usize,
    writes: usize,
    changed: bool,
    /// Set for `let mut x = new ...`, where `mut` decides the type.
    from_new: bool,
}

impl Symbol {
    /// ` = 8080` for `port: int = 8080`, and nothing without a default value.
    pub fn with_default(&self) -> String {
        self.default.as_ref().map_or(String::new(), |value| format!(" = {value}"))
    }

    /// True for an imported name that is written after `as`.
    pub fn has_alias(&self) -> bool {
        let origin = self.origin.as_ref();
        origin.is_some_and(|origin| self.span.end > origin.end)
    }

    /// True for something that can be called and has a body.
    pub fn is_function(&self) -> bool {
        matches!(self.kind, Kind::Fn | Kind::Method)
    }

    /// True for the function that `==` calls. The compiler refuses any other function in a type with
    /// this name.
    pub fn is_equals(&self) -> bool {
        self.kind == Kind::Method && self.name == "equals"
    }

    /// True for a function that a loop can call: `fn next(&mut self) -> T?`, and nothing else. This
    /// follows `has_next` in `checker/generics.rs`.
    pub fn is_next(&self) -> bool {
        let is_plain = self.params.is_empty() && self.type_params.is_empty();
        let by_pointer = self.receiver == Some("&mut self");
        self.kind == Kind::Method
            && self.name == "next"
            && by_pointer
            && is_plain
            && matches!(self.ty, Ty::Opt(_))
    }

    /// True for `fn new()` and `fn is_empty(&self)`, which JSON calls for a field with `OmitEmpty`. This follows
    /// `has_empty` in `checker/json_fields.rs`.
    fn is_about_empty(&self) -> bool {
        let is_one = match self.receiver {
            None => self.name == "new",
            Some(receiver) => self.name == "is_empty" && receiver == "&self",
        };
        self.kind == Kind::Method && is_one && self.params.is_empty() && self.type_params.is_empty()
    }
}

/// The value in front of the `PROBE` name.
#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub ty: Ty,
    /// True if it is behind a `&` somewhere, so it can't change.
    pub is_shared: bool,
    /// True if it can't be moved away: it is behind a pointer, in a list or a map, or part of something
    /// whose `close` gets all of it.
    pub has_to_stay: bool,
    /// True for a part of a new value that no variable keeps, as in `names().pop()`. It is gone after the
    /// statement, so a change only makes sense if it also gives something back.
    pub is_new: bool,
    /// The traits that its type has because of a limit, if that is a type parameter.
    pub limits: Vec<SymbolId>,
}

impl Probe {
    /// Takes in the type of something on the way to the value.
    fn pass(&mut self, mut ty: &Ty) {
        while let Ty::Ref { mutable, inner } = ty {
            self.has_to_stay = true;
            self.is_new = false;
            self.is_shared |= !mutable;
            ty = inner;
        }
    }
}

/// What a call gives to a parameter that takes a `str`.
pub struct TextArg {
    pub function: SymbolId,
    /// The parameter, as a place in `params`.
    pub index: usize,
    pub value: Span,
    pub given: GivenText,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum GivenText {
    /// A text in quotes.
    Quoted,
    /// A `str` that the caller gives away.
    Own,
    /// A `name.copy()`, where `name` is a `str`.
    Copy,
    /// A `name.copy()`, where `name` is a `&str` or a `&mut str`.
    CopyOfView,
    /// A `name.copy()`, where `name` is a pointer to one of these.
    CopyOfPointer,
    Unknown,
}

/// One file of a program, as the analysis reads it.
struct File<'a> {
    program: &'a Program,
    /// Which module it is in. The first file is the open one, and its module is the first module.
    module: usize,
    /// The module that each import leads to, if it was found.
    imports: &'a [Option<usize>],
    /// False if only what the file declares matters, and not the code in its functions.
    has_bodies: bool,
}

#[derive(Default)]
pub struct Analysis {
    pub symbols: Vec<Symbol>,
    pub lints: Vec<Lint>,
    /// The type before the `PROBE` name, if there was one.
    pub probe: Option<Probe>,
    /// Fields and methods used on a value whose type isn't known, or is a type parameter, so they
    /// could belong to anything.
    pub unresolved: Vec<Ident>,
    /// The same for names of arguments, with a parameter that each one could mean.
    pub unresolved_args: Vec<(SymbolId, Ident)>,
    /// Each `next` that a loop calls by itself, or `recv` for a receiver, and what that loop goes over. None if it can
    /// be any `next`, because the type isn't known.
    pub loops: Vec<(Option<SymbolId>, Span)>,
    /// Each call of a function from the program, and where its name is written. There is no name when a
    /// loop calls `next` or `==` calls `equals`. Then it's what the loop goes over, or the comparison.
    pub called: Vec<(SymbolId, Span)>,
    /// The functions that may end the program as far as this analysis can tell: `os.exit`, each function of C, the ones that
    /// only a trait declares, and the ones of other files whose code isn't read. No other function of the library does it.
    pub may_end: HashSet<SymbolId>,
    /// Each call of a function value that could be any function.
    pub any_called: Vec<Span>,
    /// The function that a variable stands for, if it can't be another one.
    pub held: HashMap<SymbolId, SymbolId>,
    /// For each call of something generic, by where its name starts: what its type parameters are.
    pub filled: HashMap<usize, Types>,
    /// Each `str.from_utf8` that takes its list over, by where its name starts.
    pub taken_over: HashSet<usize>,
    /// Each `fields()` of an `impl Codable` in the open file: the struct, and the body of the function.
    pub json_fields: Vec<(SymbolId, Span)>,
    /// Each call in a `for` that makes a list of the library, by its name, and the function that gives the
    /// same items one by one.
    pub lists: Vec<(Span, &'static str)>,
    /// What the calls in the open file give to each parameter with the type `str`.
    pub text_args: Vec<TextArg>,
    /// Each `==`, `!=`, `contains` and `index_of` in the open file, without those that only meet numbers and text.
    pub comparisons: Vec<Comparison>,
    /// Each `name.copy()` in the open file where a `str` is needed.
    pub text_copies: Vec<Span>,
    /// Each call and each name of a type in the open file, such as `Json.Null`, where the program says that a `Json` is
    /// needed.
    pub json_places: Vec<(Span, JsonPlace)>,
    /// Each `when` in the open file over a `Json`. True if it is there by a pointer that only reads.
    pub json_whens: Vec<(Span, bool)>,
    /// The name in each call of `as_array` and `as_object` in the head of a `for`, and the function that needs no `else`.
    pub json_lists: Vec<(Span, &'static str)>,
    /// Each `&name` that is only read although it stands for a `str`: `name == &other`, `ages.get(&name)`.
    pub text_reads: Vec<Span>,
    /// Each closure in the open file for a `&fn` or `&mut fn`. Every other one can be kept, so it owns the texts that it uses.
    pub lent_closures: Vec<Span>,
    /// The `i` in each `for i, x in list`, and what has to go so that only `x` is left.
    pub numbers: HashMap<SymbolId, Span>,
    /// The type of each value in the open file. The last one counts if a place has several. A line and
    /// a block are here too, with no value.
    values: Vec<(Span, Ty)>,
    /// What each name stands for in the open file.
    globals: HashMap<String, SymbolId>,
    /// Every struct and enum, by the name it is shown with.
    types: HashMap<String, SymbolId>,
    built_in: BuiltIn,
    /// The items of each module.
    modules: Vec<HashMap<String, SymbolId>>,
}

/// `Self` as a type parameter of a trait. It leads to the name of the trait.
fn self_param(t: &TraitDecl) -> Ident {
    Ident::new(SELF, t.name.span)
}

/// The program with the type of each `impl` in place of its `Self`, if there is any.
fn without_self(program: &Program) -> Option<Program> {
    let has_it = |item: &Item| matches!(item, Item::Impl(i) if i.has_self_type);
    program.items.iter().any(has_it).then(|| {
        let mut program = program.clone();
        for item in &mut program.items {
            if let Item::Impl(i) = item {
                i.replace_self();
            }
        }
        program
    })
}

/// The functions that an `impl` gives to a type like `int`, by the name of that type.
type BuiltIn = HashMap<String, Vec<SymbolId>>;

impl Analysis {
    /// Reads one file by itself. What it imports isn't known.
    pub fn new(program: &Program) -> Analysis {
        let file = File {
            program,
            module: 0,
            imports: &[],
            has_bodies: true,
        };
        Analysis::of(&[file], &[])
    }

    /// Reads the files of a program. `paths` are the modules, as they are written in an import. Lints
    /// are only about the first file.
    fn of(files: &[File], paths: &[&str]) -> Analysis {
        let without_self: Vec<Option<Program>> =
            files.iter().map(|f| without_self(f.program)).collect();
        let programs = files.iter().zip(&without_self);
        let files = programs.map(|(file, new)| File {
            program: new.as_ref().unwrap_or(file.program),
            ..*file
        });
        let files = &files.collect::<Vec<_>>()[..];
        let mut walker = Walker {
            paths: paths.iter().map(|path| path.to_string()).collect(),
            ..Walker::default()
        };
        walker.declare(files);
        for (i, file) in files.iter().enumerate().filter(|(_, f)| f.has_bodies) {
            walker.in_file(i, file, |walker| {
                file.program.items.iter().for_each(|item| walker.item(item));
            });
        }
        walker.enter(0, 0);
        walker.report_unused();
        walker.report_slices();
        if let Some(open) = files.first() {
            walker.report_unused_imports(&open.program.imports);
        }
        walker.lints.sort_by_key(|l| (l.span.start, l.span.end));
        let may_end = walker.may_end(files);
        Analysis {
            symbols: walker.symbols,
            lints: walker.lints,
            probe: walker.probe,
            unresolved: walker.unresolved,
            unresolved_args: walker.unresolved_args,
            loops: walker.loops,
            called: walker.called,
            may_end,
            any_called: walker.any_called,
            held: walker.held,
            filled: walker.filled,
            taken_over: walker.taken_over,
            json_fields: walker.json_fields,
            lists: walker.lists,
            text_args: walker.text_args,
            text_copies: walker.text_copies,
            json_places: walker.json_places,
            json_whens: walker.json_whens,
            json_lists: walker.json_lists,
            comparisons: walker.comparisons,
            text_reads: walker.text_reads,
            lent_closures: walker.lent_closures,
            numbers: walker.numbers,
            values: walker.values,
            globals: walker.globals,
            types: walker.types,
            built_in: walker.built_in,
            modules: walker.modules,
        }
    }

    /// Reads the files of a project, with this text of the opened file.
    pub fn of_project(
        project: &Project,
        open: &Program,
        has_bodies: impl Fn(&LoadedFile) -> bool,
    ) -> Analysis {
        let files = project.files.iter().enumerate().map(|(i, file)| File {
            program: if i == 0 { open } else { &file.program },
            module: file.module,
            imports: &file.imports,
            has_bodies: has_bodies(file),
        });
        let paths: Vec<&str> = project.modules.iter().map(|m| m.path.as_str()).collect();
        Analysis::of(&files.collect::<Vec<_>>(), &paths)
    }

    /// The symbol whose name is written at this byte position.
    pub fn symbol_at(&self, pos: usize) -> Option<SymbolId> {
        let hit = |s: &Span| s.start <= pos && pos <= s.end;
        self.symbols
            .iter()
            .position(|s| hit(&s.span) || s.uses.iter().any(hit))
    }

    /// The smallest value around this part of the open file, and its type.
    pub fn value_around(&self, part: Span) -> Option<&(Span, Ty)> {
        let around = |(span, _): &&(Span, Ty)| span.start <= part.start && part.end <= span.end;
        let all = self.values.iter().rev().filter(around);
        all.min_by_key(|(span, _)| span.end - span.start)
    }

    /// The structs and enums that a type is about: `Client` for a `&[Client]?`. What is in the brackets
    /// of a generic type isn't included. For a function, it's what a call gives, or else what it takes.
    pub fn declared_in(&self, ty: &Ty) -> Vec<SymbolId> {
        let mut found = match ty {
            Ty::Named(name) | Ty::Generic(name, _) | Ty::TypeName(name, _) => {
                self.type_called(name).into_iter().collect()
            }
            Ty::List(inner)
            | Ty::Array(inner, _)
            | Ty::Range(inner)
            | Ty::Ref { inner, .. }
            | Ty::Opt(inner) => self.declared_in(inner),
            Ty::Map(key, value) => [self.declared_in(key), self.declared_in(value)].concat(),
            Ty::Fails(value, error) => self.first_declared_in([&**value, &**error]),
            Ty::Fn(f) => {
                let results = f.results.iter().map(|(_, ty, _)| ty);
                self.first_declared_in(results.chain(f.params.iter().map(|(_, ty, _)| ty)))
            }
            _ => Vec::new(),
        };
        let mut seen = HashSet::new();
        found.retain(|&id| seen.insert(id));
        found
    }

    /// The same, for the first of these types that has any.
    pub fn first_declared_in<'a>(&self, types: impl IntoIterator<Item = &'a Ty>) -> Vec<SymbolId> {
        let mut found = types.into_iter().map(|ty| self.declared_in(ty));
        found.find(|ids| !ids.is_empty()).unwrap_or_default()
    }

    /// What a name in the open file stands for. An imported name leads to the item itself.
    pub fn global(&self, name: &str) -> Option<SymbolId> {
        Some(self.target(self.named(name)?))
    }

    /// The same, but an imported name leads to its import.
    pub fn named(&self, name: &str) -> Option<SymbolId> {
        self.globals.get(name).copied()
    }

    /// The struct or enum that is shown with this name.
    pub fn type_called(&self, name: &str) -> Option<SymbolId> {
        self.types.get(name).copied()
    }

    /// An item of a module, which is a place in the list of modules. It can be a private one.
    pub fn item_in(&self, module: usize, name: &str) -> Option<SymbolId> {
        self.modules.get(module)?.get(name).copied()
    }

    /// The item that an imported name stands for. Every other name stands for itself.
    pub fn target(&self, id: SymbolId) -> SymbolId {
        target(&self.symbols, id)
    }

    /// The items that other modules can use, for the name of a module in the open file.
    pub fn items_of(&self, module: &str) -> Vec<SymbolId> {
        let origin = |&id: &SymbolId| self.symbols[id].origin.as_ref()?.module;
        let Some(module) = self.globals.get(module).and_then(origin) else {
            return Vec::new();
        };
        self.items_in(module)
    }

    /// The items that other modules can use, for a place in the list of modules.
    pub fn items_in(&self, module: usize) -> Vec<SymbolId> {
        let ids = self.modules[module].values().copied();
        let mut ids: Vec<SymbolId> = ids.filter(|&id| self.symbols[id].is_pub).collect();
        ids.sort_unstable();
        ids
    }

    /// True if the open file can use this field or function of a type.
    pub fn is_visible(&self, symbol: &Symbol) -> bool {
        // What an `impl` adds also needs its trait.
        is_visible(&self.symbols, symbol, 0) && symbol.of_trait.is_none_or(|id| self.can_name(id))
    }

    /// True if this item is declared in the module of the open file, or imported there.
    fn can_name(&self, id: SymbolId) -> bool {
        let item = &self.symbols[id];
        let mut imports = self.symbols.iter().filter(|s| s.file == 0);
        item.module == 0
            || imports.any(|s| {
                s.origin.as_ref().is_some_and(|origin| {
                    let has_all = origin.item.is_none() && origin.module == Some(item.module);
                    origin.target == Some(id) || has_all
                })
            })
    }

    /// Every function that has to have the same name as this one: it can be the one of a trait, and then
    /// there is one for each type with that trait. This one comes first. The same for a parameter.
    pub fn same_function(&self, id: SymbolId) -> Vec<SymbolId> {
        let mut found = vec![id];
        let mut next = 0;
        while let Some(&id) = found.get(next) {
            next += 1;
            let symbol = &self.symbols[id];
            if !matches!(symbol.kind, Kind::Method | Kind::Param) {
                continue;
            }
            let others = self.symbols.iter().enumerate();
            let others = others
                .filter(|(_, s)| s.stands_for.contains(&id))
                .map(|(id, _)| id);
            for id in symbol.stands_for.iter().copied().chain(others) {
                if !found.contains(&id) {
                    found.push(id);
                }
            }
        }
        found
    }

    /// True if the open file can write this type: all of it is built in, declared here or imported.
    pub fn can_write(&self, ty: &Ty) -> bool {
        let has_name = |name: &str| self.type_called(name).is_none_or(|id| self.can_name(id));
        let can = Cell::new(true);
        ty.map(&|part| {
            let fits = match part {
                Ty::Fn(function) => self.can_lend(function),
                // The constants in it can belong to another file.
                Ty::Array(_, Len::Written(_)) => false,
                _ => part.parts().is_none_or(|(name, _)| has_name(name)),
            };
            can.set(can.get() && fits);
            None
        });
        can.get()
    }

    /// True if every `from` in this type can be written. A `T` in a function can become a type that has
    /// nothing to lend, as in `fn(a: int) -> &str from a`, and the compiler refuses that.
    ///
    /// This follows `resolve` in `checker/decls.rs`.
    fn can_lend(&self, function: &FnTy) -> bool {
        let sources = |from: &str| -> Vec<Vec<String>> {
            let paths = from.trim_start().strip_prefix("from ").unwrap_or_default();
            let paths = paths.split(',').filter(|path| !path.is_empty());
            let parts = |path: &str| path.trim().split('.').map(String::from).collect();
            paths.map(parts).collect()
        };
        let can_keep = |holders: &[Ty], from: &str| {
            sources(from).iter().all(|path| {
                let source = self.lender(function, path);
                source.is_some_and(|source| self.can_keep(holders, &source))
            })
        };
        let params = function.params.iter().all(|(_, ty, from)| {
            // A borrow can only be stored behind a `&mut`.
            let mut stores = Vec::new();
            self.each_part(ty, &mut Vec::new(), &mut |part| match part {
                Ty::Ref { mutable, inner } => {
                    stores.extend(mutable.then(|| (**inner).clone()));
                    *mutable
                }
                _ => true,
            });
            let is_open = self.is_open(ty) && !matches!(ty, Ty::Ref { mutable: false, .. });
            from.is_empty() || (stores.is_empty() && is_open) || can_keep(&stores, from)
        });
        let mut results = function.results.iter();
        params && results.all(|(_, ty, from)| can_keep(std::slice::from_ref(ty), from))
    }

    /// The type of `s.text` after a `from`. None if this file can't write that.
    fn lender(&self, function: &FnTy, path: &[String]) -> Option<Ty> {
        let (name, fields) = path.split_first()?;
        let mut params = function.params.iter();
        let mut ty = params.find(|p| p.0.as_ref() == Some(name))?.1.clone();
        for (i, name) in fields.iter().enumerate() {
            let base = match &ty {
                Ty::Ref { inner, .. } if i == 0 => &**inner,
                Ty::Ref { .. } => return None,
                other => other,
            };
            let id = self.type_called(base.parts()?.0)?;
            let field = self.members(id).find(|m| m.name == *name)?;
            if !self.is_visible(field) {
                return None;
            }
            ty = field.ty.fill(&self.types_in(base));
        }
        Some(ty)
    }

    /// True if one of `holders` can keep a borrow of something in `source`.
    fn can_keep(&self, holders: &[Ty], source: &Ty) -> bool {
        let same_names = |ty: &Ty| {
            ty.map(&|ty| match ty {
                Ty::Named(name) if name == "int" => Some(Ty::named("i64")),
                Ty::Named(name) if name == "float" => Some(Ty::named("f64")),
                _ => None,
            })
        };
        let mut wanted = Vec::new();
        for holder in holders {
            self.each_part(holder, &mut Vec::new(), &mut |part| {
                match part {
                    Ty::Ref { .. } if *part == Ty::view() => wanted.push(Ty::view()),
                    Ty::Ref { inner, .. } => wanted.push(same_names(inner)),
                    _ => {}
                }
                true
            });
        }
        let mut lent = Vec::new();
        self.each_part(source, &mut Vec::new(), &mut |part| {
            if *part == Ty::named("str") {
                lent.push(Ty::view());
            }
            lent.push(same_names(part));
            true
        });
        if wanted.iter().any(|ty| lent.contains(ty)) {
            return true;
        }
        // With a `T` in it, the answer can be different for each version of a function.
        let is_open = |ty: &Ty| self.is_open(ty);
        let holds = |ty: &Ty| {
            let mut holds = false;
            self.each_part(ty, &mut Vec::new(), &mut |part| {
                holds |= matches!(part, Ty::Ref { .. });
                true
            });
            holds
        };
        let never = holders.iter().all(|ty| !is_open(ty) && !holds(ty));
        let is_certain = !is_open(source) && (!holders.iter().any(is_open) || !holds(source));
        !never && !is_certain
    }

    /// True if a type parameter is written in this type.
    fn is_open(&self, ty: &Ty) -> bool {
        let is_open = Cell::new(false);
        ty.map(&|part| {
            if let Ty::Named(name) = part {
                let is_type =
                    PRIMITIVES.contains(&name.as_str()) || self.type_called(name).is_some();
                is_open.set(is_open.get() || !is_type);
            }
            None
        });
        is_open.get()
    }

    /// True if comparing two values of this type meets a pointer, where only the place in memory counted before Kraken 0.7.
    /// A type with an `equals` decides by itself what counts.
    pub fn compares_a_pointer(&self, ty: &Ty) -> bool {
        let mut found = false;
        self.each_part(ty, &mut Vec::new(), &mut |part| {
            found |= is_place(part);
            !found && self.method_of(part, "equals").is_none()
        });
        found
    }

    /// Calls `look` for this type and for everything that a value of it leads to: its items, its
    /// fields, and what is behind a pointer. It goes no further where `look` gives false. A type can
    /// hold itself, so `seen` are the ones that were looked at already.
    fn each_part(&self, ty: &Ty, seen: &mut Vec<Ty>, look: &mut dyn FnMut(&Ty) -> bool) {
        if !look(ty) {
            return;
        }
        match ty {
            // Its text is a part of it, and not something behind it.
            Ty::Ref { .. } if *ty == Ty::view() => {}
            Ty::List(inner) | Ty::Array(inner, _) | Ty::Opt(inner) | Ty::Ref { inner, .. } => {
                self.each_part(inner, seen, look);
            }
            Ty::Map(a, b) | Ty::Fails(a, b) => {
                self.each_part(a, seen, look);
                self.each_part(b, seen, look);
            }
            // A generic type that holds a bigger version of itself never ends.
            Ty::Named(name) | Ty::Generic(name, _) if !seen.contains(ty) && seen.len() < 100 => {
                let Some(id) = self.type_called(name) else {
                    return;
                };
                seen.push(ty.clone());
                let types = self.types_in(ty);
                for member in self.members(id) {
                    let is_variant = member.kind == Kind::Variant;
                    let own = Some(&member.ty).filter(|_| !is_variant);
                    let parts = member.params.iter().map(|p| &p.1).filter(|_| is_variant);
                    for part in own.into_iter().chain(parts) {
                        self.each_part(&part.fill(&types), seen, look);
                    }
                }
            }
            _ => {}
        }
    }

    /// Fields of a struct or variants of an enum, in the order they were written.
    pub fn members(&self, parent: SymbolId) -> impl Iterator<Item = &Symbol> {
        let children = self.symbols[parent].children.iter();
        children
            .map(|&id| &self.symbols[id])
            .filter(|s| s.kind.is_member())
    }

    /// The functions that an `impl` adds to a type like `int`.
    pub fn methods_of_built_in(&self, ty: &Ty) -> impl Iterator<Item = &Symbol> {
        let all = built_in_name(ty).and_then(|name| self.built_in.get(name));
        all.into_iter().flatten().map(|&id| &self.symbols[id])
    }

    /// The functions written inside a struct, an enum or a trait, and the ones from every `impl`.
    pub fn methods(&self, parent: SymbolId) -> impl Iterator<Item = &Symbol> {
        let children = self.symbols[parent].children.iter();
        children
            .map(|&id| &self.symbols[id])
            .filter(|s| s.kind == Kind::Method)
    }

    /// The function called `name` that is written inside this type.
    pub fn method_of(&self, ty: &Ty, name: &str) -> Option<SymbolId> {
        let found = method_of(&self.symbols, &self.types, &self.built_in, ty, name)?;
        let of_trait = self.symbols[found].of_trait;
        (!is_method_of_letter(ty, name) || of_trait.is_none_or(|id| self.can_name(id))).then_some(found)
    }

    /// True if a value of this type closes itself when its owner goes away.
    pub fn closes(&self, ty: &Ty) -> bool {
        closes(&self.symbols, &self.types, ty, &mut Vec::new())
    }

    /// True if `.copy()` works on a value of this type. Not if it closes itself or holds a `&mut`, because
    /// there can only be one of those.
    pub fn can_copy(&self, ty: &Ty) -> bool {
        !is_one_only(&self.symbols, &self.types, ty, &mut Vec::new())
    }

    /// True for a module, or for a type of a module that couldn't be read.
    pub fn is_unread(&self, ty: &Ty) -> bool {
        is_unread(&self.symbols, &self.globals, &self.types, ty)
    }

    /// What the type parameters of a struct or enum are in this type: `T` is `int` in `Stack[int]`.
    pub fn types_in(&self, ty: &Ty) -> Types {
        types_in(&self.symbols, &self.types, ty)
    }

    /// The name of a type with its type parameters: `Stack[T]`.
    fn full_name(&self, id: SymbolId) -> String {
        let s = &self.symbols[id];
        format!("{}{}", s.shown, in_brackets(&s.type_params))
    }

    /// A one-line description of a symbol, written as Kraken code.
    pub fn describe(&self, id: SymbolId) -> String {
        let s = &self.symbols[id];
        // Nobody writes `pub` in a trait or an `impl`.
        let public = if s.is_pub && s.of_trait.is_none() {
            "pub "
        } else {
            ""
        };
        let typed = |word: &str| match s.ty {
            Ty::Unknown => format!("{word}{}", s.name),
            _ => format!("{word}{}: {}", s.name, s.ty),
        };
        match s.kind {
            Kind::Struct if self.symbols[id].is_union => format!("union {}", self.full_name(id)),
            Kind::Struct => format!("{public}struct {}", self.full_name(id)),
            Kind::Enum => format!("{public}enum {}", self.full_name(id)),
            Kind::Trait => format!("{public}trait {}", self.full_name(id)),
            Kind::Module | Kind::Import => s.origin.as_ref().map_or(String::new(), |origin| {
                let alias = match s.has_alias() {
                    true => format!(" as {}", s.name),
                    false => String::new(),
                };
                match &origin.item {
                    Some(item) => format!("import {item}{alias} from \"{}\"", origin.path),
                    None => format!("import \"{}\"{alias}", origin.path),
                }
            }),
            Kind::TypeParam => s.name.clone(),
            Kind::Variant => {
                let parent = s.parent.map_or(String::new(), |p| self.full_name(p));
                let fields = params_text(&s.params);
                if s.params.is_empty() {
                    format!("{parent}.{}", s.name)
                } else {
                    format!("{parent}.{}({fields})", s.name)
                }
            }
            Kind::Field => typed(public) + &s.with_default(),
            Kind::Fn | Kind::Method => format!("{public}{}", s.header),
            Kind::Const => match s.ty {
                Ty::Unknown => format!("{public}const {}", s.name),
                _ => format!("{public}const {}: {}", s.name, s.ty),
            },
            Kind::Param | Kind::Binding => typed("") + &s.with_default(),
            Kind::Let { mutable: true } => typed("let mut "),
            Kind::Let { mutable: false } => typed("let "),
        }
    }
}

/// `[K, V]`, or nothing if there are none.
pub fn in_brackets(names: &[String]) -> String {
    match names {
        [] => String::new(),
        _ => format!("[{}]", names.join(", ")),
    }
}

pub fn params_text(params: &[(Option<String>, Ty)]) -> String {
    params
        .iter()
        .map(|(name, ty)| match name {
            Some(name) => format!("{name}: {ty}"),
            None => ty.to_string(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The types of the parameters of a closure, and what it gives.
#[derive(Clone)]
struct KnownClosure {
    gets: Vec<Ty>,
    gives: Ty,
    /// Its own type, after it has been read. A part of it can be unknown.
    ty: Ty,
}

impl KnownClosure {
    fn new(gets: Vec<Ty>, gives: Ty) -> Self {
        Self {
            gets,
            gives,
            ty: Ty::Unknown,
        }
    }
}

/// What the body of a closure has said so far. The first type that is known counts, as in the checker. But a text in quotes
/// becomes a `str` if another place in the closure gives one.
#[derive(Default)]
struct SaidByClosure {
    /// The type of a `return` with a value.
    gives: Option<Ty>,
    /// The type of a `fail`, or the error of a `try`.
    fails: Option<Ty>,
}

/// Whether a closure that has given the type `found` in one place gives a `str` because of the type `ty` in another one. The
/// checker has the same function.
fn becomes_own_text(found: &Ty, ty: &Ty) -> bool {
    *found == Ty::view() && *ty == Ty::named("str")
}

/// Writes down a type, unless there is one that is known already.
fn note_first(place: &mut Option<Ty>, ty: &Ty) {
    if !place
        .as_ref()
        .is_some_and(|found| found.is_known() && !becomes_own_text(found, ty))
    {
        *place = Some(ty.settled());
    }
}

/// How a function is allowed to finish, and with which types.
#[derive(Default, Clone)]
struct FnContext {
    returns_value: bool,
    can_fail: bool,
    result: Ty,
    error: Ty,
    body: Span,
    /// The calls to `os.exit` that were found so far.
    ends: Vec<Span>,
    /// True in `auto fn close(self)`, where `self` is closing already.
    is_auto: bool,
}

/// A variable or a field of one: `self.pos` is `self`, and then `pos`.
type Place = (SymbolId, Vec<String>);

/// What a function does with positions in a text, to find the slices that can cut a character in half.
#[derive(Default)]
struct Positions {
    /// What moves by a fixed number of bytes: the `i` in `i += 1`, in `for i in 0..n` or in `for i, b in text.bytes()`.
    steps: HashSet<Place>,
    /// What each call so far was given, and for `text.byte(i + 1)`, how far after `i` it looked. A call
    /// that gets the text and the position can look at the character there, so what comes after it can
    /// be right.
    calls: Vec<(Vec<Place>, Option<i128>)>,
    /// Texts that were given to something that returns a `bool`, such as `is_ascii(text)`.
    checked: Vec<Place>,
    slices: Vec<Slice>,
    /// The texts behind the variables that were made with `text.bytes()`.
    bytes: HashMap<SymbolId, Vec<Place>>,
}

/// A part of a text with an end that only depends on its start, such as `text[i..i + 1]`.
struct Slice {
    span: Span,
    /// What its start depends on.
    start: Vec<Place>,
    /// The text, if it's a parameter.
    param: Option<SymbolId>,
    /// The same with `.slice()`.
    edits: Vec<(Span, String)>,
}

/// An argument of a call.
#[derive(Clone)]
struct Arg {
    /// The type in the declaration, which can mention type parameters.
    written: Ty,
    actual: Ty,
    /// True for a literal, which fits several types.
    literal: bool,
    /// True for a text in quotes, or a list or map of them. Each one is a `str` where that is needed.
    quoted: bool,
    /// True if a literal decided a type parameter inside it, as in `id(1)`.
    guess: bool,
    /// For the name of a generic function: its type parameters, and its type with those in it.
    function: Option<(Vec<String>, Ty)>,
    is_closure: bool,
}

impl Arg {
    /// True if this is a closure that decides what the type parameter `param` is, but its type isn't known here.
    fn hides(&self, param: &str) -> bool {
        let is_unknown =
            |ty: &Ty| matches!(ty, Ty::Named(name) if name == param).then_some(Ty::Unknown);
        wanted_function(&self.written).is_some()
            && !self.actual.is_known()
            && self.written.map(&is_unknown) != self.written
            && !self.says_nothing(param)
    }

    /// True if the type parameter `param` is a part of the type of this argument, as in `&[T]`.
    fn has_inside(&self, param: &str) -> bool {
        let is_unknown = |ty: &Ty| matches!(ty, Ty::Named(name) if name == param).then_some(Ty::Unknown);
        !matches!(self.written, Ty::Named(_)) && self.written.map(&is_unknown) != self.written
    }

    /// True if this is a function that says that the type parameter `param` is nothing: it never fails, or gives nothing. A
    /// list of functions says it too. This follows `nothing` in the checker.
    fn says_nothing(&self, param: &str) -> bool {
        fn is_said(written: &Ty, actual: &Ty, param: &str) -> bool {
            match (written, actual) {
                (
                    Ty::Ref { inner, .. } | Ty::Opt(inner),
                    Ty::Ref { inner: actual, .. } | Ty::Opt(actual),
                )
                | (
                    Ty::List(inner) | Ty::Array(inner, _),
                    Ty::List(actual) | Ty::Array(actual, _),
                ) => is_said(inner, actual, param),
                (Ty::Ref { inner, .. } | Ty::Opt(inner), _) => is_said(inner, actual, param),
                (Ty::Fn(written), Ty::Fn(actual)) => written.results.iter().any(|(word, ty, _)| {
                    let has = actual.results.iter().any(|(other, _, _)| other == word);
                    matches!(ty, Ty::Named(name) if name == param) && !has
                }),
                _ => false,
            }
        }
        is_said(&self.written, &self.actual, param)
    }

    /// Goes on with an argument that is a generic function itself: `map(&xs, first)`. What is known
    /// of the type it needs tells which version it is, and that version tells the rest. This follows
    /// `solve_with_function` in the checker. `all` also has the type parameters that aren't found.
    fn fit_function(&self, params: &[String], all: &Types, found: &mut Types) {
        if self.is_closure {
            self.written.fit(&self.actual, params, found);
        }
        let (Some((own, given)), Ty::Fn(wanted)) = (&self.function, &self.written) else {
            return;
        };
        let Ty::Fn(f) = given else { return };
        let mut own_found = Types::new();
        for (part, wanted) in f.types().zip(wanted.types()) {
            let wanted = wanted.fill(all);
            if wanted.is_known() {
                part.fit(&wanted, own, &mut own_found);
            }
        }
        if own.iter().all(|p| own_found.contains_key(p)) {
            self.written.fit(&given.fill(&own_found), params, found);
        }
    }
}

/// A call to generic code. It is kept, because the type expected of its result is only known later.
#[derive(Clone)]
struct GenericCall {
    params: Vec<String>,
    /// What the type before the dot and the types in brackets say.
    known: Types,
    /// What a type parameter is if nothing else says it, as in `fn parse[T = Json]`.
    defaults: Types,
    args: Vec<Arg>,
    result: Ty,
}

/// Something that compares two values.
#[derive(Debug, Clone)]
pub struct Comparison {
    /// `==`, `!=`, `contains` or `index_of`.
    pub op: &'static str,
    pub span: Span,
    /// The two sides, if both are pointers themselves. Not for text and parts of lists.
    pub sides: Option<[Span; 2]>,
    /// The type of the values.
    pub ty: Ty,
}

/// The type whose `equals` decides whether two of these are the same.
fn compared(ty: &Ty) -> Option<&Ty> {
    match ty {
        Ty::List(item) | Ty::Array(item, _) | Ty::Opt(item) => compared(item),
        Ty::Ref { inner, .. } => compared(inner),
        _ => Some(ty),
    }
}

/// True for a pointer where `==` compared the places before Kraken 0.7: not for a `&str` and a `&[T]`.
fn is_place(ty: &Ty) -> bool {
    let Ty::Ref { mutable, inner } = ty else { return false };
    *mutable || **inner != Ty::named("str") && !matches!(**inner, Ty::List(_))
}

/// What a call stands before, as in the checker.
#[derive(Clone, Copy, PartialEq)]
enum Before {
    Nothing,
    TryOrElse,
    /// An `else` without a name. After a call that can fail, it never comes after an optional.
    OnlyElse,
}

impl GenericCall {
    /// Works out what the type parameters are, and whether a literal decided one of them. The order
    /// is the same as in `solve` in the checker: arguments, then the expected type, then literals.
    fn solve(&self, known: &Types, expected: Option<&Ty>) -> (Types, bool) {
        let mut found = known.clone();
        let (literals, others): (Vec<&Arg>, Vec<&Arg>) = self
            .args
            .iter()
            .filter(|a| !a.is_closure)
            .partition(|a| a.literal || a.guess);
        for arg in others {
            arg.written.fit(&arg.actual, &self.params, &mut found);
        }
        if let Some(ty) = expected {
            let filled = self.inside_optional(ty);
            self.value().fit(filled, &self.params, &mut found);
            self.fit_nothing(filled, &mut found);
            if !ty.is_known() {
                // The expected type could decide the rest, so a literal would only be a guess.
                return (found, false);
            }
        }
        let before = found.len();
        for arg in literals {
            arg.written.fit(&arg.actual, &self.params, &mut found);
        }
        let guessed = found.len() > before;
        self.numbers_are_values(known, &mut found);
        for arg in &self.args {
            if self.params.iter().any(|p| !found.contains_key(p)) {
                arg.fit_function(&self.params, &self.all(&found), &mut found);
            }
        }
        (found, guessed)
    }

    /// In `first(n, 1)` with `n: &int`, `T` is `int`. This follows the function with the same name in the checker.
    fn numbers_are_values(&self, known: &Types, found: &mut Types) {
        for arg in &self.args {
            let Ty::Named(name) = &arg.written else { continue };
            if !self.params.contains(name) || known.contains_key(name) || self.args.iter().any(|arg| arg.has_inside(name)) {
                continue;
            }
            let number = found.get(name).and_then(Ty::number_behind).cloned();
            if let Some(number) = number.filter(|number| arg.actual == *number || arg.actual.is_literal_of(number)) {
                found.insert(name.clone(), number);
            }
        }
    }

    /// For a function as a value: if the type `expected` gives nothing or can't fail, the type parameter in that place is
    /// nothing. This follows `fill_from_type` in the checker.
    fn fit_nothing(&self, expected: &Ty, found: &mut Types) {
        let (Ty::Fn(own), Ty::Fn(expected), true) = (&self.result, expected, self.args.is_empty())
        else {
            return;
        };
        let has = |word: &str| {
            expected
                .results
                .iter()
                .any(|(other, ty, _)| *other == word && *ty != Ty::Void)
        };
        for (word, ty, _) in &own.results {
            if let Ty::Named(param) = ty
                && self.params.contains(param)
                && !has(word)
            {
                found.entry(param.clone()).or_insert(Ty::Void);
            }
        }
    }

    /// The type of the result if nothing goes wrong. `try` and `else` take the error away.
    fn value(&self) -> &Ty {
        match &self.result {
            Ty::Fails(ok, _) => ok,
            other => other,
        }
    }

    /// The part of the expected type that the result fills: the `Box[u8]` in `Box[u8]?` tells what
    /// the `T` in `Box[T]` is. A plain `T` can be the whole type. The checker has the same function.
    fn inside_optional<'t>(&self, mut expected: &'t Ty) -> &'t Ty {
        if !matches!(self.value(), Ty::Named(_) | Ty::Opt(_)) {
            while let Ty::Opt(inner) = expected {
                expected = inner;
            }
        }
        expected
    }

    /// Like `solve`. If the result can't have the expected type that way, it also tries to start from
    /// the expected type. This follows `solve_for_result` in the checker.
    fn types(&self, expected: Option<&Ty>, before: Before) -> (Types, bool) {
        let (mut found, guessed) = self.types_without_defaults(expected, before);
        let before = found.len();
        // Unless the expected type can still decide it.
        if expected.is_none_or(Ty::is_known) {
            for (param, ty) in &self.defaults {
                if !self.args.iter().any(|arg| arg.hides(param)) {
                    found.entry(param.clone()).or_insert_with(|| ty.clone());
                }
            }
        }
        let has_default = found.len() > before;
        (found, guessed || has_default)
    }

    fn types_without_defaults(&self, expected: Option<&Ty>, before: Before) -> (Types, bool) {
        let Some(expected) = expected.filter(|ty| ty.is_known()) else {
            return self.solve(&self.known, expected);
        };
        let is_complete = |types: &Types| self.params.iter().all(|p| types.contains_key(p));
        let result = |types: &Types| match self.fill(self.value(), types) {
            Ty::Opt(inner) if before != Before::Nothing => *inner,
            ty => ty,
        };
        let fits = |types: &Types| expected.accepts(&result(types));
        if before != Before::Nothing {
            let alone = self.solve(&self.known, None);
            if is_complete(&alone.0) && fits(&alone.0) {
                return alone;
            }
        }
        let expected = match expected {
            Ty::Opt(inner)
                if before == Before::OnlyElse
                    && matches!(self.result, Ty::Fails(..))
                    && !matches!(**inner, Ty::Opt(_)) =>
            {
                inner
            }
            _ => expected,
        };
        let first = self.solve(&self.known, Some(expected));
        if fits(&first.0) {
            return first;
        }
        let mut other = self.known.clone();
        let filled = self.inside_optional(expected);
        self.value().fit(filled, &self.params, &mut other);
        let other = self.solve(&other, None);
        if !is_complete(&other.0) || !fits(&other.0) {
            return first;
        }
        let mut has_copies = false;
        let args_fit = self.args.iter().all(|a| {
            let wanted = self.fill(&a.written, &other.0);
            let is_own = || wanted.accepts(&a.actual.map(&|ty| (*ty == Ty::view()).then(|| Ty::named("str"))));
            if a.literal || wanted.accepts(&a.actual) || a.quoted && is_own() {
                return true;
            }
            has_copies = true;
            wanted.takes(&a.actual)
        });
        if args_fit && !(has_copies && expected.takes(&result(&first.0))) {
            other
        } else {
            first
        }
    }

    /// Puts these types in `ty`. A type parameter that isn't worked out becomes unknown.
    fn fill(&self, ty: &Ty, types: &Types) -> Ty {
        ty.fill(&self.all(types))
    }

    fn all(&self, types: &Types) -> Types {
        let mut all = types.clone();
        for param in &self.params {
            let of_param = Types::from([(param.clone(), Ty::Unknown)]);
            let mut telling = self
                .args
                .iter()
                .filter(|arg| arg.written.fill(&of_param) != arg.written)
                .peekable();
            let is_nothing = telling.peek().is_some() && telling.all(|arg| arg.says_nothing(param));
            all.entry(param.clone())
                .or_insert(if is_nothing { Ty::Void } else { Ty::Unknown });
        }
        all
    }
}

#[derive(Default)]
struct Walker {
    symbols: Vec<Symbol>,
    lints: Vec<Lint>,
    /// The file that is being read, and its module.
    file: usize,
    module: usize,
    /// How each module is written in an import. Empty if only one file is read.
    paths: Vec<String>,
    /// The items of each module.
    modules: Vec<HashMap<String, SymbolId>>,
    /// The imported names of each file.
    imported: Vec<HashMap<String, SymbolId>>,
    /// What each name stands for in this file: the items of its module, and what it imports.
    globals: HashMap<String, SymbolId>,
    /// Every struct and enum, by the name it is shown with.
    types: HashMap<String, SymbolId>,
    built_in: BuiltIn,
    scopes: Vec<HashMap<String, SymbolId>>,
    /// End of each open block, innermost last.
    block_ends: Vec<usize>,
    function: FnContext,
    /// What the calls around them know of the closures, by their places.
    closures: HashMap<Span, KnownClosure>,
    /// In a closure, what its body has said so far.
    said: Option<SaidByClosure>,
    /// The calls of `map`, and of `filter` after them, which give new values.
    new_items: HashSet<Span>,
    /// Variables that an enclosing `for` loop is reading.
    looped: Vec<SymbolId>,
    probe: Option<Probe>,
    unresolved: Vec<Ident>,
    unresolved_args: Vec<(SymbolId, Ident)>,
    loops: Vec<(Option<SymbolId>, Span)>,
    called: Vec<(SymbolId, Span)>,
    any_called: Vec<Span>,
    held: HashMap<SymbolId, SymbolId>,
    /// Names that can't be left out, because something is written after them or in place of them.
    needed: HashSet<SymbolId>,
    /// See `Analysis`.
    numbers: HashMap<SymbolId, Span>,
    /// The `x` in `for x in &mut list`. The compiler doesn't let such a pointer move to another variable.
    cannot_move: HashSet<SymbolId>,
    /// The parameters of each function, without `self`.
    params_of: HashMap<SymbolId, Vec<SymbolId>>,
    /// The functions that have a body. In a trait, not all of them do.
    with_body: HashSet<SymbolId>,
    /// Every parameter, by its file and where its name starts.
    params_at: HashMap<(usize, usize), SymbolId>,
    /// The type parameters that can be used here, innermost last.
    type_params: Vec<SymbolId>,
    filled: HashMap<usize, Types>,
    taken_over: HashSet<usize>,
    json_fields: Vec<(SymbolId, Span)>,
    lists: Vec<(Span, &'static str)>,
    text_args: Vec<TextArg>,
    text_copies: Vec<Span>,
    json_places: Vec<(Span, JsonPlace)>,
    json_whens: Vec<(Span, bool)>,
    json_lists: Vec<(Span, &'static str)>,
    comparisons: Vec<Comparison>,
    text_reads: Vec<Span>,
    lent_closures: Vec<Span>,
    /// True in `expect_to_read`.
    is_reading: bool,
    /// Inside the argument of a parameter `x: T`, where the argument can be what decides the `T`.
    decides_param: bool,
    /// The generic calls so far, by where the name starts.
    calls: HashMap<usize, GenericCall>,
    /// True once a literal decided a type parameter.
    guessed: bool,
    values: Vec<(Span, Ty)>,
    positions: Positions,
    /// The slices that can cut a character in half, unless the text only has ASCII in it.
    slices: Vec<Slice>,
    /// Variables with a text, or with a list of them, that only has ASCII in it.
    ascii: HashSet<SymbolId>,
    /// For each parameter that was given a value: true if every one only has ASCII in it.
    given_ascii: HashMap<SymbolId, bool>,
    /// Functions that are used as a value, so they can be called with anything.
    passed_on: HashSet<SymbolId>,
    /// True if the opened file contains at least one top-level `test` block.
    has_tests: bool,
}

impl Walker {
    // --- reporting ---

    fn report(&mut self, severity: Severity, rule: &'static str, message: String, span: Span) {
        self.lints.push(Lint {
            rule,
            severity,
            code: None,
            message,
            span,
            labels: Vec::new(),
            help: None,
            fix: None,
            more: Vec::new(),
            unused: false,
            notes: Vec::new(),
        });
    }

    fn error(&mut self, rule: &'static str, message: impl Into<String>, span: Span) {
        self.report(Severity::Error, rule, message.into(), span);
    }

    fn warn(&mut self, rule: &'static str, message: impl Into<String>, span: Span) {
        self.report(Severity::Warning, rule, message.into(), span);
    }

    /// Adds advice to the lint that was just reported.
    fn help(&mut self, text: impl Into<String>) {
        if let Some(lint) = self.lints.last_mut() {
            lint.help = Some(text.into());
        }
    }

    fn note(&mut self, text: impl Into<String>) {
        if let Some(lint) = self.lints.last_mut() {
            lint.notes.push(text.into());
        }
    }

    fn fix(&mut self, title: impl Into<String>, safe: bool, edits: Vec<(Span, String)>) {
        if let Some(lint) = self.lints.last_mut() {
            lint.fix = Some(Fix {
                title: title.into(),
                safe,
                edits,
            });
        }
    }

    // --- symbols ---

    fn add(&mut self, name: &Ident, kind: Kind, full: Span, ty: Ty) -> SymbolId {
        let visible = Span::new(full.end, self.block_ends.last().copied().unwrap_or(0));
        self.symbols.push(Symbol {
            name: name.name.clone(),
            old_name: None,
            shown: name.name.clone(),
            kind,
            file: self.file,
            module: self.module,
            span: name.span,
            full,
            parent: None,
            children: Vec::new(),
            ty,
            params: Vec::new(),
            receiver: None,
            header: String::new(),
            results: Vec::new(),
            value: Ty::Unknown,
            type_params: Vec::new(),
            type_defaults: Types::new(),
            default: None,
            is_pub: false,
            is_auto: false,
            is_for_json: false,
            is_for_maps: false,
            is_c: false,
            is_union: false,
            of_trait: None,
            stands_for: Vec::new(),
            limits: Vec::new(),
            origin: None,
            uses: Vec::new(),
            visible,
            reads: 0,
            writes: 0,
            changed: false,
            from_new: false,
        });
        self.symbols.len() - 1
    }

    fn declare_local(&mut self, name: &Ident, kind: Kind, full: Span, ty: Ty) -> SymbolId {
        let id = self.add(name, kind, full, ty);
        if name.name != "_"
            && let Some(scope) = self.scopes.last_mut()
        {
            scope.insert(name.name.clone(), id);
        }
        self.check_case(id, false);
        id
    }

    fn lookup(&self, name: &str) -> Option<SymbolId> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name))
            .or_else(|| self.globals.get(name))
            .copied()
    }

    fn use_symbol(&mut self, id: SymbolId, span: Span) {
        self.symbols[id].uses.push(span);
        self.symbols[id].reads += 1;
        if self.module == 0 {
            self.used_by_json(id);
        }
    }

    /// JSON loops over the value in a `ListOf` or an `ObjectOf`, and calls `new` and `is_empty` because of an `OmitEmpty`.
    /// There is no name in the program for that. It may be any type, so these functions of none are unused.
    fn used_by_json(&mut self, id: SymbolId) {
        let item = self.symbols[id].origin.as_ref().and_then(|origin| origin.target).unwrap_or(id);
        let is_called: fn(&Symbol) -> bool = match self.symbols[item].name.as_str() {
            "ListOf" | "ObjectOf" => Symbol::is_next,
            "OmitEmpty" => Symbol::is_about_empty,
            _ => return,
        };
        if self.paths.get(self.symbols[item].module).is_some_and(|path| path == "std/json") {
            self.symbols.iter_mut().filter(|s| is_called(s)).for_each(|s| s.reads += 1);
        }
    }

    fn member(&self, parent: SymbolId, name: &str) -> Option<SymbolId> {
        let mut members = self.members(parent).into_iter();
        members.find(|&id| self.symbols[id].name == name)
    }

    fn members(&self, parent: SymbolId) -> Vec<SymbolId> {
        let children = self.symbols[parent].children.iter().copied();
        children
            .filter(|&id| self.symbols[id].kind.is_member())
            .collect()
    }

    fn method_of(&self, ty: &Ty, name: &str) -> Option<SymbolId> {
        if let Some(param) = self.type_param_of(ty.target()) {
            let limits = self.symbols[param].limits.iter();
            return limits
                .copied()
                .find_map(|of_trait| self.member_function(of_trait, name));
        }
        let found = method_of(&self.symbols, &self.types, &self.built_in, ty, name)?;
        (!is_method_of_letter(ty, name) || self.sees_trait_of(found)).then_some(found)
    }

    /// True if this file has the trait that a function comes from.
    fn sees_trait_of(&self, function: SymbolId) -> bool {
        let Some(of_trait) = self.symbols[function].of_trait else {
            return true;
        };
        let module = self.symbols[of_trait].module;
        module == self.module
            || self.imported.get(self.file).is_some_and(|imported| {
                imported.values().any(|&id| {
                    let origin = self.symbols[id].origin.as_ref();
                    origin.is_some_and(|origin| match origin.item {
                        Some(_) => origin.target == Some(of_trait),
                        None => origin.module == Some(module),
                    })
                })
            })
    }

    /// The function in `User.new`. A trait can have one with the name of a variant, and `Light.Red` is the variant. And
    /// `int.max` is the constant.
    fn function_of_type(&self, ty: &Ty, name: &str) -> Option<SymbolId> {
        let of_language = built_in_name(ty).map(built_in_members);
        if of_language.is_some_and(|names| names.iter().any(|known| known == name)) {
            return None;
        }
        let variant = self
            .global_of(ty.target(), Kind::Enum)
            .and_then(|id| self.member(id, name));
        self.method_of(ty, name).filter(|_| variant.is_none())
    }

    fn global_of(&self, ty: &Ty, kind: Kind) -> Option<SymbolId> {
        let id = *self.types.get(ty.parts()?.0)?;
        (self.symbols[id].kind == kind).then_some(id)
    }

    /// Types are written `LikeThis`, everything else `like_this`.
    fn check_case(&mut self, id: SymbolId, is_type: bool) {
        let name = self.symbols[id].name.clone();
        let bare = name.trim_start_matches('_');
        let good = if is_type {
            bare.starts_with(|c: char| c.is_ascii_uppercase()) && !bare.contains('_')
        } else {
            !bare.contains(|c: char| c.is_ascii_uppercase())
        };
        if good || bare.is_empty() {
            return;
        }
        let better = if is_type {
            to_camel(&name)
        } else {
            to_snake(&name)
        };
        let what = match self.symbols[id].kind {
            Kind::Struct => "struct",
            Kind::Enum => "enum",
            Kind::Trait => "trait",
            Kind::Variant => "variant",
            Kind::Field => "field",
            Kind::Fn => "function",
            Kind::Const => "constant",
            Kind::Method => "method",
            Kind::TypeParam => "type parameter",
            Kind::Param => "parameter",
            Kind::Module => "module",
            Kind::Import if is_type => "type",
            Kind::Import => "function",
            _ => "variable",
        };
        let style = if is_type { "`LikeThis`" } else { "`like_this`" };
        let span = self.symbols[id].span;
        self.warn("naming", format!("{what} names are written {style}"), span);
        self.help(format!("rename it to `{better}`"));
    }

    // --- items ---

    /// Makes the names of this file the ones that can be used.
    fn enter(&mut self, file: usize, module: usize) {
        self.file = file;
        self.module = module;
        self.globals = self.imported[file].clone();
        let items = self.modules[module].iter();
        self.globals
            .extend(items.map(|(name, id)| (name.clone(), *id)));
    }

    /// Reads a part of one file. Only the lints about the open file are kept.
    fn in_file(&mut self, i: usize, file: &File, read: impl FnOnce(&mut Walker)) {
        self.enter(i, file.module);
        let before = self.lints.len();
        read(self);
        if i > 0 {
            self.lints.truncate(before);
        }
    }

    /// Adds everything that the files declare. A type can be used before the place it is written, and
    /// in other files, so this first adds all the names.
    fn declare(&mut self, files: &[File]) {
        self.has_tests = files
            .first()
            .is_some_and(|f| f.program.items.iter().any(|i| matches!(i, Item::Test(_))));
        self.modules = vec![HashMap::new(); self.paths.len().max(1)];
        self.imported = vec![HashMap::new(); files.len()];
        for (i, file) in files.iter().enumerate() {
            self.in_file(i, file, |walker| {
                walker.declare_imports(&file.program.imports, file.imports);
            });
        }
        let mut ids = Vec::new();
        let has_name = |item: &&Item| !matches!(item, Item::Test(_) | Item::Impl(_));
        for (i, file) in files.iter().enumerate() {
            self.in_file(i, file, |walker| {
                let items = with_c_items(&file.program.items).filter(has_name);
                ids.extend(items.map(|item| walker.declare_name(item)));
            });
        }
        for id in 0..self.symbols.len() {
            if let Some(origin) = &self.symbols[id].origin
                && let (Some(module), Some(item)) = (origin.module, &origin.item)
            {
                let target = self.modules[module].get(item).copied();
                if let Some(origin) = &mut self.symbols[id].origin {
                    origin.target = target;
                }
            }
        }
        self.know_language_traits(files);
        for &id in &ids {
            let shown = self.shown(id);
            let symbol = &mut self.symbols[id];
            if matches!(symbol.kind, Kind::Struct | Kind::Enum) {
                symbol.ty = Ty::TypeName(shown.clone(), Vec::new());
                self.types.entry(shown.clone()).or_insert(id);
            }
            symbol.shown = shown;
        }
        let mut const_items: Vec<(usize, usize, SymbolId, &ConstDecl)> = Vec::new();
        let mut ids_iter = ids.into_iter();
        for (i, file) in files.iter().enumerate() {
            self.in_file(i, file, |walker| {
                let items = with_c_items(&file.program.items).filter(has_name);
                for (item, id) in items.zip(ids_iter.by_ref()) {
                    walker.declare_parts(item, id);
                    if let Item::Const(c) = item
                        && c.ty.is_none()
                    {
                        const_items.push((i, file.module, id, c));
                    }
                }
            });
        }
        // What a type has itself comes first, so this comes after all types.
        for (i, file) in files.iter().enumerate() {
            self.in_file(i, file, |walker| {
                for item in &file.program.items {
                    if let Item::Impl(decl) = item {
                        walker.declare_impl(decl);
                    }
                }
            });
        }
        // Infer untyped constant types (fixed-point so forward and cross-module references resolve).
        for _ in 0..const_items.len().min(16) {
            let mut changed = false;
            for &(i, module, id, c) in &const_items {
                if self.symbols[id].ty.is_known() {
                    continue;
                }
                self.enter(i, module);
                let Some(value) = &c.value else { continue };
                let inferred = self.const_expr_ty(value).settled();
                if inferred.is_known() {
                    self.symbols[id].ty = inferred;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Every file knows the traits of the language, such as `Debug`, if it has nothing else with that name.
    fn know_language_traits(&mut self, files: &[File]) {
        let Some(module) = self.paths.iter().position(|path| path == LANGUAGE_MODULE) else {
            return;
        };
        for name in LANGUAGE_TRAITS {
            let Some(&id) = self.modules[module].get(name) else {
                continue;
            };
            for (file, imported) in files.iter().zip(&mut self.imported) {
                if !self.modules[file.module].contains_key(name) {
                    imported.entry(name.to_string()).or_insert(id);
                }
            }
        }
    }

    /// How the open file writes the name of an item.
    fn shown(&self, id: SymbolId) -> String {
        let Symbol { name, module, .. } = &self.symbols[id];
        if *module == 0
            || self
                .paths
                .get(*module)
                .is_some_and(|path| path == LANGUAGE_MODULE)
        {
            return name.clone();
        }
        // The open file is declared first, so its imports come before every other symbol.
        let imports = || self.symbols.iter().take_while(|s| s.file == 0);
        let origin = |s: &Symbol| s.origin.clone();
        let itself = imports().find(|s| origin(s).is_some_and(|o| o.target == Some(id)));
        if let Some(import) = itself {
            return import.name.clone();
        }
        let is_module = |s: &&Symbol| {
            s.kind == Kind::Module && origin(s).is_some_and(|o| o.module == Some(*module))
        };
        if let Some(import) = imports().find(is_module) {
            return format!("{}.{name}", import.name);
        }
        // It isn't imported here. The quotes tell it apart from a module that is, under this name.
        let path = &self.paths[*module];
        match imports().any(|s| s.name == *path) {
            true => format!("\"{path}\".{name}"),
            false => format!("{path}.{name}"),
        }
    }

    /// The names that the imports of a file add.
    fn declare_imports(&mut self, imports: &[Import], modules: &[Option<usize>]) {
        for (i, import) in imports.iter().enumerate() {
            let path = &import.path;
            let origin = |item: Option<&Ident>| Origin {
                path: path.name.clone(),
                item: item.map(|item| item.name.clone()),
                end: item.map_or(path.span.end, |item| item.span.end),
                module: modules.get(i).copied().flatten(),
                target: None,
            };
            match &import.kind {
                ImportKind::Module { alias } => {
                    // `import "net/http"` adds `http`, which is written inside the quotes.
                    let name = path.name.rsplit('/').next().unwrap_or_default();
                    let mut span = path.span;
                    if span.end - span.start == path.name.len() + 2 {
                        span = Span::new(span.end - 1 - name.len(), span.end - 1);
                    }
                    let own = Ident::new(name, span);
                    let local = alias.as_ref().unwrap_or(&own);
                    let ty = Ty::Module(local.name.clone());
                    let id = self.add(local, Kind::Module, import.span, ty);
                    self.declare_import(id, origin(None));
                    if alias.is_some() {
                        self.check_case(id, false);
                    }
                }
                ImportKind::Names { names, .. } => {
                    for name in names {
                        let local = name.local();
                        let full = name.name.span.merge(local.span);
                        let ty = Ty::TypeName(local.name.clone(), Vec::new());
                        let id = self.add(local, Kind::Import, full, ty);
                        self.declare_import(id, origin(Some(&name.name)));
                        if name.alias.is_some()
                            && name.name.name.chars().any(|c| c.is_ascii_lowercase())
                        {
                            let is_upper = |c: char| c.is_ascii_uppercase();
                            self.check_case(id, name.name.name.starts_with(is_upper));
                        }
                    }
                }
            }
        }
    }

    fn declare_import(&mut self, id: SymbolId, origin: Origin) {
        let symbol = &mut self.symbols[id];
        symbol.origin = Some(origin);
        let imported = &mut self.imported[self.file];
        imported.entry(symbol.name.clone()).or_insert(id);
    }

    fn declare_name(&mut self, item: &Item) -> SymbolId {
        let (name, kind, full, is_pub) = match item {
            Item::Struct(s) => (&s.name, Kind::Struct, s.span, s.is_pub),
            Item::Enum(e) => (&e.name, Kind::Enum, e.span, e.is_pub),
            Item::Fn(f) => (&f.name, Kind::Fn, f.span, f.is_pub),
            Item::Const(c) => (&c.name, Kind::Const, c.span, c.is_pub),
            Item::Trait(t) => (&t.name, Kind::Trait, t.span, t.is_pub),
            Item::Impl(_) | Item::Test(_) | Item::Extern(_) => unreachable!("skipped in declare"),
        };
        let is_c = match item {
            Item::Struct(s) => s.c.is_some(),
            Item::Fn(f) => f.is_c,
            Item::Const(c) => c.value.is_none(),
            _ => false,
        };
        let id = self.add(name, kind, full, Ty::Unknown);
        self.symbols[id].is_pub = is_pub;
        self.symbols[id].is_c = is_c;
        self.symbols[id].is_union = matches!(item, Item::Struct(s) if s.c.as_ref().is_some_and(|c| c.is_union));
        let items = &mut self.modules[self.module];
        items.entry(name.name.clone()).or_insert(id);
        if kind != Kind::Const && !is_c {
            self.check_case(id, kind != Kind::Fn);
        }
        id
    }

    /// The fields, variants, functions and type parameters of an item.
    fn declare_parts(&mut self, item: &Item, id: SymbolId) {
        if let Item::Const(c) = item {
            if let Some(ty) = &c.ty {
                self.symbols[id].ty = self.ty(ty);
            }
            return;
        }
        if let Item::Trait(t) = item {
            let of_self = self.add(
                &self_param(t),
                Kind::TypeParam,
                t.name.span,
                Ty::named(SELF),
            );
            self.symbols[of_self].parent = Some(id);
            self.symbols[of_self].visible = t.span;
            self.symbols[of_self].limits = vec![id];
            // Nobody has to use it.
            self.symbols[of_self].reads = 1;
            self.declare_type_params(&t.type_params, &TypeLimits::default(), t.span, id);
            for f in &t.functions {
                let function = self.declare_function(f, id, &t.name.name);
                self.symbols[function].is_pub = true;
                self.symbols[function].of_trait = Some(id);
            }
            return;
        }
        let (params, limits, full) = match item {
            Item::Struct(s) => (&s.type_params, &s.type_limits, s.span),
            Item::Enum(e) => (&e.type_params, &e.type_limits, e.span),
            Item::Fn(f) => (&f.type_params, &f.type_limits, f.span),
            Item::Trait(_) | Item::Impl(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) => {
                unreachable!()
            }
        };
        self.declare_type_params(params, limits, full, id);
        self.declare_members(item, id);
        let shown = self.symbols[id].shown.clone();
        if let Item::Fn(f) = item {
            self.symbols[id].ty = self.fn_result(f);
            self.describe_fn(id, f, &shown);
            return;
        }
        for method in item.functions() {
            let owner = format!("{shown}{}", in_brackets(&names(params)));
            let method_id = self.declare_function(method, id, &owner);
            self.symbols[method_id].is_pub = method.is_pub;
        }
    }

    /// A function of a type or a trait, which is shown as `owner`.
    fn declare_function(&mut self, f: &FnDecl, parent: SymbolId, owner: &str) -> SymbolId {
        let ty = self.fn_result(f);
        let id = self.declare_member(&f.name, Kind::Method, f.span, ty, parent);
        self.declare_type_params(&f.type_params, &f.type_limits, f.span, id);
        self.describe_fn(id, f, &format!("{owner}.{}", f.name.name));
        if self.paths.get(self.module).is_some_and(|path| path.starts_with("std/")) {
            self.symbols[id].old_name = name_before(&f.name.name);
        }
        id
    }

    /// Gives the functions of an `impl` to its type, and connects them with the ones of the trait.
    fn declare_impl(&mut self, decl: &ImplDecl) {
        let of_trait = self.item_of_type(&decl.of_trait);
        let of_trait = of_trait.filter(|&id| self.symbols[id].kind == Kind::Trait);
        let is_type = |id: &SymbolId| matches!(self.symbols[*id].kind, Kind::Struct | Kind::Enum);
        let parent = self.item_of_type(&decl.ty).filter(is_type);
        // `impl Shape for Pair[X]` can have another name for the `T` in `struct Pair[T]`.
        let own = parent.map_or(Vec::new(), |id| self.symbols[id].type_params.clone());
        let own = own.iter().map(|name| Ty::named(name));
        let types: Types = names(&decl.type_params).into_iter().zip(own).collect();
        for (i, param) in decl.type_params.iter().enumerate() {
            let id = self.add(param, Kind::TypeParam, param.span, Ty::named(&param.name));
            self.symbols[id].parent = parent;
            self.symbols[id].limits = self.traits_of(i, &decl.type_limits);
            self.symbols[id].visible = decl.span;
            // It has to be there, because the type has it.
            self.symbols[id].reads = 1;
            self.check_case(id, true);
        }
        let ty = self.ty(&decl.ty);
        let owner = ty.fill(&types).to_string();
        let is_for_maps = of_trait.is_some_and(|id| self.is_from(id, LANGUAGE_MODULE, &without_modules(HASHABLE)));
        let mut written = Vec::new();
        for f in &decl.functions {
            let result = self.fn_result(f);
            let id = self.add(&f.name, Kind::Method, f.span, result);
            written.push(id);
            self.check_case(id, false);
            self.declare_type_params(&f.type_params, &f.type_limits, f.span, id);
            self.describe_fn(id, f, &format!("{owner}.{}", f.name.name));
            if let Some(parent) = parent {
                self.symbols[id].parent = Some(parent);
                self.symbols[parent].children.push(id);
            } else if let Some(name) = built_in_name(&ty) {
                self.built_in.entry(name.to_string()).or_default().push(id);
            }
            let symbol = &mut self.symbols[id];
            symbol.is_pub = true;
            symbol.is_for_maps = is_for_maps;
            symbol.of_trait = of_trait;
            symbol.ty = symbol.ty.fill(&types);
            symbol.value = symbol.value.fill(&types);
            symbol
                .params
                .iter_mut()
                .for_each(|(_, ty)| *ty = ty.fill(&types));
            symbol
                .results
                .iter_mut()
                .for_each(|(_, ty, _)| *ty = ty.fill(&types));
        }
        // A function that the type has itself counts too, if the `impl` doesn't have one.
        for wanted in of_trait.map_or(Vec::new(), |id| self.symbols[id].children.clone()) {
            let name = &self.symbols[wanted].name;
            let is_it = |&id: &SymbolId, of: Option<SymbolId>| {
                let s = &self.symbols[id];
                s.name == *name && s.kind == Kind::Method && s.of_trait == of
            };
            // A type can have more than one `impl From`, so the functions of this one come first.
            let here = written
                .iter()
                .find(|&&id| self.symbols[id].name == *name)
                .copied();
            let all = match parent {
                Some(parent) => Some(&self.symbols[parent].children),
                None => built_in_name(&ty).and_then(|name| self.built_in.get(name)),
            };
            let find = |of| all.and_then(|all| all.iter().find(|id| is_it(id, of)).copied());
            let found = here.or_else(|| find(of_trait)).or_else(|| find(None));
            let is_given = self.with_body.contains(&wanted);
            // The function that the type has itself can be a different one. Then the trait uses its own.
            let found = found.filter(|&id| {
                !is_given
                    || self.symbols[id].of_trait.is_some()
                    || self.is_same_kind(id, wanted, &ty.fill(&types))
            });
            if let Some(id) = found {
                self.symbols[id].stands_for.push(wanted);
                self.connect_params(id, wanted);
            } else if is_given {
                match (parent, built_in_name(&ty)) {
                    (Some(parent), _) => self.symbols[parent].children.push(wanted),
                    (None, Some(name)) => {
                        let all = self.built_in.entry(name.to_string()).or_default();
                        all.push(wanted);
                    }
                    (None, None) => {}
                }
            }
        }
        let for_json = of_trait.filter(|&id| self.paths.get(self.symbols[id].module).is_some_and(|path| path == "std/json"));
        if let (Some(id), Some(parent)) = (for_json, parent) {
            let names = json_functions_of(&format!("std/json::{}", self.symbols[id].name));
            for child in self.symbols[parent].children.clone() {
                self.symbols[child].is_for_json |= names.contains(&self.symbols[child].name.as_str());
            }
        }
    }

    /// Connects the parameters of a function with the ones of the trait's function that it stands for. They have
    /// the same names, because a call through the trait can use those.
    fn connect_params(&mut self, function: SymbolId, wanted: SymbolId) {
        let of = |id| self.params_of.get(&id).cloned().unwrap_or_default();
        for (param, wanted) in of(function).into_iter().zip(of(wanted)) {
            if is_name_of(&self.symbols[wanted].name, &self.symbols[param].name) {
                self.symbols[param].stands_for.push(wanted);
            }
        }
    }

    /// The struct, enum or trait that this names.
    fn item_of_type(&self, ty: &TypeExpr) -> Option<SymbolId> {
        let (ty, module) = match &ty.kind {
            TypeKind::Qualified { module, item } => (&**item, Some(module)),
            _ => (ty, None),
        };
        let name = ty.item_name()?;
        match module {
            Some(module) => self.item_in(*self.globals.get(&module.name)?, name),
            None => Some(self.target(*self.globals.get(name)?)),
        }
    }

    /// Uses the name of the struct, enum or trait at the start of an `impl`. What is in the brackets after
    /// a type declares the type parameters, so that isn't a use. After a trait, it is one.
    fn use_name(&mut self, ty: &TypeExpr, is_trait: bool) {
        if let (true, TypeKind::Generic { args, .. }) = (is_trait, &ty.kind) {
            args.iter().for_each(|arg| self.type_expr(arg));
        }
        let name = match &ty.kind {
            TypeKind::Qualified { module, item } => {
                let name = match &item.kind {
                    TypeKind::Named(name) => Ident::new(name.clone(), item.span),
                    TypeKind::Generic { name, .. } => name.clone(),
                    _ => return,
                };
                self.use_item(module, &name);
                return;
            }
            TypeKind::Named(name) => Ident::new(name.clone(), ty.span),
            TypeKind::Generic { name, .. } => name.clone(),
            _ => return,
        };
        if let Some(&id) = self.globals.get(&name.name) {
            self.use_symbol(id, name.span);
        } else if is_trait {
            let message = format!("there is no trait called `{}`", name.name);
            self.error("unknown-trait", message, name.span);
            let globals = self.globals.iter();
            let traits =
                globals.filter(|(_, id)| self.symbols[self.target(**id)].kind == Kind::Trait);
            let traits: Vec<String> = traits.map(|(name, _)| name.clone()).collect();
            self.suggest(&name.name, &traits);
        } else if !PRIMITIVES.contains(&name.name.as_str()) {
            let message = format!("there is no type called `{}`", name.name);
            self.error("unknown-type", message, name.span);
            let types = self.type_names();
            self.suggest(&name.name, &types);
        }
    }

    /// Counts the import that brings the trait of a function to this file, because the call needs it.
    fn use_trait_of(&mut self, function: SymbolId) {
        let Some(of_trait) = self.symbols[function].of_trait else {
            return;
        };
        let module = self.symbols[of_trait].module;
        let Some(imported) = self
            .imported
            .get(self.file)
            .filter(|_| module != self.module)
        else {
            return;
        };
        let ids: Vec<SymbolId> = imported.values().copied().collect();
        for id in ids {
            let origin = self.symbols[id].origin.as_ref();
            let brings_it = origin.is_some_and(|origin| match origin.item {
                Some(_) => origin.target == Some(of_trait),
                None => origin.module == Some(module),
            });
            self.symbols[id].reads += usize::from(brings_it);
        }
    }

    /// Pure type inference for a top-level constant initializer without recording symbol uses or lints.
    fn const_expr_ty(&self, expr: &Expr) -> Ty {
        match &expr.kind {
            ExprKind::Literal(lit) => match lit {
                Literal::Int {
                    suffix: Some(s), ..
                } => Ty::named(s.as_str()),
                Literal::Int { suffix: None, .. } => Ty::AnyInt,
                Literal::Float {
                    suffix: Some(s), ..
                } => Ty::named(s.as_str()),
                Literal::Float { suffix: None, .. } => Ty::AnyFloat,
                Literal::Char(_) => Ty::named("char"),
                Literal::Bool(_) => Ty::named("bool"),
                Literal::Str(_) => Ty::view(),
                Literal::None => Ty::None,
            },
            ExprKind::Ident(name) => {
                let Some(&id) = self.globals.get(name) else {
                    return Ty::Unknown;
                };
                self.symbols[self.target(id)].ty.clone()
            }
            ExprKind::Field { object, field } => {
                if let ExprKind::Ident(name) = &object.kind {
                    if PRIMITIVES.contains(&name.as_str()) {
                        return Ty::named(name);
                    }
                    if let Some(&id) = self.globals.get(name)
                        && let Some(item_id) = self.item_in(id, &field.name)
                    {
                        return self.symbols[item_id].ty.clone();
                    }
                }
                Ty::Unknown
            }
            ExprKind::Unary { op, expr: inner } => match op {
                UnaryOp::Neg | UnaryOp::BitNot => self.const_expr_ty(inner),
                UnaryOp::Not => Ty::named("bool"),
                _ => Ty::Unknown,
            },
            ExprKind::Binary { left, op, right } => match op {
                BinaryOp::Eq
                | BinaryOp::NotEq
                | BinaryOp::Lt
                | BinaryOp::LtEq
                | BinaryOp::Gt
                | BinaryOp::GtEq
                | BinaryOp::And
                | BinaryOp::Or => Ty::named("bool"),
                _ => {
                    let lt = self.const_expr_ty(left);
                    let rt = self.const_expr_ty(right);
                    if matches!(lt, Ty::AnyInt | Ty::AnyFloat) && rt.is_known() {
                        rt
                    } else if lt.is_known() {
                        lt
                    } else {
                        rt
                    }
                }
            },
            ExprKind::Cast { ty, .. } => self.ty(ty),
            ExprKind::ArrayRepeat { value, len } => {
                let elem = self.const_expr_ty(value).settled();
                if elem.is_known() {
                    Ty::Array(Box::new(elem), Len::new(len))
                } else {
                    Ty::Unknown
                }
            }
            ExprKind::Index { object, .. } => match self.const_expr_ty(object) {
                Ty::Array(elem, _) => *elem,
                _ => Ty::Unknown,
            },
            ExprKind::Ternary {
                then_expr,
                else_expr,
                ..
            } => {
                let t = self.const_expr_ty(then_expr);
                if t.is_known() {
                    t
                } else {
                    self.const_expr_ty(else_expr)
                }
            }
            _ => Ty::Unknown,
        }
    }

    /// The type that is written here. A struct or enum has the same name in every file this way.
    fn ty(&self, written: &TypeExpr) -> Ty {
        Ty::from_expr(written).renamed(&|name| {
            let id = match name.split_once('.') {
                Some((module, item)) => self.item_in(*self.globals.get(module)?, item)?,
                None => self.target(*self.globals.get(name)?),
            };
            let symbol = &self.symbols[id];
            let is_type = matches!(symbol.kind, Kind::Struct | Kind::Enum);
            is_type.then(|| symbol.shown.clone())
        })
    }

    fn fn_result(&self, f: &FnDecl) -> Ty {
        let ok = f.return_type.as_ref().map_or(Ty::Void, |ty| self.ty(ty));
        match &f.error_type {
            Some(err) => Ty::Fails(Box::new(ok), Box::new(self.ty(err))),
            None => ok,
        }
    }

    fn target(&self, id: SymbolId) -> SymbolId {
        target(&self.symbols, id)
    }

    /// The item with this name in an imported module.
    fn item_in(&self, module: SymbolId, item: &str) -> Option<SymbolId> {
        let module = self.symbols[module].origin.as_ref()?.module?;
        self.modules[module].get(item).copied()
    }

    /// The imported module that this value names, if it does.
    fn module_named(&self, value: &Expr) -> Option<SymbolId> {
        let ExprKind::Ident(name) = &value.kind else {
            return None;
        };
        let id = self.lookup(name)?;
        (self.symbols[id].kind == Kind::Module).then_some(id)
    }

    fn is_variable(&self, name: &str) -> bool {
        self.lookup(name)
            .is_some_and(|id| self.symbols[id].kind.is_local())
    }

    /// The struct, enum or function that this value names: `Client` or `http.Client`.
    fn item_named(&self, value: &Expr) -> Option<SymbolId> {
        match &value.kind {
            ExprKind::Ident(name) => Some(self.target(self.lookup(name)?)),
            ExprKind::Field { object, field } => {
                self.item_in(self.module_named(object)?, &field.name)
            }
            _ => None,
        }
    }

    /// True for `os.exit`, which ends the program.
    fn is_exit(&self, value: &Expr) -> bool {
        let item = self.item_named(value);
        item.is_some_and(|id| self.is_from(id, "std/os", "exit"))
    }

    fn is_from(&self, id: SymbolId, module: &str, name: &str) -> bool {
        let item = &self.symbols[id];
        item.name == name && self.paths.get(item.module).is_some_and(|m| m == module)
    }

    /// See `Analysis::may_end`.
    fn may_end(&self, files: &[File]) -> HashSet<SymbolId> {
        let is_library: Vec<bool> = self.paths.iter().map(|path| path.starts_with("std/")).collect();
        let ends = |&id: &SymbolId| {
            let function = &self.symbols[id];
            let is_unread = !files.get(function.file).is_some_and(|file| file.has_bodies)
                && !is_library.get(function.module).is_some_and(|&is_library| is_library);
            let of_trait = function.parent.is_some_and(|parent| self.symbols[parent].kind == Kind::Trait);
            function.is_function() && (function.is_c || is_unread || of_trait || self.is_from(id, "std/os", "exit"))
        };
        (0..self.symbols.len()).filter(ends).collect()
    }

    /// The function that a call really runs. If the first argument of `sync.catch_panic` is a function
    /// without a result, the compiler takes another one, which returns a `bool`.
    fn really_called(&self, id: SymbolId, actual: &[(Ty, bool)]) -> SymbolId {
        let has_no_result = matches!(actual.first(), Some((Ty::Fn(f), _)) if f.results.iter().all(|(word, ..)| *word == "fails"));
        if !has_no_result || !self.is_from(id, "std/sync", "catch_panic") {
            return id;
        }
        let items = &self.modules[self.symbols[id].module];
        items.get("catch_panic_only").copied().unwrap_or(id)
    }

    fn declare_type_params(
        &mut self,
        params: &[Ident],
        limits: &TypeLimits,
        full: Span,
        parent: SymbolId,
    ) {
        self.symbols[parent].type_params = names(params);
        for (i, param) in params.iter().enumerate() {
            let ty = Ty::named(&param.name);
            let id = self.add(param, Kind::TypeParam, param.span, ty);
            self.symbols[id].parent = Some(parent);
            self.symbols[id].visible = full;
            self.symbols[id].limits = self.traits_of(i, limits);
            self.check_case(id, true);
        }
    }

    /// The traits in the limits of the type parameter at this place.
    fn traits_of(&self, param: usize, limits: &TypeLimits) -> Vec<SymbolId> {
        let own = limits.iter().filter(|(of, _)| *of == param);
        own.filter_map(|(_, limit)| self.item_of_type(limit))
            .filter(|&id| self.symbols[id].kind == Kind::Trait)
            .collect()
    }

    /// Uses the names of the traits in the limits.
    fn use_limits(&mut self, limits: &TypeLimits) {
        for (_, limit) in limits {
            self.use_name(limit, true);
        }
    }

    /// Runs `f` where the type parameters of `item` can be used.
    fn with_type_params(&mut self, item: Span, params: &[Ident], f: impl FnOnce(&mut Self)) {
        let before = self.type_params.len();
        let here = |s: &Symbol| s.kind == Kind::TypeParam && s.visible == item;
        if !params.is_empty() {
            let ids = (0..self.symbols.len()).filter(|&i| here(&self.symbols[i]));
            self.type_params.extend(ids);
        }
        f(self);
        self.type_params.truncate(before);
    }

    fn is_unread(&self, ty: &Ty) -> bool {
        is_unread(&self.symbols, &self.globals, &self.types, ty)
    }

    /// Uses `http` and `Client` in `http.Client`. Returns the item, if the module could be read.
    fn use_item(&mut self, module: &Ident, item: &Ident) -> Option<SymbolId> {
        let known = |s: &Symbol| s.kind == Kind::Module;
        let Some(&id) = (self.globals.get(&module.name)).filter(|&&id| known(&self.symbols[id]))
        else {
            let message = format!("there is no import called `{}`", module.name);
            self.error("unknown-module", message, module.span);
            let modules = self
                .symbols
                .iter()
                .filter(|s| known(s) && s.file == self.file);
            let modules: Vec<String> = modules.map(|s| s.name.clone()).collect();
            self.suggest(&module.name, &modules);
            return None;
        };
        self.use_symbol(id, module.span);
        self.use_item_in(id, item)
    }

    /// Uses the `Client` in `http.Client`.
    fn use_item_in(&mut self, module: SymbolId, item: &Ident) -> Option<SymbolId> {
        let found = self.item_in(module, &item.name);
        if let Some(id) = found {
            self.use_symbol(id, item.span);
        } else if let Some(items) = self.symbols[module].origin.as_ref().and_then(|o| o.module) {
            let message = format!("`{}` has no `{}`", self.symbols[module].name, item.name);
            self.error("unknown-name", message, item.span);
            let items = self.modules[items].values().map(|&id| &self.symbols[id]);
            let mut known: Vec<String> =
                items.filter(|s| s.is_pub).map(|s| s.name.clone()).collect();
            known.sort();
            self.suggest_or_list(&item.name, &known);
        }
        found
    }

    /// True if this could be any type: a `T`, or something that isn't known.
    fn is_open(&self, ty: &Ty) -> bool {
        *ty == Ty::Unknown || self.is_type_param(ty)
    }

    /// True for a `T`, which can be any type.
    fn is_type_param(&self, ty: &Ty) -> bool {
        self.type_param_of(ty).is_some()
    }

    fn type_param_of(&self, ty: &Ty) -> Option<SymbolId> {
        match ty {
            Ty::Named(name) | Ty::TypeName(name, _) => self.type_param(name),
            _ => None,
        }
    }

    fn type_param(&self, name: &str) -> Option<SymbolId> {
        let mut all = self.type_params.iter().rev();
        all.find(|&&id| self.symbols[id].name == name).copied()
    }

    fn describe_fn(&mut self, id: SymbolId, f: &FnDecl, name: &str) {
        let receiver = f
            .has_self
            .then(|| match f.params.first().map(|p| &p.ty.kind) {
                Some(TypeKind::Ref { mutable: true, .. }) => "&mut self",
                Some(TypeKind::Ref { .. }) => "&self",
                _ => "self",
            });
        // A call leaves `clicked.data` out.
        let given = || f.params.iter().filter(|p| !p.ty.is_c_part());
        let params = given().skip(usize::from(f.has_self));
        // They are declared here and not with the body, which isn't read for every file. A call in
        // another file can still name them, as in `connect(port: 80)`.
        self.block_ends.push(f.body.span.end);
        let mut declared = Vec::new();
        for param in given() {
            let ty = self.ty(&param.ty);
            let param_id = self.add(&param.name, Kind::Param, param.span, ty);
            self.symbols[param_id].parent = Some(id);
            self.symbols[param_id].default = param.default.as_deref().map(value_text);
            self.check_case(param_id, false);
            let place = (self.file, param.name.span.start);
            self.params_at.insert(place, param_id);
            declared.push(param_id);
        }
        self.block_ends.pop();
        if f.has_body() {
            self.with_body.insert(id);
        }
        declared.drain(..usize::from(f.has_self).min(declared.len()));
        self.params_of.insert(id, declared);
        let params = params
            .map(|p| (Some(p.name.name.clone()), self.ty(&p.ty)))
            .collect();
        let (header, results) = fn_header(f, name, receiver, &|ty| self.ty(ty));
        let mut sources = f.params.iter().map(|p| &p.from);
        let has_from = sources.any(|from| !from.is_empty())
            || !(f.return_from.is_empty() && f.error_from.is_empty());
        let param = |p: &Param| {
            let name = has_from.then(|| p.name.name.clone());
            (name, self.ty(&p.ty), from_text(&p.from))
        };
        let value = Ty::function(FnTy {
            params: given().map(param).collect(),
            results: results.clone(),
            is_closure: false,
        });
        let default = |(i, ty): &(usize, TypeExpr)| Some((f.type_params.get(*i)?.name.clone(), self.ty(ty)));
        let type_defaults = f.type_defaults.iter().filter_map(default).collect();
        let symbol = &mut self.symbols[id];
        symbol.type_defaults = type_defaults;
        symbol.is_auto = f.is_auto;
        symbol.value = value;
        symbol.params = params;
        symbol.receiver = receiver;
        (symbol.header, symbol.results) = (header, results);
    }

    fn declare_members(&mut self, item: &Item, parent: SymbolId) {
        match item {
            Item::Struct(s) => {
                for field in &s.fields {
                    let ty = self.ty(&field.ty);
                    let id = self.declare_member(&field.name, Kind::Field, field.span, ty, parent);
                    self.symbols[id].is_pub = field.is_pub || s.c.is_some();
                    self.symbols[id].default = field.default.as_deref().map(value_text);
                }
            }
            Item::Enum(e) => {
                for variant in &e.variants {
                    let params = e.type_params.iter().map(|p| Ty::named(&p.name)).collect();
                    let ty = version(&self.symbols[parent].shown, params);
                    let id =
                        self.declare_member(&variant.name, Kind::Variant, variant.span, ty, parent);
                    self.symbols[id].params = variant
                        .fields
                        .iter()
                        .map(|f| (f.name.as_ref().map(|n| n.name.clone()), self.ty(&f.ty)))
                        .collect();
                    for field in &variant.fields {
                        if let Some(name) = &field.name {
                            let ty = self.ty(&field.ty);
                            self.declare_member(name, Kind::Field, field.span, ty, id);
                        }
                    }
                }
            }
            Item::Fn(_)
            | Item::Const(_)
            | Item::Test(_)
            | Item::Extern(_)
            | Item::Trait(_)
            | Item::Impl(_) => {}
        }
    }

    fn declare_member(
        &mut self,
        name: &Ident,
        kind: Kind,
        full: Span,
        ty: Ty,
        parent: SymbolId,
    ) -> SymbolId {
        let id = self.add(name, kind, full, ty);
        self.symbols[id].parent = Some(parent);
        self.symbols[parent].children.push(id);
        self.symbols[id].is_c = self.symbols[parent].is_c;
        if !self.symbols[id].is_c {
            self.check_case(id, kind == Kind::Variant);
        }
        id
    }

    fn item(&mut self, item: &Item) {
        let (span, params, limits) = match item {
            Item::Struct(s) => (s.span, &s.type_params, &s.type_limits),
            Item::Enum(e) => (e.span, &e.type_params, &e.type_limits),
            // A function adds its own.
            Item::Fn(f) => return self.function(f),
            Item::Const(c) => {
                if let Some(ty) = &c.ty {
                    self.type_expr(ty);
                }
                let Some(value) = &c.value else {
                    // Only C knows the value, and its declaration is there to be compared with the header.
                    if let Some(&id) = self.globals.get(&c.name.name) {
                        self.symbols[id].reads += 1;
                    }
                    return;
                };
                let ty = self.expr(value);
                if let Some(&id) = self.globals.get(&c.name.name) {
                    if c.ty.is_some() {
                        let want = self.symbols[id].ty.clone();
                        self.expect(value, &want);
                    } else if !self.symbols[id].ty.is_known() {
                        self.symbols[id].ty = ty.settled();
                    }
                }
                return;
            }
            // A test in another file of the module can use what is private here.
            Item::Test(t) => return self.test_body(t),
            Item::Extern(block) => return block.items.iter().for_each(|item| self.item(item)),
            Item::Trait(t) => {
                let params: Vec<Ident> = t
                    .type_params
                    .iter()
                    .cloned()
                    .chain([self_param(t)])
                    .collect();
                self.with_type_params(t.span, &params, |walker| {
                    t.functions.iter().for_each(|f| walker.function_of_trait(f));
                });
                return;
            }
            Item::Impl(i) => {
                self.use_name(&i.of_trait, true);
                self.use_name(&i.ty, false);
                (i.span, &i.type_params, &i.type_limits)
            }
        };
        self.use_limits(limits);
        self.with_type_params(span, params, |walker| walker.parts(item));
    }

    fn parts(&mut self, item: &Item) {
        match item {
            Item::Struct(s) => {
                for field in &s.fields {
                    self.type_expr(&field.ty);
                    self.default_value(field.default.as_deref(), &field.ty);
                }
            }
            Item::Enum(e) => {
                for field in e.variants.iter().flat_map(|v| &v.fields) {
                    self.type_expr(&field.ty);
                }
            }
            Item::Fn(_)
            | Item::Const(_)
            | Item::Test(_)
            | Item::Extern(_)
            | Item::Trait(_)
            | Item::Impl(_) => {}
        }
        item.functions().iter().for_each(|f| self.function(f));
        let owner = match item {
            Item::Struct(s) => self.globals.get(&s.name.name).copied(),
            Item::Enum(e) => self.globals.get(&e.name.name).copied(),
            Item::Impl(i) => self.item_of_type(&i.ty),
            _ => None,
        };
        let f = item.functions().iter().find(|f| f.name.name == "fields");
        if let (Some(owner), Some(f)) = (owner, f) {
            self.names_in_json(owner, f);
        }
    }

    /// The names in the list that `fields()` of an `impl Codable` returns are uses of the fields, or of the variants.
    fn names_in_json(&mut self, owner: SymbolId, f: &FnDecl) {
        let is_codable = |&wanted: &SymbolId| {
            let of_trait = self.symbols[wanted].parent;
            of_trait.is_some_and(|id| self.is_from(id, "std/json", "Codable"))
        };
        let is_it = |id: &&SymbolId| {
            let s = &self.symbols[**id];
            s.span == f.name.span && s.stands_for.iter().any(is_codable)
        };
        if !self.symbols[owner].children.iter().any(|id| is_it(&id)) {
            return;
        }
        if self.file == 0 {
            self.json_fields.push((owner, f.body.span));
        }
        let values = f.body.stmts.iter().filter_map(|stmt| match &stmt.kind {
            StmtKind::Return(value) => value.as_ref(),
            StmtKind::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        for value in values {
            let ExprKind::Map(entries) = &value.kind else {
                continue;
            };
            for (key, _) in entries {
                let ExprKind::Literal(Literal::Str(name)) = &key.kind else {
                    continue;
                };
                // With the quotes, but not in `"""`, and without an escape.
                let is_plain = key.span.end - key.span.start == name.len() + 2;
                if let Some(id) = self.member(owner, name).filter(|_| is_plain) {
                    self.use_symbol(id, Span::new(key.span.start + 1, key.span.end - 1));
                }
            }
        }
    }

    fn test_body(&mut self, t: &TestDecl) {
        self.scopes.push(HashMap::new());
        self.block_ends.push(t.body.span.end);
        self.function = FnContext {
            returns_value: false,
            can_fail: false,
            result: Ty::Void,
            error: Ty::Unknown,
            body: t.body.span,
            ends: Vec::new(),
            is_auto: false,
        };
        let _ = self.block(&t.body, false);
        let positions = std::mem::take(&mut self.positions);
        if self.file == 0 {
            let mut slices = positions.slices;
            for slice in &mut slices {
                slice.start.retain(|place| positions.steps.contains(place));
            }
            slices.retain(|slice| !slice.start.is_empty());
            self.slices.extend(slices);
        }
        self.block_ends.pop();
        self.scopes.pop();
    }

    fn function(&mut self, f: &FnDecl) {
        self.use_limits(&f.type_limits);
        self.with_type_params(f.span, &f.type_params, |walker| walker.body(f));
    }

    fn function_of_trait(&mut self, f: &FnDecl) {
        if f.has_body() {
            return self.function(f);
        }
        self.use_limits(&f.type_limits);
        self.with_type_params(f.span, &f.type_params, |walker| {
            walker.scopes.push(HashMap::new());
            walker.signature(f);
            // Its code is somewhere else.
            let params = walker.scopes.pop().unwrap_or_default();
            params
                .values()
                .for_each(|&id| walker.symbols[id].reads += 1);
        });
    }

    /// The names in the default value of a parameter or a field with this type.
    fn default_value(&mut self, value: Option<&Expr>, ty: &TypeExpr) {
        if let Some(value) = value {
            self.expr(value);
            let ty = self.ty(ty);
            self.expect(value, &ty);
        }
    }

    /// The names and types in the first line of a function. Its parameters go into the scope around.
    fn signature(&mut self, f: &FnDecl) {
        // A default value can't use the parameters, so it comes before they are in the scope.
        for param in &f.params {
            self.default_value(param.default.as_deref(), &param.ty);
            let place = (self.file, param.name.span.start);
            if let (Some(value), Some(&id)) = (&param.default, self.params_at.get(&place)) {
                let is_ascii = self.is_ascii(value);
                *self.given_ascii.entry(id).or_insert(true) &= is_ascii;
            }
        }
        f.type_defaults.iter().for_each(|(_, ty)| self.type_expr(ty));
        for (i, param) in f.params.iter().enumerate() {
            // `&self` has the type it's written in, but doesn't spell its name. In a declaration for C, a type can name a
            // parameter, so all names come first.
            if !(f.has_self && i == 0 || f.is_c) {
                self.type_expr(&param.ty);
            }
            let place = (self.file, param.name.span.start);
            if let Some(&id) = self.params_at.get(&place)
                && param.name.name != "_"
                && let Some(scope) = self.scopes.last_mut()
            {
                scope.insert(param.name.name.clone(), id);
                // Only C knows what happens to it.
                self.symbols[id].reads += usize::from(f.is_c);
            }
        }
        if f.is_c {
            f.params.iter().for_each(|param| self.type_expr(&param.ty));
        }
        for ty in [&f.return_type, &f.error_type].into_iter().flatten() {
            self.type_expr(ty);
        }
        for param in &f.params {
            for path in &param.from {
                self.source_path(f, path, Some(&param.name.name));
            }
        }
        for path in f.return_from.iter().chain(&f.error_from) {
            self.source_path(f, path, None);
        }
    }

    fn body(&mut self, f: &FnDecl) {
        self.scopes.push(HashMap::new());
        self.block_ends.push(f.body.span.end);
        self.signature(f);
        let result = f.return_type.as_ref().map_or(Ty::Void, |ty| self.ty(ty));
        self.function = FnContext {
            returns_value: result != Ty::Void,
            can_fail: f.error_type.is_some(),
            result: result.clone(),
            error: (f.error_type.as_ref()).map_or(Ty::Unknown, |ty| self.ty(ty)),
            body: f.body.span,
            ends: Vec::new(),
            is_auto: f.is_auto,
        };
        let last = self.block(&f.body, false);
        let positions = std::mem::take(&mut self.positions);
        if self.file == 0 {
            let mut slices = positions.slices;
            for slice in &mut slices {
                slice.start.retain(|place| positions.steps.contains(place));
            }
            slices.retain(|slice| !slice.start.is_empty());
            self.slices.extend(slices);
        }
        if self.function.returns_value
            && !f.is_c
            && !block_exits(&f.body, &self.function.ends)
            && (last == Ty::Void || !ends_with_value(&f.body))
        {
            self.error(
                "missing-return",
                format!("`{}` can finish without returning a value", f.name.name),
                f.body.span,
            );
            self.help(format!("add a `return` with a value of type `{result}`"));
        }
        self.block_ends.pop();
        self.scopes.pop();
    }

    /// The names in `from p.text`. A parameter that is only named here still counts as unused.
    /// `owner` is the parameter this `from` belongs to, which can't hold a borrow from itself.
    fn source_path(&mut self, f: &FnDecl, path: &FromPath, owner: Option<&str>) {
        let found = self.lookup(&path.param.name);
        let Some(id) = found.filter(|&id| self.symbols[id].kind == Kind::Param) else {
            self.error(
                "unknown-parameter",
                format!(
                    "`{}` has no parameter called `{}`",
                    f.name.name, path.param.name
                ),
                path.param.span,
            );
            let names = f.params.iter().map(|p| p.name.name.clone());
            let known: Vec<String> = names.filter(|n| Some(n.as_str()) != owner).collect();
            self.suggest(&path.param.name, &known);
            return;
        };
        self.symbols[id].uses.push(path.param.span);
        self.source_fields(self.symbols[id].ty.clone(), &path.fields);
    }

    /// The fields in `from p.text`, where `p` has this type.
    fn source_fields(&mut self, mut ty: Ty, fields: &[Ident]) {
        for field in fields {
            if field.name == PROBE {
                self.probe = Some(Probe {
                    ty,
                    ..Probe::default()
                });
                return;
            }
            if self.is_open(ty.target()) {
                // With a `T`, this can be a field of any struct. So can the fields after it.
                self.unresolved.push(field.clone());
                ty = Ty::Unknown;
                continue;
            }
            let Some(parent) = self.global_of(ty.target(), Kind::Struct) else {
                return;
            };
            let Some(id) = self.member(parent, &field.name) else {
                self.unknown_member(parent, field, "field");
                return;
            };
            self.use_symbol(id, field.span);
            ty = self.symbols[id].ty.fill(&self.types_in(&ty));
        }
    }

    fn type_expr(&mut self, ty: &TypeExpr) {
        match &ty.kind {
            // Its parameter can come after it. Another name is a mistake that the checker reports.
            TypeKind::CPart { of, .. } => {
                if let Some(id) = self
                    .lookup(&of.name)
                    .filter(|id| self.symbols[*id].kind == Kind::Param)
                {
                    self.use_symbol(id, of.span);
                }
            }
            TypeKind::Named(name) => {
                if let Some(id) = self.type_param(name) {
                    self.use_symbol(id, ty.span);
                } else if let Some(&id) = self.globals.get(name)
                    && self.symbols[id].kind.is_type()
                {
                    // Parentheses are part of the span, so find the name inside it.
                    self.use_symbol(id, ty.span);
                } else if name != "void" && !PRIMITIVES.contains(&name.as_str()) {
                    self.error(
                        "unknown-type",
                        format!("there is no type called `{name}`"),
                        ty.span,
                    );
                    let types: Vec<String> = PRIMITIVES
                        .iter()
                        .map(|p| p.to_string())
                        .chain(self.type_names())
                        .chain(
                            self.type_params
                                .iter()
                                .map(|&id| self.symbols[id].name.clone()),
                        )
                        .collect();
                    self.suggest(name, &types);
                }
            }
            TypeKind::Qualified { module, item } => match &item.kind {
                TypeKind::Generic { name, args } => {
                    self.use_item(module, name);
                    args.iter().for_each(|arg| self.type_expr(arg));
                }
                TypeKind::Named(name) => {
                    self.use_item(module, &Ident::new(name.clone(), item.span));
                }
                _ => {}
            },
            TypeKind::Generic { name, args } => {
                self.type_expr(&TypeExpr {
                    kind: TypeKind::Named(name.name.clone()),
                    span: name.span,
                });
                for arg in args {
                    self.type_expr(arg);
                }
            }
            TypeKind::Array { elem, len } => {
                self.type_expr(elem);
                self.length(len);
            }
            TypeKind::List(inner)
            | TypeKind::Optional(inner)
            | TypeKind::CPtr { inner, .. }
            | TypeKind::Ref { inner, .. } => {
                self.type_expr(inner);
            }
            TypeKind::Map(key, value) | TypeKind::Fails { ok: key, err: value } => {
                self.type_expr(key);
                self.type_expr(value);
            }
            TypeKind::Fn(f) => {
                f.types().for_each(|ty| self.type_expr(ty));
                let stored = f.params.iter().flat_map(|p| &p.from);
                for path in stored.chain(&f.return_from).chain(&f.error_from) {
                    let is_it = |name: &Ident| name.name == path.param.name;
                    let mut params = f.params.iter();
                    if let Some(param) = params.find(|p| p.name.as_ref().is_some_and(is_it)) {
                        self.source_fields(self.ty(&param.ty), &path.fields);
                    }
                }
            }
        }
    }

    /// The names in the length of an array.
    fn length(&mut self, len: &ArrayLen) {
        if let ArrayLen::Constant(len) = len {
            self.expr(&len.expr);
        }
    }

    fn type_names(&self) -> Vec<String> {
        self.globals
            .iter()
            .filter(|(_, id)| self.symbols[**id].kind.is_type())
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Adds "did you mean" to the last lint when a known name is close enough.
    fn suggest(&mut self, name: &str, known: &[String]) {
        let limit = if name.len() < 4 { 1 } else { 2 };
        let best = known
            .iter()
            .map(|k| (distance(name, k), k))
            .filter(|(d, _)| (1..=limit).contains(d))
            .min();
        if let Some((_, better)) = best {
            let span = self.lints.last().map(|l| l.span).unwrap_or_default();
            self.help(format!("did you mean `{better}`?"));
            self.fix(
                format!("Change to `{better}`"),
                false,
                vec![(span, better.clone())],
            );
        }
    }

    // --- blocks and statements ---

    /// Visits a block and returns the type of its last expression, or `Void`.
    /// `is_value` is true if the last value of the block is used, as in `let x = { 1 }`.
    fn block(&mut self, block: &Block, is_value: bool) -> Ty {
        self.remember(block.span, &Ty::Void);
        self.scopes.push(HashMap::new());
        self.block_ends.push(block.span.end);
        let mut last = Ty::Void;
        let mut exited = false;
        for (i, stmt) in block.stmts.iter().enumerate() {
            if exited {
                let end = block.stmts[block.stmts.len() - 1].span;
                self.warn(
                    "unreachable-code",
                    "this code can never run",
                    stmt.span.merge(end),
                );
                if let Some(lint) = self.lints.last_mut() {
                    lint.unused = true;
                }
                exited = false;
            }
            let is_last = i + 1 == block.stmts.len();
            last = self.stmt(stmt, is_value && is_last);
            exited |= stmt_exits(stmt, &self.function.ends) && i + 1 < block.stmts.len();
        }
        self.block_ends.pop();
        self.scopes.pop();
        last
    }

    fn stmt(&mut self, stmt: &Stmt, is_value: bool) -> Ty {
        self.remember(stmt.span, &Ty::Void);
        match &stmt.kind {
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => {
                if let Some(ty) = ty {
                    self.tell_closures(value, &self.ty(ty));
                }
                let found = self.expr(value);
                self.check_handled(value, &found);
                self.check_else_length(value);
                let mut found = found;
                if let Some(ty) = ty {
                    self.type_expr(ty);
                    found = self.ty(ty);
                    self.expect(value, &found);
                }
                // The missing handler was reported above, so carry on as if it was there.
                if let Ty::Fails(ok, _) = found {
                    found = *ok;
                }
                self.declare_with(name, *mutable, value, stmt.span, found);
            }
            StmtKind::Assign { target, op, value } => {
                // The type of the place comes first if it says what a closure gets.
                let mut wanted = None;
                if has_closure(value) {
                    let ty = self.assign_to(target);
                    self.tell_closures(value, &ty);
                    wanted = Some(ty);
                }
                let found = self.expr(value);
                self.check_handled(value, &found);
                self.check_else_length(value);
                if *op == AssignOp::Assign && same_place(target, value) {
                    self.warn(
                        "self-assign",
                        "this assigns a value to itself, so it does nothing",
                        stmt.span,
                    );
                }
                if matches!(op, AssignOp::DivAssign | AssignOp::RemAssign) {
                    self.check_zero(value);
                }
                if is_step(target, *op, value) {
                    self.positions.steps.extend(self.place(target));
                }
                let wanted = wanted.unwrap_or_else(|| self.assign_to(target));
                self.expect(value, &wanted);
                if *op == AssignOp::Assign {
                    self.expect_new_key(target);
                }
            }
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    self.tell_closures(value, &self.function.result.clone());
                    let ty = self.expr(value);
                    if let Some(said) = &mut self.said {
                        note_first(&mut said.gives, &ty);
                    }
                    self.expect_at_exit(value, self.function.result.clone());
                    if !self.function.returns_value {
                        self.error(
                            "wrong-return",
                            "this function doesn't return a value",
                            value.span,
                        );
                        self.help("add `-> Type` to the function, or return without a value");
                    }
                } else if self.function.returns_value {
                    self.error(
                        "wrong-return",
                        "this function has to return a value",
                        stmt.span,
                    );
                }
            }
            StmtKind::Fail(value) => {
                let ty = self.expr(value);
                if let Some(said) = &mut self.said {
                    note_first(&mut said.fails, &ty);
                }
                self.expect_at_exit(value, self.function.error.clone());
                if !self.function.can_fail {
                    let word = Span::new(stmt.span.start, stmt.span.start + 4);
                    self.error(
                        "cannot-fail",
                        "`fail` only works in a function that declares `fails`",
                        word,
                    );
                }
            }
            StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body } => {
                self.expr(cond);
                if matches!(cond.kind, ExprKind::Literal(Literal::Bool(false))) {
                    self.warn("constant-condition", "this loop never runs", cond.span);
                }
                self.block(body, false);
            }
            StmtKind::For {
                binding,
                value,
                iter,
                body,
            } => self.for_loop(binding, value.as_ref(), iter, body),
            StmtKind::Expr { expr, has_semi } => {
                let is_value = is_value && !has_semi;
                let ty = self.expr_in(expr, is_value);
                self.check_handled(expr, &ty);
                if !is_value {
                    self.check_kept(expr, &ty);
                }
                return ty;
            }
        }
        Ty::Void
    }

    /// What a loop over a type with a `next` gives. The loop calls that function, but there is no name
    /// in the program for it.
    fn own_item(&mut self, ty: &Ty, iter: &Expr) -> Ty {
        if *ty == Ty::Unknown || self.is_type_param(ty) {
            // This may call any `next`, so none of them is unused.
            let all = self.symbols.iter_mut().filter(|s| s.is_next());
            all.for_each(|s| s.reads += 1);
            self.loops.push((None, iter.span));
        }
        // A loop over the receiver of a channel calls `recv`.
        if let Some(id) = self.method_of(ty, "recv")
            && self.symbols[id].parent.is_some_and(|owner| self.is_from(owner, "std/sync", "Receiver"))
        {
            self.symbols[id].reads += 1;
            self.loops.push((Some(id), iter.span));
            self.called.push((id, iter.span));
            return match &self.symbols[id].ty {
                Ty::Opt(item) => item.fill(&self.types_in(ty)),
                _ => Ty::Unknown,
            };
        }
        let Some(id) = self.method_of(ty, "next") else {
            return Ty::Unknown;
        };
        // The compiler already says so if this `next` doesn't fit. Nobody needs to hear that it isn't
        // called too.
        self.symbols[id].reads += 1;
        if !self.symbols[id].is_next() {
            return Ty::Unknown;
        }
        self.loops.push((Some(id), iter.span));
        self.called.push((id, iter.span));
        match &self.symbols[id].ty {
            Ty::Opt(item) => item.fill(&self.types_in(ty)),
            _ => Ty::Unknown,
        }
    }

    fn for_loop(&mut self, binding: &Ident, value: Option<&Ident>, iter: &Expr, body: &Block) {
        let calls = self.called.len();
        let ty = self.expr(iter);
        for &(id, name) in &self.called[calls..] {
            for (list, other) in [("find_all", "matches"), ("split", "parts")] {
                if self.is_from(id, "std/regex", list) {
                    self.lists.push((name, other));
                }
            }
            for (list, other) in [("as_array", "items"), ("as_object", "members")] {
                if self.file == 0 && self.is_from(id, "std/json", list) {
                    self.json_lists.push((name, other));
                }
            }
        }
        let (mutable, inside) = match &ty {
            Ty::Ref { mutable, inner } => (*mutable, &**inner),
            other => (false, other),
        };
        let has_number = value.is_some() && !matches!(inside, Ty::Map(..) | Ty::Range(_) | Ty::Unknown);
        let (item, value_ty) = match inside {
            Ty::Range(item) => ((**item).clone(), Ty::Unknown),
            Ty::List(item) | Ty::Array(item, _) => {
                ((**item).clone().borrowed(mutable), Ty::Unknown)
            }
            Ty::Map(key, value) => (
                (**key).clone().borrowed(false),
                (**value).clone().borrowed(mutable),
            ),
            Ty::Named(name) if name == "str" => (Ty::named("char"), Ty::Unknown),
            _ => (self.own_item(inside, iter), Ty::Unknown),
        };
        // The first of two names is a number, except for a map.
        let (item, value_ty) = if has_number { (Ty::named("usize"), item) } else { (item, value_ty) };
        // While the loop reads a list, the list has to stay the same.
        let mut source = iter;
        loop {
            if let Some(text) = self.text_of_bytes(source) {
                source = text;
                continue;
            }
            source = match &source.kind {
                ExprKind::Unary {
                    op: UnaryOp::Ref | UnaryOp::RefMut,
                    expr,
                } => expr,
                ExprKind::Index { object, index }
                    if matches!(index.kind, ExprKind::Range { .. }) =>
                {
                    object
                }
                _ => break,
            };
        }
        let is_built_in =
            !matches!(inside, Ty::Named(name) | Ty::Generic(name, _) if name != "str");
        let looped = match &source.kind {
            ExprKind::Ident(name) if is_built_in => self
                .lookup(name)
                .filter(|&id| self.symbols[id].kind.is_local()),
            _ => None,
        };
        if let Some(id) = looped {
            self.looped.push(id);
        }
        self.scopes.push(HashMap::new());
        self.block_ends.push(body.span.end);
        let id = self.declare_local(binding, Kind::Binding, binding.span, item);
        self.symbols[id].visible = body.span;
        self.needed.insert(id);
        if let Some(value) = value.filter(|_| has_number) {
            self.numbers.insert(id, Span::new(binding.span.start, value.span.start));
        }
        if has_number || matches!(inside, Ty::Range(_)) {
            self.positions.steps.insert((id, Vec::new()));
        }
        let is_ascii = self.is_ascii(iter);
        let mut last = id;
        if let Some(value) = value {
            last = self.declare_local(value, Kind::Binding, value.span, value_ty);
            self.symbols[last].visible = body.span;
            if has_number {
                // Without it, the number would be the item.
                self.needed.insert(last);
            }
        }
        if is_ascii {
            self.ascii.extend([id, last]);
        }
        // A key in a map is never a `&mut`. A loop with its own `next` gives a new value each time.
        if is_built_in && matches!(self.symbols[last].ty, Ty::Ref { mutable: true, .. }) {
            self.cannot_move.insert(last);
        }
        self.block(body, false);
        self.block_ends.pop();
        self.scopes.pop();
        if looped.is_some() {
            self.looped.pop();
        }
    }

    // --- changing variables ---

    fn root(&self, place: &Expr) -> Option<(SymbolId, Span)> {
        match &place.kind {
            ExprKind::Ident(name) => self.lookup(name).map(|id| (id, place.span)),
            ExprKind::Field { object, .. } | ExprKind::Index { object, .. } => self.root(object),
            _ => None,
        }
    }

    /// Returns the type of the place that is changed.
    fn assign_to(&mut self, target: &Expr) -> Ty {
        if let ExprKind::Ident(name) = &target.kind {
            let Some(id) = self.lookup(name) else {
                self.unknown_name(name, target.span);
                return Ty::Unknown;
            };
            self.symbols[id].uses.push(target.span);
            self.symbols[id].writes += 1;
            self.change(id, target, "change");
            return self.symbols[id].ty.clone();
        }
        let reads_before = self
            .root(target)
            .map(|(id, _)| (id, self.symbols[id].reads));
        let ty = self.expr(target);
        if let Some((id, reads)) = reads_before {
            // `x.age = 1` doesn't count as using `x`, unless `x` points at something else.
            if self.symbols[id].ty.is_owned() {
                self.symbols[id].reads = reads;
                self.symbols[id].writes += 1;
            }
            self.change(id, target, "change");
        }
        ty
    }

    /// True for `users[0].name` if the items of `users` are pointers. The variable itself doesn't change
    /// then.
    fn is_behind_pointer(&self, place: &Expr, verb: &str) -> bool {
        let (ExprKind::Field { object, .. } | ExprKind::Index { object, .. }) = &place.kind else {
            return false;
        };
        let is_pointer = || {
            let value = self.values.iter().rfind(|(span, _)| *span == place.span);
            matches!(value, Some((_, Ty::Ref { .. })))
        };
        // A new value in the place of a pointer does change the variable.
        verb == "add to" && is_pointer() || self.is_behind_pointer(object, "add to")
    }

    /// Checks that a variable may be changed through this place, and remembers that it was.
    fn change(&mut self, id: SymbolId, place: &Expr, verb: &str) {
        self.symbols[id].changed = true;
        // Lints are only about the open file, and so are the values that this needs.
        if self.file > 0 || self.is_behind_pointer(place, verb) {
            return;
        }
        let symbol = &self.symbols[id];
        let name = symbol.name.clone();
        // A method that is called on a pointer changes what the pointer leads to.
        let is_pointer = matches!(symbol.ty, Ty::Ref { .. });
        let direct = matches!(place.kind, ExprKind::Ident(_)) && !(verb == "add to" && is_pointer);
        let is_let = symbol.kind == Kind::Let { mutable: false };
        let is_fixed = matches!(symbol.kind, Kind::Param | Kind::Binding) && name != "self";
        let through_view = matches!(symbol.ty, Ty::Ref { mutable: false, .. });
        if is_let && (direct || symbol.ty.is_owned()) {
            let at = symbol.span.start;
            self.error(
                "not-mutable",
                format!("can't {verb} `{name}`, because it isn't declared with `let mut`"),
                place.span,
            );
            self.help(format!("write `let mut {name}`"));
            self.fix(
                format!("Declare `{name}` with `let mut`"),
                false,
                vec![(Span::new(at, at), "mut ".to_string())],
            );
        } else if is_fixed && (direct || symbol.ty.is_owned()) {
            let (what, block, start) = match symbol.kind {
                Kind::Param => ("a parameter", "function", self.function.body.start),
                _ => ("a variable without `let`", "block", symbol.visible.start),
            };
            self.error(
                "not-mutable",
                format!("can't {verb} `{name}`, because {what} never changes"),
                place.span,
            );
            if self.cannot_move.contains(&id) {
                return;
            }
            let line = format!("let mut {name} = {name}");
            self.help(format!("write `{line}` at the start of the {block}"));
            let at = Span::new(start + 1, start + 1);
            let title = format!("Add `{line}` at the start of the {block}");
            self.fix(title, false, vec![(at, format!("\n{line}\n"))]);
        } else if !direct && through_view {
            let ty = symbol.ty.clone();
            self.error(
                "not-mutable",
                format!("can't {verb} this, because `{name}` is a read-only `{ty}`"),
                place.span,
            );
        } else if self.looped.contains(&id) && (direct || verb == "add to") {
            self.error(
                "changed-in-loop",
                format!("`{name}` can't change while this loop is reading it"),
                place.span,
            );
            let is_text = self.symbols[id].ty.receiver() == On::Text;
            let second = if is_text { "text" } else { "list" };
            self.help(format!(
                "collect the changes in a second {second}, then update `{name}` after the loop"
            ));
        }
    }

    // --- slices of text ---

    fn place(&self, expr: &Expr) -> Option<Place> {
        match &expr.kind {
            ExprKind::Ident(name) => Some((self.lookup(name)?, Vec::new())),
            ExprKind::Field { object, field } => {
                let (id, mut fields) = self.place(object)?;
                fields.push(field.name.clone());
                Some((id, fields))
            }
            _ => None,
        }
    }

    /// Adds the variables and fields in an expression. The ones in a call belong to that call.
    fn add_places(&self, expr: &Expr, found: &mut Vec<Place>) {
        if let Some(place) = self.place(expr) {
            return found.push(place);
        }
        match &expr.kind {
            ExprKind::Unary { expr, .. } | ExprKind::Cast { expr, .. } => {
                self.add_places(expr, found);
            }
            ExprKind::Field { object, .. } => self.add_places(object, found),
            ExprKind::Range { start, end, .. } => {
                start
                    .iter()
                    .chain(end)
                    .for_each(|e| self.add_places(e, found));
            }
            ExprKind::Binary {
                left: a, right: b, ..
            }
            | ExprKind::Index {
                object: a,
                index: b,
            } => {
                self.add_places(a, found);
                self.add_places(b, found);
            }
            _ => {}
        }
    }

    fn places(&self, expr: &Expr) -> Vec<Place> {
        let mut found = Vec::new();
        self.add_places(expr, &mut found);
        found
    }

    fn remember_call(&mut self, callee: &Expr, args: &[CallArg], ty: &Ty) {
        let mut places = Vec::new();
        args.iter()
            .for_each(|arg| self.add_places(&arg.value, &mut places));
        let mut is_check = *ty == Ty::named("bool");
        let mut last = None;
        match &callee.kind {
            // This only shows it.
            ExprKind::Ident(name) if name == "print" => return,
            ExprKind::Field { object, field } => {
                self.add_places(object, &mut places);
                let bytes = self.texts_of_bytes(object);
                let is_text = self.type_of_value(object).receiver() == On::Text;
                if is_text || bytes.is_some() {
                    places.extend(bytes.into_iter().flatten());
                    // `text.is_empty()` says nothing about its characters.
                    is_check = false;
                    let number = args.last().map(|arg| split_number(&arg.value).1);
                    last = match field.name.as_str() {
                        "byte" | "get" => number,
                        "slice" => number.map(|end| end - 1),
                        _ => None,
                    };
                }
            }
            _ => {}
        }
        if is_check {
            self.positions.checked.extend(places.iter().cloned());
        }
        self.positions.calls.push((places, last));
    }

    /// The text in `text.bytes()`.
    fn text_of_bytes<'e>(&self, expr: &'e Expr) -> Option<&'e Expr> {
        let ExprKind::Call { callee, args } = &expr.kind else {
            return None;
        };
        match &callee.kind {
            ExprKind::Field { object, field } if field.name == "bytes" && args.is_empty() => {
                let is_text = self.type_of_value(object).receiver() == On::Text;
                is_text.then_some(&**object)
            }
            _ => None,
        }
    }

    /// The same for its places, also for a variable that was made with it.
    fn texts_of_bytes(&self, expr: &Expr) -> Option<Vec<Place>> {
        if let ExprKind::Ident(name) = &expr.kind {
            return self.positions.bytes.get(&self.lookup(name)?).cloned();
        }
        self.text_of_bytes(expr).map(|text| self.places(text))
    }

    /// Remembers `text.bytes()[i]`, which looks at the text like `text.byte(i)`.
    fn remember_byte(&mut self, bytes: &Expr, index: &Expr) {
        let Some(mut places) = self.texts_of_bytes(bytes) else {
            return;
        };
        self.add_places(index, &mut places);
        let last = match &index.kind {
            ExprKind::Range { end, with_last, .. } => {
                end.as_ref().map(|end| split_number(end).1 - i128::from(!with_last))
            }
            _ => Some(split_number(index).1),
        };
        self.positions.calls.push((places, last));
    }

    /// Remembers `text[i..i + 1]` or `text[i..=i]` if nothing so far can know which character is at `i`.
    fn remember_slice(&mut self, span: Span, text: &Expr, index: &Expr) {
        let ExprKind::Range {
            start: Some(start),
            end: Some(end),
            with_last,
        } = &index.kind
        else {
            return;
        };
        if !is_window(start, end) || self.is_ascii(text) {
            return;
        }
        let (texts, starts) = (self.places(text), self.places(start));
        let given = |places: &[Place], wanted: &[Place]| {
            let is_in = |a: &Place, b: &Place| a.0 == b.0 && b.1.starts_with(&a.1);
            let has = |b: &Place| places.iter().any(|a| is_in(a, b) || is_in(b, a));
            wanted.iter().any(has)
        };
        let ((base, _), (end_base, after)) = (split_number(start), split_number(end));
        // `text[i..=i]` is `text[i..i + 1]`.
        let after = after + i128::from(*with_last);
        let is_fixed = same_value(base, end_base);
        let can_look = |(call, last): &(Vec<Place>, Option<i128>)| {
            let is_too_short = last.is_some_and(|last| is_fixed && last < after - 1);
            !is_too_short && given(call, &texts) && given(call, &starts)
        };
        if given(&self.positions.checked, &texts) || self.positions.calls.iter().any(can_look) {
            return;
        }
        // `.slice` leaves out its end.
        let is_simple = matches!(
            end.kind,
            ExprKind::Ident(_) | ExprKind::Literal(_) | ExprKind::Field { .. } | ExprKind::Call { .. } | ExprKind::Index { .. }
                | ExprKind::Binary { op: BinaryOp::Add | BinaryOp::Sub, .. }
        );
        let (open, one_more) = match (with_last, is_simple) {
            (false, _) => ("", ""),
            (true, true) => ("", " + 1"),
            (true, false) => ("(", ") + 1"),
        };
        let is_param = |&(id, _): &Place| self.symbols[id].kind == Kind::Param;
        let param = self.place(text).filter(|place| place.1.is_empty());
        self.positions.slices.push(Slice {
            span,
            start: starts,
            param: param.filter(is_param).map(|(id, _)| id),
            edits: vec![
                (Span::new(span.start, span.start), "(".to_string()),
                (
                    Span::new(text.span.end, start.span.start),
                    ".slice(".to_string(),
                ),
                (Span::new(start.span.end, end.span.start), format!(", {open}")),
                (
                    Span::new(end.span.end, span.end),
                    format!("{one_more}) else \"\")"),
                ),
            ],
        });
    }

    /// True for text that can only have ASCII in it, where every character is one byte. Also for a list
    /// of such texts, and for numbers.
    fn is_ascii(&self, expr: &Expr) -> bool {
        let is_ascii = match &expr.kind {
            ExprKind::Literal(Literal::Str(text)) => text.is_ascii(),
            ExprKind::Literal(Literal::Char(c)) => c.is_ascii(),
            ExprKind::Literal(_) => true,
            ExprKind::Format(parts) => parts.iter().all(|part| match part {
                FormatPart::Text(text) => text.is_ascii(),
                FormatPart::Value { expr: value, .. } => self.is_ascii(value),
            }),
            ExprKind::Ident(name) => self
                .lookup(name)
                .is_some_and(|id| self.ascii.contains(&id) || self.symbols[id].ty.is_plain_value()),
            ExprKind::List(items) => items.iter().all(|item| self.is_ascii(item)),
            ExprKind::ArrayRepeat { value, .. } => self.is_ascii(value),
            ExprKind::Map(entries) => entries
                .iter()
                .all(|(key, value)| self.is_ascii(key) && self.is_ascii(value)),
            ExprKind::Unary { expr, .. } => self.is_ascii(expr),
            ExprKind::If {
                then_branch,
                else_branch: Some(other),
                ..
            } => {
                self.gives_ascii(then_branch)
                    && match &**other {
                        ElseBranch::If(expr) => self.is_ascii(expr),
                        ElseBranch::Block(block) | ElseBranch::Named(_, block) => self.gives_ascii(block),
                    }
            }
            ExprKind::When { arms, .. } => arms.iter().all(|arm| self.gives_ascii(&arm.body)),
            ExprKind::ElseBlock { expr, block, .. } => self.is_ascii(expr) && self.gives_ascii(block),
            ExprKind::Range { start, end, .. } => start.iter().chain(end).all(|e| self.is_ascii(e)),
            ExprKind::Index {
                object: a,
                index: b,
            }
            | ExprKind::Binary {
                left: a, right: b, ..
            }
            | ExprKind::Ternary {
                then_expr: a,
                else_expr: b,
                ..
            }
            | ExprKind::ElseValue {
                expr: a,
                fallback: b,
            } => self.is_ascii(a) && self.is_ascii(b),
            ExprKind::Call { callee, args } => {
                let is_made_of_ascii = match &callee.kind {
                    ExprKind::Ident(name) => name == "str",
                    // `"a b".split(" ")`, but not a method of a struct.
                    ExprKind::Field { object, .. } => self.is_ascii(object),
                    _ => false,
                };
                is_made_of_ascii && args.iter().all(|arg| self.is_ascii(&arg.value))
            }
            _ => false,
        };
        is_ascii || self.type_of_value(expr).is_plain_value()
    }

    /// The same for a block that is only a value, or that gives none, such as `{ return }`.
    fn gives_ascii(&self, block: &Block) -> bool {
        match &block.stmts[..] {
            [
                Stmt {
                    kind: StmtKind::Expr { expr: value, .. },
                    ..
                },
            ] => self.is_ascii(value),
            _ => block_exits(block, &self.function.ends),
        }
    }

    /// The type of a value that was read before, in the open file.
    fn type_of_value(&self, expr: &Expr) -> Ty {
        if self.file > 0 {
            return Ty::Unknown;
        }
        let value = self.values.iter().rfind(|(span, _)| *span == expr.span);
        value.map_or(Ty::Unknown, |(_, ty)| ty.clone())
    }

    /// True if a way through this has no value, as in `load() else err { print(err) }` or `if ok { 1 } else { print(2) }`. At the
    /// end of a closure, that is a statement, and the closure gives nothing.
    fn can_end_without_value(&self, last: &Expr) -> bool {
        let has_none = |block: &Block| match block.stmts.last().map(|stmt| &stmt.kind) {
            _ if block_exits(block, &self.function.ends) => false,
            Some(StmtKind::Expr { expr, has_semi: false }) => self.type_of_value(expr) == Ty::Void,
            _ => true,
        };
        match &last.kind {
            ExprKind::ElseBlock { block, .. } => has_none(block),
            ExprKind::If { then_branch, else_branch, .. } => {
                has_none(then_branch)
                    || match else_branch.as_deref() {
                        Some(ElseBranch::If(nested)) => self.can_end_without_value(nested),
                        Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => has_none(block),
                        None => true,
                    }
            }
            ExprKind::When { arms, .. } => arms.iter().any(|arm| has_none(&arm.body)),
            _ => false,
        }
    }

    fn report_slices(&mut self) {
        for slice in std::mem::take(&mut self.slices) {
            // Only this module can call a function without `pub`, so all of its texts are known.
            let is_known = |param: SymbolId| {
                let mut functions = self.params_of.iter();
                let function = functions.find(|(_, params)| params.contains(&param));
                function.is_some_and(|(id, _)| {
                    let function = &self.symbols[*id];
                    // A function of a trait can be called through it anywhere.
                    let is_only_here = !function.is_pub && function.stands_for.is_empty();
                    is_only_here && !self.passed_on.contains(id)
                })
            };
            let given = slice.param.filter(|&param| is_known(param));
            if given.is_some_and(|param| self.given_ascii.get(&param) == Some(&true)) {
                continue;
            }
            self.warn(
                "split-character",
                "this can cut a character in half, which stops the program",
                slice.span,
            );
            let (id, fields) = &slice.start[0];
            let place = [&[self.symbols[*id].name.clone()], &fields[..]]
                .concat()
                .join(".");
            self.note(format!(
                "`{place}` counts bytes, and a character such as `é` takes 2 of them"
            ));
            self.fix(
                "Use `.slice()`, which gives `\"\"` there",
                false,
                slice.edits,
            );
        }
    }

    // --- checks on expressions ---

    fn check_handled(&mut self, expr: &Expr, ty: &Ty) {
        if let Ty::Fails(_, err) = ty {
            let can_pass_on = self.function.can_fail && self.function.error == **err;
            let gives_nothing = matches!(&ty, Ty::Fails(ok, _) if **ok == Ty::Void);
            let ignore = if gives_nothing { ", or `else _ {}` if it doesn't matter" } else { "" };
            let handle = format!("add `else err {{ ... }}` to handle the `{err}`{ignore}");
            self.error(
                "unhandled-error",
                "this call can fail, and nothing handles the error",
                expr.span,
            );
            // `str.from_utf8` can only fail if it takes over a list.
            let took_bytes = matches!(&expr.kind, ExprKind::Call { callee, .. }
                if matches!(&callee.kind, ExprKind::Field { field, .. } if self.taken_over.contains(&field.span.start)));
            self.help(match can_pass_on {
                true => format!("{handle}, or put `try` before the call to pass it on"),
                false if took_bytes => format!("{handle}, or borrow the list with `&` to get a `str?`"),
                false => handle,
            });
        }
    }

    fn closes(&self, ty: &Ty) -> bool {
        closes(&self.symbols, &self.types, ty, &mut Vec::new())
    }

    /// True for a type with an `auto fn close` of its own. One that only holds something with a `close`
    /// doesn't count.
    fn has_close(&self, ty: &Ty) -> bool {
        let id = match ty {
            Ty::Named(name) | Ty::Generic(name, _) => self.types.get(name),
            _ => None,
        };
        id.is_some_and(|&id| {
            let mut children = self.symbols[id].children.iter();
            children.any(|&child| self.symbols[child].is_auto)
        })
    }

    /// True if something ends when this value closes. A `sync.Task` goes on without anybody who waits for it.
    fn ends_something(&self, ty: &Ty) -> bool {
        holds(&self.symbols, &self.types, ty, &mut Vec::new(), &|ty| match ty {
            Ty::Array(_, Len::Number(0)) | Ty::Ref { .. } => Some(false),
            Ty::Named(name) | Ty::Generic(name, _) => {
                let id = *self.types.get(name)?;
                self.is_from(id, "std/sync", "Task").then_some(false)
            }
            _ => None,
        })
    }

    /// Nothing keeps the result of `m.lock()` on a line by itself, so it closes before the next line.
    fn check_kept(&mut self, expr: &Expr, ty: &Ty) {
        if !is_new(expr) || !self.ends_something(ty) {
            return;
        }
        // A new name, because an earlier value with this one has to stay open.
        let mut names = std::iter::once("_guard".to_string())
            .chain((2..).map(|n| format!("_guard{n}")))
            .filter(|name| self.lookup(name).is_none());
        let name = names.next().unwrap_or_default();
        let at = expr.span.start;
        let message = format!("this `{ty}` closes right away, because nothing keeps it");
        self.warn("closes-right-away", message, expr.span);
        // `let _guard = open() else _ {}` needs a value from the block, and nobody knows which one.
        if matches!(expr.kind, ExprKind::ElseBlock { .. }) && self.can_end_without_value(expr) {
            self.help(format!(
                "to keep it open, write `let {name} = ` in front, and a value or a `return` at the end of the block after `else`"
            ));
            return;
        }
        self.help(format!(
            "write `let {name} = ` in front to keep it open until the end of the block"
        ));
        self.fix(
            format!("Keep it open with `let {name} = `"),
            false,
            vec![(Span::new(at, at), format!("let {name} = "))],
        );
    }

    /// Declares the variable of a `let` that gets this value.
    fn declare_with(&mut self, name: &Ident, mutable: bool, value: &Expr, full: Span, ty: Ty) {
        let is_ascii = !mutable && self.is_ascii(value);
        let function = self.function_in(value).filter(|_| !mutable);
        let bytes = self.texts_of_bytes(value);
        let id = self.declare_local(name, Kind::Let { mutable }, full, ty);
        self.positions.bytes.extend(bytes.map(|texts| (id, texts)));
        self.held.extend(function.map(|function| (id, function)));
        if is_ascii {
            self.ascii.insert(id);
        }
    }

    /// Visits `if let x = value { .. }` up to the end of its first block. Returns the type of the block, and the one of
    /// the error if `value` can fail.
    fn if_let(&mut self, cond: &Expr, block: &Block, other: Option<&ElseBranch>, is_value: bool) -> (Ty, Option<Ty>) {
        let ExprKind::Let {
            mutable,
            name,
            ty,
            value,
        } = &cond.kind
        else {
            self.expr(cond);
            self.check_constant(cond);
            return (self.block(block, is_value), None);
        };
        self.remember(cond.span, &Ty::named("bool"));
        let found = self.expr(value);
        if matches!(&found, Ty::Fails(ok, _) if matches!(**ok, Ty::Opt(_))) {
            self.error("unhandled-error", "this can give `none` and can also fail, so one `if let` isn't enough", value.span);
            self.help("handle the error first with `else err { ... }`, then ask for the value with `if let`");
        } else if !matches!(other, Some(ElseBranch::Block(_) | ElseBranch::Named(..))) {
            self.check_handled(value, &found);
        }
        self.check_else_length(value);
        let (mut found, err) = match found {
            Ty::Fails(ok, err) => (*ok, Some(*err)),
            found => (unwrap(value, found), None),
        };
        if let Some(ty) = ty {
            self.type_expr(ty);
            found = self.ty(ty);
            self.expect_call(value, &found, Before::TryOrElse);
        }
        self.scopes.push(HashMap::new());
        self.block_ends.push(block.span.end);
        self.declare_with(name, *mutable, value, cond.span, found);
        let last = self.block(block, is_value);
        self.block_ends.pop();
        self.scopes.pop();
        (last, err)
    }

    /// Visits the block of `else err { .. }`.
    fn block_with_error(&mut self, name: &Ident, block: &Block, err: Ty, is_value: bool) -> Ty {
        self.scopes.push(HashMap::new());
        self.block_ends.push(block.span.end);
        // Without an error, the compiler says that the name has to go.
        let is_no_error = err == Ty::Unknown;
        let id = self.declare_local(name, Kind::Binding, name.span, err);
        self.symbols[id].visible = block.span;
        self.symbols[id].reads += usize::from(is_no_error);
        let last = self.block(block, is_value);
        self.block_ends.pop();
        self.scopes.pop();
        last
    }

    /// Checks a block after `else` that goes on. `types` has the type that is needed, and the one that the block gives.
    fn check_else_goes_on(&mut self, block: &Block, hides_error: bool, types: Option<(&Ty, &Ty)>) {
        if hides_error {
            self.error("unhandled-error", "this block goes on, but doesn't say that there was an error", block.span);
            self.help("write `else err { ... }` to use the error, or `else _ { ... }` if it doesn't matter");
        }
        if let Some((needed, Ty::Void)) = types
            && !matches!(needed, Ty::Void | Ty::Unknown)
        {
            self.error("else-without-value", "this block has to give a value, or leave", block.span);
            self.help("write the value in its last line, or leave with `return`, `fail`, `break` or `continue`");
        }
    }

    /// `load() else _ { 0 }` is `load() else 0`. Only for all of a `let` or an assignment, where nothing comes after it.
    fn check_else_length(&mut self, value: &Expr) {
        let ExprKind::ElseBlock { expr, binding, block } = &value.kind else {
            return;
        };
        let [Stmt { kind: StmtKind::Expr { expr: only, has_semi: false }, .. }] = &block.stmts[..] else {
            return;
        };
        let is_name = |e: &Expr| matches!(&e.kind, ExprKind::Ident(name) if binding.as_ref().is_some_and(|b| b.name == *name));
        // For an `int? fails str`, a plain `else 0` isn't allowed.
        let is_clear = match self.type_of_value(expr) {
            Ty::Fails(ok, _) => !matches!(*ok, Ty::Opt(_) | Ty::Unknown),
            ty => matches!(ty, Ty::Opt(_)),
        };
        let number = match &only.kind {
            ExprKind::Unary { op: UnaryOp::Neg, expr } => expr,
            _ => only,
        };
        if !is_clear || !matches!(number.kind, ExprKind::Literal(_) | ExprKind::Ident(_)) || is_name(number) {
            return;
        }
        let start = binding.as_ref().map_or(block.span.start, |b| b.span.start);
        self.warn("long-else", "this block only gives a value", Span::new(start, block.span.end));
        self.help("write the value right after `else`");
        // `lint::check` has the text of the value, and puts it in the place of the block.
        self.fix("Write the value right after `else`", true, vec![(only.span, String::new())]);
    }

    fn check_zero(&mut self, divisor: &Expr) {
        if matches!(
            divisor.kind,
            ExprKind::Literal(Literal::Int { value: 0, .. })
        ) {
            self.warn("divide-by-zero", "this divides by zero", divisor.span);
        }
    }

    fn unknown_name(&mut self, name: &str, span: Span) {
        self.unknown(name, span, "unknown-name");
    }

    fn unknown(&mut self, name: &str, span: Span, rule: &'static str) {
        self.error(
            rule,
            format!("there is nothing called `{name}` here"),
            span,
        );
        let variant_of = self
            .symbols
            .iter()
            .find(|s| s.kind == Kind::Variant && s.name == name && s.module == self.module)
            .and_then(|s| s.parent)
            .map(|p| self.symbols[p].name.clone());
        if let Some(parent) = variant_of {
            self.help(format!("write `{parent}.{name}`"));
            self.fix(
                format!("Change to `{parent}.{name}`"),
                false,
                vec![(span, format!("{parent}.{name}"))],
            );
            return;
        }
        let mut known: Vec<String> = self.scopes.iter().flat_map(|s| s.keys().cloned()).collect();
        known.extend(self.globals.keys().cloned());
        known.extend(BUILTIN_FUNCTIONS.iter().map(|b| b.0.to_string()));
        known.sort();
        self.suggest(name, &known);
    }

    // --- expressions ---

    fn expr(&mut self, expr: &Expr) -> Ty {
        self.expr_in(expr, true)
    }

    /// `is_value` is false for an expression on a line of its own. The branches of an `if` don't
    /// need the same type there.
    fn expr_in(&mut self, expr: &Expr, is_value: bool) -> Ty {
        let ty = self.type_of(expr, is_value);
        self.remember(expr.span, &ty);
        ty
    }

    fn remember(&mut self, span: Span, ty: &Ty) {
        if self.file == 0 {
            self.values.push((span, ty.clone()));
        }
    }

    fn type_of(&mut self, expr: &Expr, is_value: bool) -> Ty {
        match &expr.kind {
            ExprKind::Literal(lit) => literal_type(lit),
            ExprKind::Format(parts) => {
                for part in parts {
                    if let FormatPart::Value { expr: value, .. } = part {
                        self.expr(value);
                    }
                }
                Ty::named("str")
            }
            ExprKind::Ident(name) => self.name(name, expr.span),
            ExprKind::List(items) => {
                let mut types = Vec::new();
                for item in items {
                    let ty = self.expr_like(item, types.first().unwrap_or(&Ty::Void));
                    types.push(ty);
                }
                // The first item decides.
                let own = types.iter().find_map(|ty| types[0].before(ty));
                let ty = own.or_else(|| types.into_iter().next()).unwrap_or(Ty::Unknown);
                Ty::List(Box::new(ty))
            }
            ExprKind::ArrayRepeat { value, len } => {
                let item = self.expr(value);
                self.length(len);
                Ty::Array(Box::new(item), Len::new(len))
            }
            ExprKind::Map(entries) => {
                let mut first = None;
                for (key, value) in entries {
                    let (k, v) = first.clone().unwrap_or((Ty::Void, Ty::Void));
                    let found = (self.expr_like(key, &k), self.expr_like(value, &v));
                    let (k, v) = first.get_or_insert_with(|| found.clone());
                    *k = k.before(&found.0).unwrap_or_else(|| k.clone());
                    *v = v.before(&found.1).unwrap_or_else(|| v.clone());
                }
                let (key, value) = first.unwrap_or((Ty::Unknown, Ty::Unknown));
                Ty::Map(Box::new(key), Box::new(value))
            }
            ExprKind::Unary { op, expr: inner } => self.unary(*op, inner),
            ExprKind::Binary { left, op, right } => self.binary(expr, left, *op, right),
            ExprKind::Cast { expr, ty } => {
                self.expr(expr);
                self.type_expr(ty);
                self.ty(ty)
            }
            ExprKind::Range { start: first, end, .. } => {
                let start = first.as_ref().map(|start| self.expr(start).read());
                let end = end.as_ref().map(|end| match &start {
                    Some(start) => self.expr_like(end, start).read(),
                    None => self.expr(end).read(),
                });
                let ty = match (start, end) {
                    (Some(Ty::AnyInt), Some(end)) => end,
                    // `'a'..end`, where the letter is a `u8`.
                    (_, Some(end)) if end == Ty::named("u8") && first.as_deref().is_some_and(is_letter) => end,
                    (Some(ty), _) | (None, Some(ty)) => ty,
                    (None, None) => Ty::named("usize"),
                };
                Ty::Range(Box::new(ty))
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.expr(cond);
                self.check_constant(cond);
                let a = self.expr(then_expr);
                let b = self.expr_like(else_expr, &a);
                either(a, b)
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let (a, err) = self.if_let(cond, then_branch, else_branch.as_deref(), is_value);
                match else_branch.as_deref() {
                    Some(ElseBranch::If(nested)) => {
                        let b = self.expr_in(nested, is_value);
                        if is_value && a.decides() {
                            self.expect(nested, &a);
                        }
                        either(a, b)
                    }
                    Some(ElseBranch::Block(block)) => {
                        let b = self.block(block, is_value);
                        if err.is_some() && !block_exits(block, &self.function.ends) {
                            self.check_else_goes_on(block, true, None);
                        }
                        if is_value && a.decides() {
                            self.expect_last(block, &a);
                        }
                        either(a, b)
                    }
                    Some(ElseBranch::Named(name, block)) => {
                        let b = self.block_with_error(name, block, err.unwrap_or(Ty::Unknown), is_value);
                        if is_value && a.decides() {
                            self.expect_last(block, &a);
                        }
                        either(a, b)
                    }
                    None => Ty::Void,
                }
            }
            ExprKind::When { scrutinee, arms } => self.when(expr, scrutinee, arms, is_value),
            ExprKind::Call { callee, args } => {
                let ty = self.call(expr, callee, args);
                self.remember_call(callee, args, &ty);
                if self.is_exit(callee) {
                    self.function.ends.push(expr.span);
                }
                ty
            }
            ExprKind::Field { object, field } => self.field(object, field),
            ExprKind::Index { .. } | ExprKind::TypeArgs { .. } if self.names_type(expr) => {
                let (object, given) = self.split_types(expr);
                if let ExprKind::Field { object, field } = &object.kind {
                    let ty = self.field_with(object, field, given.clone());
                    return match (ty, given) {
                        (Ty::TypeName(name, _), Some(given)) => Ty::TypeName(name, given),
                        (ty, _) => ty,
                    };
                }
                if let Some(id) = self.item_named(object)
                    && self.symbols[id].kind == Kind::Fn
                    && let ExprKind::Ident(name) = &object.kind
                    && let Some(used) = self.lookup(name)
                {
                    self.use_symbol(used, object.span);
                    return self.value_of(id, object.span, given);
                }
                match (self.expr(object), given) {
                    (Ty::TypeName(name, _), Some(given)) => Ty::TypeName(name, given),
                    (ty, _) => ty,
                }
            }
            ExprKind::TypeArgs { object, args } => {
                args.iter().for_each(|ty| self.type_expr(ty));
                self.expr(object);
                Ty::Unknown
            }
            ExprKind::Index { object, index } => {
                let ty = self.expr(object);
                let item = self.item_at(ty.clone(), index);
                if ty.receiver() == On::Text {
                    self.remember_slice(expr.span, object, index);
                }
                self.remember_byte(object, index);
                item
            }
            ExprKind::Try(inner) => {
                let ty = self.expr(inner);
                if !self.function.can_fail {
                    self.error(
                        "cannot-fail",
                        "`try` only works in a function that declares `fails`",
                        Span::new(expr.span.start, expr.span.start + 3),
                    );
                }
                let (ok, err) = match ty {
                    Ty::Fails(ok, err) => (*ok, *err),
                    _ => (Ty::Unknown, Ty::Unknown),
                };
                if let Some(said) = &mut self.said {
                    note_first(&mut said.fails, &err);
                }
                ok
            }
            ExprKind::ElseValue { expr, fallback } => {
                let ty = self.expr(expr);
                let other = self.expr_like(fallback, &unwrap(expr, ty.clone()));
                if let Ty::Fails(ok, err) = &ty
                    && matches!(**ok, Ty::Opt(_))
                {
                    let can_pass_on = self.function.can_fail && self.function.error == **err;
                    let handle = if can_pass_on { "`try` or " } else { "" };
                    self.error(
                        "unhandled-error",
                        "a fallback value would hide the error here",
                        expr.span,
                    );
                    self.help(format!(
                        "handle the error first with {handle}`else err {{ ... }}`, then the `none`"
                    ));
                }
                either(unwrap(expr, ty), other)
            }
            ExprKind::ElseBlock {
                expr,
                binding,
                block,
            } => {
                let ty = self.expr(expr);
                let other = match (binding, &ty) {
                    (Some(name), Ty::Fails(_, err)) => self.block_with_error(name, block, (**err).clone(), is_value),
                    (Some(name), _) => self.block_with_error(name, block, Ty::Unknown, is_value),
                    (None, _) => self.block(block, is_value),
                };
                let hides_error = binding.is_none() && matches!(ty, Ty::Fails(..));
                let given = unwrap(expr, ty);
                if block_exits(block, &self.function.ends) {
                    return given;
                }
                self.check_else_goes_on(block, hides_error, is_value.then_some((&given, &other)));
                if !is_value {
                    return given;
                }
                if given.decides() {
                    self.expect_last(block, &given);
                }
                either(given, other)
            }
            ExprKind::Block(block) => self.block(block, is_value),
            ExprKind::Closure(closure) => self.closure(closure, expr.span),
            // Only the condition of an `if`, see `if_let`.
            ExprKind::Let { .. } => Ty::named("bool"),
        }
    }

    /// The types of its parameters and of what it gives are in `closures`, if the call around it knows them. Its type is
    /// unknown if a part of it is, and then `closures` has the rest.
    fn closure(&mut self, closure: &Closure, span: Span) -> Ty {
        let mut known = self
            .closures
            .remove(&span)
            .unwrap_or(KnownClosure::new(Vec::new(), Ty::Unknown));
        self.scopes.push(HashMap::new());
        let mut params = Vec::new();
        for (i, param) in closure.params.iter().enumerate() {
            let ty = match &param.ty {
                Some(ty) => {
                    self.type_expr(ty);
                    self.ty(ty)
                }
                None => known.gets.get(i).cloned().unwrap_or(Ty::Unknown),
            };
            params.push((None, ty.clone(), String::new()));
            let id = self.declare_local(&param.name, Kind::Param, param.name.span, ty);
            self.symbols[id].visible = closure.body.span;
        }
        // A `return` in there leaves the closure. What it can give and fail with isn't checked here.
        let function = &mut self.function;
        let outside = (function.returns_value, function.can_fail);
        (function.returns_value, function.can_fail) = (true, true);
        let result = std::mem::replace(&mut function.result, known.gives);
        let error = std::mem::replace(&mut function.error, Ty::Unknown);
        let said = self.said.replace(SaidByClosure::default());
        self.tell_last(&closure.body, &self.function.result.clone());
        let mut last = self.block(&closure.body, true).settled();
        if let Some(Stmt { kind: StmtKind::Expr { expr, has_semi: false }, .. }) = closure.body.stmts.last()
            && self.can_end_without_value(expr)
        {
            last = Ty::Void;
        }
        let body = std::mem::replace(&mut self.said, said).unwrap_or_default();
        let function = &mut self.function;
        (function.returns_value, function.can_fail) = outside;
        (function.result, function.error) = (result, error);
        self.scopes.pop();
        let has_value = matches!(
            closure.body.stmts.last(),
            Some(Stmt {
                kind: StmtKind::Expr {
                    has_semi: false,
                    ..
                },
                ..
            })
        );
        known.gives = match body.gives {
            Some(ty) if !has_value || ty.is_known() && !becomes_own_text(&ty, &last) => ty,
            _ if has_value => last,
            _ => Ty::Void,
        };
        let part = |ty: &Ty| {
            if *ty == Ty::Void || ty.is_known() {
                ty.clone()
            } else {
                Ty::Unknown
            }
        };
        let mut results = vec![("->", part(&known.gives), String::new())];
        results.extend(body.fails.map(|ty| ("fails", part(&ty), String::new())));
        known.ty = Ty::function(FnTy {
            params,
            results,
            is_closure: false,
        });
        let ty = part(&known.ty);
        self.closures.insert(span, known);
        ty
    }

    /// Writes down what the closures in a value get, before it is read. `ty` is what is expected of the value, so this looks
    /// in the same places as `expect`.
    fn tell_closures(&mut self, value: &Expr, ty: &Ty) {
        match &value.kind {
            ExprKind::Closure(_) => {
                if let Some(f) = wanted_function(ty) {
                    let gets = f.params.iter().map(|param| param.1.clone()).collect();
                    let gives = f
                        .results
                        .iter()
                        .find(|r| r.0 == "->")
                        .map_or(Ty::Void, |r| r.1.clone());
                    self.closures
                        .insert(value.span, KnownClosure::new(gets, gives));
                }
            }
            ExprKind::Unary {
                op: UnaryOp::Ref | UnaryOp::RefMut,
                expr,
            } => self.tell_closures(expr, ty.target()),
            ExprKind::List(items) => {
                if let Some(item) = ty.item() {
                    items
                        .iter()
                        .for_each(|value| self.tell_closures(value, &item));
                }
            }
            ExprKind::ArrayRepeat { value, .. } => {
                if let Some(item) = ty.item() {
                    self.tell_closures(value, &item);
                }
            }
            ExprKind::Map(entries) => {
                let map = if let Ty::Opt(inner) = ty {
                    &**inner
                } else {
                    ty
                };
                if let Ty::Map(_, item) = map {
                    entries
                        .iter()
                        .for_each(|(_, value)| self.tell_closures(value, item));
                }
            }
            ExprKind::Ternary {
                then_expr,
                else_expr,
                ..
            } => {
                self.tell_closures(then_expr, ty);
                self.tell_closures(else_expr, ty);
            }
            ExprKind::If {
                then_branch,
                else_branch,
                ..
            } => {
                self.tell_last(then_branch, ty);
                match else_branch.as_deref() {
                    Some(ElseBranch::If(nested)) => self.tell_closures(nested, ty),
                    Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => self.tell_last(block, ty),
                    None => {}
                }
            }
            ExprKind::When { arms, .. } => {
                arms.iter().for_each(|arm| self.tell_last(&arm.body, ty))
            }
            ExprKind::Block(block) => self.tell_last(block, ty),
            // `let adders: [fn(int) -> int] = numbers.map(|n| |m| n + m)`: this closure gives closures.
            ExprKind::Call { callee, args } => {
                if let (ExprKind::Field { field, .. }, [arg], Some(item)) =
                    (&callee.kind, &args[..], ty.item())
                    && field.name == "map"
                    && wanted_function(&item).is_some()
                {
                    self.closures
                        .insert(arg.value.span, KnownClosure::new(Vec::new(), item));
                }
            }
            _ => {}
        }
    }

    fn tell_last(&mut self, block: &Block, ty: &Ty) {
        if let Some(Stmt {
            kind:
                StmtKind::Expr {
                    expr,
                    has_semi: false,
                },
            ..
        }) = block.stmts.last()
        {
            self.tell_closures(expr, ty);
        }
    }

    /// What a `return` or a `fail` has to be. In a closure, that may be for its body to say.
    fn expect_at_exit(&mut self, value: &Expr, ty: Ty) {
        if self.said.is_none() || ty.is_known() {
            self.expect(value, &ty);
        }
    }

    /// Reads a value that has to have the same type as `other`.
    fn expr_like(&mut self, expr: &Expr, other: &Ty) -> Ty {
        self.tell_closures(expr, other);
        let ty = self.expr(expr);
        if other.decides() {
            self.expect(expr, other);
        }
        ty
    }

    /// Passes down the type that is expected of a value, in the same places as the checker does.
    /// That can change the types in the generic calls inside it. The type is unknown when something
    /// is expected, but there is no way to tell what.
    fn expect(&mut self, expr: &Expr, ty: &Ty) {
        let ty = &ty.settled();
        if self.file == 0 && !self.decides_param && matches!(expr.kind, ExprKind::Call { .. } | ExprKind::Field { .. }) {
            let (place, whole) = match ty {
                Ty::Opt(inner) => (JsonPlace::CanBeNone, &**inner),
                _ if self.is_reading => (JsonPlace::Compared, ty),
                _ => (JsonPlace::Taken, ty),
            };
            if self.is_json(whole) {
                self.json_places.push((expr.span, place));
            }
        }
        match &expr.kind {
            ExprKind::Unary {
                op: UnaryOp::Neg | UnaryOp::BitNot,
                expr,
            } => self.expect(expr, ty),
            ExprKind::Binary { left, op, right }
                if !is_comparison(*op) && !matches!(op, BinaryOp::And | BinaryOp::Or) =>
            {
                self.expect(left, ty);
                self.expect(right, ty);
            }
            ExprKind::Ternary {
                then_expr,
                else_expr,
                ..
            } => {
                self.expect(then_expr, ty);
                self.expect(else_expr, ty);
            }
            ExprKind::If {
                then_branch,
                else_branch,
                ..
            } => {
                self.expect_last(then_branch, ty);
                match else_branch.as_deref() {
                    Some(ElseBranch::If(nested)) => self.expect(nested, ty),
                    Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => self.expect_last(block, ty),
                    None => {}
                }
            }
            ExprKind::When { arms, .. } => {
                arms.iter().for_each(|arm| self.expect_last(&arm.body, ty));
            }
            ExprKind::Block(block) => self.expect_last(block, ty),
            ExprKind::Try(_) => {
                self.expect_call(expr, ty, Before::Nothing);
            }
            ExprKind::ElseValue { expr: call, .. } | ExprKind::ElseBlock { expr: call, .. } => {
                let has_name = matches!(expr.kind, ExprKind::ElseBlock { binding: Some(_), .. });
                let before = if has_name { Before::TryOrElse } else { Before::OnlyElse };
                let Some(result) = self.expect_call(call, ty, before) else {
                    return;
                };
                let value = unwrap(call, result);
                self.remember(expr.span, &value);
                match &expr.kind {
                    ExprKind::ElseValue { fallback, .. } if value.decides() => self.expect(fallback, &value),
                    ExprKind::ElseBlock { block, .. } if value.decides() => self.expect_last(block, &value),
                    _ => {}
                }
            }
            ExprKind::List(items) => {
                if let Some(item) = ty.item() {
                    items.iter().for_each(|i| self.expect(i, &item));
                }
            }
            ExprKind::ArrayRepeat { value, .. } => {
                if let Some(item) = ty.item() {
                    self.expect(value, &item);
                }
            }
            ExprKind::Map(entries) => {
                let map = match ty {
                    Ty::Opt(inner) => inner,
                    other => other,
                };
                let (key, value) = match map {
                    Ty::Map(key, value) => (&**key, &**value),
                    Ty::Unknown => (ty, ty),
                    _ => return,
                };
                for (k, v) in entries {
                    self.expect(k, key);
                    self.expect(v, value);
                }
            }
            ExprKind::Call { .. } => {
                let is_copy = copied_by(expr).is_some_and(|text| matches!(text.kind, ExprKind::Ident(_)));
                if self.file == 0 && is_copy && !self.is_reading && ty.is_own_text() {
                    self.text_copies.push(expr.span);
                }
                self.expect_call(expr, ty, Before::Nothing);
            }
            ExprKind::Ident(_) | ExprKind::Field { .. } => {
                self.expect_result(expr, &[], ty, Before::Nothing);
            }
            ExprKind::Closure(closure) => {
                let Some(f) = wanted_function(ty) else { return };
                let (gives, fails) = match f.result() {
                    Ty::Fails(ok, err) => (*ok, *err),
                    ok => (ok, Ty::Void),
                };
                for (value, is_error) in exits_of(&closure.body) {
                    let ty = if is_error { &fails } else { &gives };
                    if ty.is_known() {
                        self.expect(value, ty)
                    }
                }
                if gives.is_known() {
                    self.expect_last(&closure.body, &gives)
                }
            }
            ExprKind::Unary { op: UnaryOp::Ref, expr: text } => {
                let is_read = self.is_reading && matches!(text.kind, ExprKind::Ident(_)) && ty.is_own_text();
                if self.file == 0 && is_read {
                    self.text_reads.push(expr.span);
                }
                self.expect_behind(text, ty);
            }
            ExprKind::Unary { op: UnaryOp::RefMut, expr: made } => self.expect_behind(made, ty),
            ExprKind::Cast { expr: letter, ty: to } if !self.decides_param => self.check_letter_cast(expr, letter, to, ty),
            _ => {}
        }
    }

    /// Whether this is the `Json` of `std/json`.
    fn is_json(&self, ty: &Ty) -> bool {
        let Ty::Named(name) = ty else { return false };
        let of_json = |id: &SymbolId| {
            let symbol = &self.symbols[*id];
            symbol.name == "Json" && self.paths.get(symbol.module).is_some_and(|path| path == "std/json")
        };
        self.types.get(name).is_some_and(of_json)
    }

    /// Like `expect` for `made` in `&made`, where the pointer should have the type `ty`. A place such as `&user.name`
    /// already has a type, as in `types::pointee_expected`.
    fn expect_behind(&mut self, made: &Expr, ty: &Ty) {
        let is_place = matches!(
            made.kind,
            ExprKind::Ident(_) | ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::Unary { op: UnaryOp::Deref, .. }
        );
        let ty = match ty {
            Ty::Opt(inner) => inner,
            other => other,
        };
        match ty {
            _ if is_place => {}
            Ty::Ref { inner, .. } => self.expect(made, inner),
            Ty::Unknown => self.expect(made, ty),
            // `ages.contains(&Pair(a: "x", b: 1))` only reads the key, so a pointer to one is enough.
            _ if self.is_reading => self.expect(made, ty),
            _ => {}
        }
    }

    /// `b == 'a' as u8` is `b == 'a'`. `ty` is the type that is needed there.
    fn check_letter_cast(&mut self, whole: &Expr, letter: &Expr, to: &TypeExpr, ty: &Ty) {
        let byte = Ty::named("u8");
        let is_needed = *ty == byte || *ty == Ty::opt(byte.clone());
        if !is_needed || !is_letter(letter) || self.ty(to) != byte {
            return;
        }
        if self.lints.iter().rev().any(|l| l.rule == "letter-cast" && l.span == whole.span) {
            return;
        }
        self.warn("letter-cast", "a letter fits a `u8` without `as u8`", whole.span);
        self.help("leave out the `as u8`");
        let rest = Span::new(letter.span.end, whole.span.end);
        self.fix("Leave out the `as u8`", true, vec![(rest, String::new())]);
    }

    /// Like `expect`, for a call that can have a `try` before it. Returns the type of the result if that says
    /// more than before. For a call before `else` or `try`, the type is what is expected after them.
    fn expect_call(&mut self, expr: &Expr, ty: &Ty, before: Before) -> Option<Ty> {
        let result = match &expr.kind {
            ExprKind::Call { callee, args } => {
                let callee = bracket_types(callee).map_or(&**callee, |(callee, _)| callee);
                self.expect_result(callee, args, ty, before)?
            }
            ExprKind::Try(inner) => match self.expect_call(inner, ty, Before::TryOrElse)? {
                Ty::Fails(ok, _) => *ok,
                _ => return None,
            },
            _ => return None,
        };
        self.remember(expr.span, &result);
        Some(result)
    }

    /// Like `expect`, where a text is only read, so it isn't copied: `name == &other`, `ages.get(&name)`.
    fn expect_to_read(&mut self, expr: &Expr, ty: &Ty) {
        let before = std::mem::replace(&mut self.is_reading, true);
        self.expect(expr, ty);
        self.is_reading = before;
    }

    /// In `ages[&name] = 1`, the map gets the key too, unlike in `ages[&name]`.
    fn expect_new_key(&mut self, target: &Expr) {
        let ExprKind::Index { object, index } = &target.kind else {
            return;
        };
        let map = self.values.iter().rfind(|(span, _)| *span == object.span);
        if let Some(Ty::Map(key, _)) = map.map(|(_, ty)| ty.target().clone()) {
            self.expect(index, &key);
        }
    }

    /// The last value of a block is the value of the block.
    fn expect_last(&mut self, block: &Block, ty: &Ty) {
        let last = block.stmts.last().map(|s| &s.kind);
        if let Some(StmtKind::Expr {
            expr,
            has_semi: false,
        }) = last
        {
            self.expect(expr, ty);
        }
    }

    /// Works out a generic call again, now that the type expected of its result is known. Returns the
    /// type of the result if that says more than before.
    fn expect_result(
        &mut self,
        callee: &Expr,
        args: &[CallArg],
        ty: &Ty,
        before: Before,
    ) -> Option<Ty> {
        let name = match &callee.kind {
            ExprKind::Field { field, .. } => field.span,
            _ => callee.span,
        };
        let call = self.calls.get(&name.start).cloned()?;
        // `none` only says that there can be a value, not what type it has.
        let wanted = Some(ty).filter(|ty| **ty != Ty::None);
        let types = call.all(&call.types(wanted, before).0);
        if self.filled.get(&name.start) == Some(&types) {
            return None;
        }
        self.expect_args(args, &call.args, &types);
        let result = call.result.fill(&types);
        self.filled.insert(name.start, types);
        Some(result)
    }

    fn expect_args(&mut self, values: &[CallArg], args: &[Arg], types: &Types) {
        for (value, arg) in values.iter().zip(args) {
            let wanted = arg.written.fill(types);
            let before = std::mem::replace(&mut self.decides_param, wanted != arg.written);
            self.expect(&value.value, &wanted);
            self.decides_param = before;
        }
    }

    fn name(&mut self, name: &str, span: Span) -> Ty {
        if let Some(id) = self.lookup(name) {
            self.use_symbol(id, span);
            return self.value_of(self.target(id), span, None);
        }
        if PRIMITIVES.contains(&name) {
            return Ty::TypeName(name.to_string(), Vec::new());
        }
        if let Some(id) = self.type_param(name) {
            self.use_symbol(id, span);
            // Without a limit, nobody knows what `T.make()` is.
            return match self.symbols[id].limits.is_empty() {
                true => Ty::Unknown,
                false => Ty::TypeName(name.to_string(), Vec::new()),
            };
        }
        if name != PROBE && !BUILTIN_FUNCTIONS.iter().any(|b| b.0 == name) {
            self.unknown_name(name, span);
        }
        Ty::Unknown
    }

    /// The type of a name used as a value, with the types in brackets after it.
    fn value_of(&mut self, id: SymbolId, name: Span, given: Option<Vec<Ty>>) -> Ty {
        match self.symbols[id].kind {
            Kind::Fn => self.function_value(id, name, &Ty::Unknown, given),
            _ => self.symbols[id].ty.clone(),
        }
    }

    /// The type of a function used as a value: `double`, `first[int]` or `User.new`.
    fn function_value(
        &mut self,
        id: SymbolId,
        name: Span,
        owner: &Ty,
        given: Option<Vec<Ty>>,
    ) -> Ty {
        self.passed_on.insert(id);
        let ty = self.symbols[id].value.clone();
        let (params, known) = self.params_of_call(id, owner, given);
        let call = GenericCall {
            params,
            known,
            defaults: self.symbols[id].type_defaults.clone(),
            args: Vec::new(),
            result: ty.clone(),
        };
        ty.fill(&self.solve(name, call, &[]))
    }

    fn unary(&mut self, op: UnaryOp, inner: &Expr) -> Ty {
        let ty = self.expr(inner);
        match op {
            UnaryOp::Neg | UnaryOp::BitNot => ty.read(),
            UnaryOp::Not => Ty::named("bool"),
            UnaryOp::Deref => match ty {
                Ty::Ref { inner, .. } => *inner,
                _ => Ty::Unknown,
            },
            UnaryOp::Ref => Ty::reference(false, ty),
            UnaryOp::RefMut => {
                if let Some((id, _)) = self.root(inner) {
                    self.change(id, inner, "borrow");
                }
                Ty::reference(true, ty)
            }
        }
    }

    /// Notes that `op` at `span` compares two values of the type `ty`.
    fn compare(&mut self, op: &'static str, span: Span, sides: Option<[Span; 2]>, ty: &Ty) {
        let is_simple = |ty: &Ty| matches!(ty, Ty::Named(name) if PRIMITIVES.contains(&name.as_str())) || *ty == Ty::view();
        if self.file == 0 && !is_simple(ty) {
            self.comparisons.push(Comparison { op, span, sides, ty: ty.clone() });
        }
    }

    fn binary(&mut self, whole: &Expr, left: &Expr, op: BinaryOp, right: &Expr) -> Ty {
        let given = self.expr(left);
        // `n == &3` compares two pointers, and there `n` stays one.
        let stays = matches!(op, BinaryOp::Eq | BinaryOp::NotEq) && (is_lent(left) || is_lent(right));
        let a = if stays { given.clone() } else { given.clone().read() };
        let other = if matches!(op, BinaryOp::And | BinaryOp::Or) {
            self.expr_like(right, &Ty::named("bool"))
        } else {
            let ty = self.expr(right);
            if a.decides() && !is_letter(left) {
                self.expect_to_read(right, &a);
            }
            ty
        };
        let b = if stays { other.clone() } else { other.clone().read() };
        let a = match &left.kind {
            // `'a' <= b`, where the letter is a `u8`.
            ExprKind::Literal(_) if is_letter(left) && b == Ty::named("u8") => b.clone(),
            ExprKind::Cast { expr: letter, ty } if is_letter(letter) && !is_letter_cast(right) => {
                self.check_letter_cast(left, letter, ty, &b);
                a
            }
            _ => a,
        };
        if matches!(op, BinaryOp::Div | BinaryOp::Rem) {
            self.check_zero(right);
        }
        let compares = is_comparison(op);
        if compares && same_place(left, right) {
            self.warn(
                "self-compare",
                "this compares a value with itself",
                whole.span,
            );
            if op == BinaryOp::NotEq && matches!(a, Ty::AnyFloat) {
                self.help("to check for `nan`, use `.is_nan()`");
            }
        }
        if matches!(op, BinaryOp::Eq | BinaryOp::NotEq) {
            // `a == none` only looks at whether there is a value.
            let is_none = |e: &Expr| matches!(e.kind, ExprKind::Literal(Literal::None));
            if !is_none(left) && !is_none(right) {
                // Before Kraken 0.7, two pointers to numbers were compared by their place in memory too.
                let (given, other) = match [&given, &other].into_iter().all(is_place) {
                    true => (&given, &other),
                    false => (&a, &b),
                };
                let sides = [given, other].into_iter().all(is_place).then_some([left.span, right.span]);
                self.compare(op.as_str(), whole.span, sides, if given.decides() { given } else { other });
                let mut types = [&a, &b].into_iter().filter_map(compared);
                let equals = types.find_map(|ty| self.method_of(ty, "equals"));
                self.called.extend(equals.map(|id| (id, whole.span)));
            }
            for (lit, other, ty) in [(right, left, &a), (left, right, &b)] {
                // `data == true` asks a `Json` whether it is `true`. `data` alone is no condition.
                let is_bool = matches!(ty.target(), Ty::Unknown) || *ty.target() == Ty::named("bool");
                if let ExprKind::Literal(Literal::Bool(value)) = lit.kind
                    && is_bool
                {
                    let keep = value == (op == BinaryOp::Eq);
                    self.warn(
                        "bool-compare",
                        format!("comparing with `{value}` isn't needed"),
                        whole.span,
                    );
                    self.help(if keep {
                        "use the value on its own"
                    } else {
                        "put `!` before the value"
                    });
                    // Only simple values, so no parentheses are needed around them.
                    if keep || is_simple(other) {
                        let mut edits = if lit.span.start > other.span.start {
                            vec![(Span::new(other.span.end, whole.span.end), String::new())]
                        } else {
                            vec![(Span::new(whole.span.start, other.span.start), String::new())]
                        };
                        if !keep {
                            let at = other.span.start;
                            edits.push((Span::new(at, at), "!".to_string()));
                        }
                        self.fix("Remove the comparison", true, edits);
                    }
                    break;
                }
            }
        }
        if compares || matches!(op, BinaryOp::And | BinaryOp::Or) {
            return Ty::named("bool");
        }
        match (a, b) {
            (Ty::AnyInt, b) => b,
            (Ty::AnyFloat, b) if b != Ty::AnyInt => b,
            (a, _) => a,
        }
    }

    fn check_constant(&mut self, cond: &Expr) {
        if let ExprKind::Literal(Literal::Bool(value)) = cond.kind {
            self.warn(
                "constant-condition",
                format!("this condition is always `{value}`"),
                cond.span,
            );
        }
    }

    /// True for the name of a struct, enum or function with brackets after it: `Stack[int]`. A
    /// variable with the same name hides it, and then the brackets hold an index.
    fn names_type(&self, expr: &Expr) -> bool {
        // In `Stack[0]`, the brackets don't hold a type.
        let Some((object, _)) = bracket_types(expr) else {
            return false;
        };
        match self.item_named(object) {
            Some(id) => {
                let kind = self.symbols[id].kind;
                kind.is_type() || kind == Kind::Fn
            }
            None => match &object.kind {
                // `http.Stack[int]`, for a module that couldn't be read, or `User.parse[int]`.
                ExprKind::Field { object, field } => {
                    let owner = bracket_types(object).map_or(&**object, |(owner, _)| owner);
                    let method = self.item_named(owner).and_then(|id| {
                        let is_type = matches!(self.symbols[id].kind, Kind::Struct | Kind::Enum);
                        self.method_of(&self.symbols[id].ty, &field.name)
                            .filter(|_| is_type)
                    });
                    self.module_named(object).is_some() || method.is_some()
                }
                _ => false,
            },
        }
    }

    /// What `object[at]` gives, for an `object` of this type.
    fn item_at(&mut self, object: Ty, at: &Expr) -> Ty {
        let index = self.expr(at);
        match object.target() {
            Ty::List(_) | Ty::Array(..) if !matches!(index, Ty::Range(_)) => {
                self.expect(at, &Ty::named("usize"));
            }
            Ty::Map(key, _) => self.expect_to_read(at, key),
            // A list or a map, depending on what `T` is.
            target if self.is_open(target) && !matches!(index, Ty::Range(_)) => {
                self.expect(at, &Ty::Unknown);
            }
            _ => {}
        }
        match object.target() {
            Ty::List(item) | Ty::Array(item, _) => match index {
                // `xs[1..3]` points at the items in the list.
                Ty::Range(_) => Ty::reference(false, Ty::List(item.clone())),
                _ => (**item).clone(),
            },
            Ty::Map(_, value) => (**value).clone(),
            Ty::Named(name) if name == "str" && matches!(index, Ty::Range(_)) => Ty::view(),
            _ => Ty::Unknown,
        }
    }

    /// Splits `first[int]` or `s.map[str]` into what is being called and the types after it.
    fn split_types<'e>(&mut self, expr: &'e Expr) -> (&'e Expr, Option<Vec<Ty>>) {
        let Some((object, args)) = bracket_types(expr) else {
            return (expr, None);
        };
        let generic = match &object.kind {
            ExprKind::Field { field, .. } => {
                let mut symbols = self.symbols.iter();
                // With imports, it can also be a function of another module.
                symbols.any(|s| {
                    s.kind == Kind::Module
                        || s.kind == Kind::Import
                        || (s.kind == Kind::Method && s.name == field.name)
                })
            }
            _ => self.names_type(expr),
        };
        if !generic {
            return (expr, None);
        }
        args.iter().for_each(|ty| self.type_expr(ty));
        (object, Some(args.iter().map(|ty| self.ty(ty)).collect()))
    }

    fn types_in(&self, ty: &Ty) -> Types {
        types_in(&self.symbols, &self.types, ty)
    }

    /// Works out what the type parameters of a call are, and passes the types of the parameters down
    /// to the arguments.
    fn solve(&mut self, name: Span, mut call: GenericCall, values: &[CallArg]) -> Types {
        self.note_functions(&mut call, values);
        let (types, guessed) = call.types(None, Before::Nothing);
        self.guessed |= guessed;
        let types = call.all(&types);
        self.expect_args(values, &call.args, &types);
        if !types.is_empty() {
            self.filled.insert(name.start, types.clone());
            self.calls.insert(name.start, call);
        }
        types
    }

    /// Writes down which arguments are names of generic functions.
    fn note_functions(&self, call: &mut GenericCall, values: &[CallArg]) {
        for (arg, value) in call.args.iter_mut().zip(values) {
            let id = match &value.value.kind {
                ExprKind::Ident(_) | ExprKind::Field { .. } => self.item_named(&value.value),
                _ => None,
            };
            let function = id.map(|id| &self.symbols[id]);
            arg.function = function
                .filter(|s| s.kind == Kind::Fn && !s.type_params.is_empty())
                .map(|s| (s.type_params.clone(), s.value.clone()));
        }
    }

    /// The type parameters of a function or variant, and what is known of them already: from the
    /// type in front of the dot, and from the types in brackets.
    fn params_of_call(
        &self,
        id: SymbolId,
        owner: &Ty,
        given: Option<Vec<Ty>>,
    ) -> (Vec<String>, Types) {
        let symbol = &self.symbols[id];
        let mut params = symbol.type_params.clone();
        let mut known = self.types_in(owner);
        if known.is_empty()
            && let Some(parent) = symbol.parent
        {
            // `Stack.new()` leaves the types of `Stack` to be worked out too.
            params.extend(self.symbols[parent].type_params.iter().cloned());
        }
        known.extend(params.iter().cloned().zip(given.into_iter().flatten()));
        if symbol
            .parent
            .is_some_and(|id| self.symbols[id].kind == Kind::Trait)
        {
            known.insert(SELF.to_string(), self.type_called(owner));
        }
        (params, known)
    }

    /// The type of a value, also if only its name is there: `Stack[T]` for the `Stack` in `Stack.new()`.
    fn type_called(&self, ty: &Ty) -> Ty {
        let Ty::TypeName(name, args) = ty.target() else {
            return ty.target().clone();
        };
        let params = self
            .types
            .get(name)
            .map(|&id| &self.symbols[id].type_params);
        match params.filter(|params| !params.is_empty()) {
            Some(params) if args.is_empty() => {
                Ty::Generic(name.clone(), params.iter().map(|p| Ty::named(p)).collect())
            }
            Some(_) => Ty::Generic(name.clone(), args.clone()),
            None => Ty::named(name),
        }
    }

    /// Whether the function `id` of the type `owner` has the types that the one in a trait asks for.
    fn is_same_kind(&self, id: SymbolId, in_trait: SymbolId, owner: &Ty) -> bool {
        let (own, wanted) = (&self.symbols[id], &self.symbols[in_trait]);
        let types = Types::from([(SELF.to_string(), owner.clone())]);
        let mut params = own.params.iter().zip(&wanted.params);
        own.receiver == wanted.receiver
            && own.params.len() == wanted.params.len()
            && own.type_params.len() == wanted.type_params.len()
            && (!own.type_params.is_empty()
                || own.ty == wanted.ty.fill(&types)
                    && params.all(|((_, own), (_, wanted))| *own == wanted.fill(&types)))
    }

    /// The type of a call to a function or variant with these arguments.
    fn result_of(
        &mut self,
        id: SymbolId,
        name: Span,
        owner: &Ty,
        given: Option<Vec<Ty>>,
        values: &[CallArg],
        mut actual: Vec<(Ty, bool)>,
    ) -> Ty {
        self.remember_texts(id, values, &actual);
        self.own_the_error(id, values, &mut actual);
        self.keep_the_error(id, &mut actual);
        let symbol = self.symbols[id].clone();
        let (params, known) = self.params_of_call(id, owner, given);
        let written = self.written_for(id, values);
        let call = GenericCall {
            params,
            known,
            defaults: symbol.type_defaults,
            args: arguments(written, values, actual),
            result: symbol.ty.clone(),
        };
        let types = self.solve(name, call, values);
        symbol.ty.fill(&types)
    }

    /// `fail "not found"` in a closure under a lock gives a `str`, because no pointer gets out of the lock. The checker has
    /// the same function.
    fn own_the_error(&self, id: SymbolId, values: &[CallArg], actual: &mut [(Ty, bool)]) {
        let with_lock = ["with_lock", "with_lock_with", "update", "update_with"];
        if !with_lock
            .iter()
            .any(|name| self.is_from(id, "std/sync", name))
        {
            return;
        }
        for (value, (ty, _)) in values.iter().zip(actual) {
            if let (ExprKind::Closure(_), Ty::Fn(f)) = (&value.value.kind, ty) {
                for (word, error, _) in &mut f.results {
                    if *word == "fails" && *error == Ty::view() {
                        *error = Ty::named("str");
                    }
                }
            }
        }
    }

    /// A task keeps the error of its function together with the result: `Task[int fails str]`. So for `spawn`, both are the
    /// `R` of `fn() -> R`.
    fn keep_the_error(&self, id: SymbolId, actual: &mut [(Ty, bool)]) {
        let is_spawn = ["spawn", "spawn_os"]
            .iter()
            .any(|name| self.is_from(id, "std/sync", name));
        let Some((Ty::Fn(f), _)) = actual.first_mut().filter(|_| is_spawn) else {
            return;
        };
        let part = |word: &str| {
            f.results
                .iter()
                .find(|(w, ..)| *w == word)
                .map(|(_, ty, _)| ty.clone())
        };
        if let Some(error) = part("fails") {
            let ok = part("->").unwrap_or(Ty::Void);
            f.results = vec![(
                "->",
                Ty::Fails(Box::new(ok), Box::new(error)),
                String::new(),
            )];
        }
    }

    /// Remembers what a call of this function gives to its parameters with the type `str`.
    fn remember_texts(&mut self, function: SymbolId, values: &[CallArg], actual: &[(Ty, bool)]) {
        if self.file != 0 {
            return;
        }
        let own = Ty::named("str");
        let params = self.written_for(function, values).into_iter().zip(self.places_of(function, values));
        for (((param, index), value), (ty, _)) in params.zip(values).zip(actual) {
            if param != own {
                continue;
            }
            let given = if has_only_quoted(&value.value) {
                GivenText::Quoted
            } else if let Some(text) = copied_by(&value.value) {
                let known = self.values.iter().rev().find(|(at, _)| *at == text.span).map(|(_, ty)| ty);
                match known {
                    Some(ty) if *ty == own => GivenText::Copy,
                    Some(ty) if *ty == Ty::view() || *ty == Ty::reference(true, own.clone()) => GivenText::CopyOfView,
                    Some(ty) if *ty.target() == own => GivenText::CopyOfPointer,
                    _ => GivenText::Unknown,
                }
            } else if *ty == own {
                GivenText::Own
            } else {
                GivenText::Unknown
            };
            self.text_args.push(TextArg { function, index, value: value.value.span, given });
        }
    }

    /// Remembers what is known about this value, which has the type `ty`.
    fn probe_value(&mut self, value: &Expr, ty: Ty) {
        let mut probe = Probe {
            is_new: is_made_here(value),
            ..Probe::default()
        };
        probe.pass(&ty);
        probe.has_to_stay |= self.function.is_auto && is_self(value);
        let mut place = value;
        while let ExprKind::Field { object, .. }
        | ExprKind::Index { object, .. }
        | ExprKind::Unary {
            op: UnaryOp::Deref,
            expr: object,
        } = &place.kind
        {
            let on = self.before_dot(object);
            if matches!(on, Ty::TypeName(..) | Ty::Module(_)) {
                // `Side.Left` makes a new value.
                break;
            }
            let is_field = matches!(place.kind, ExprKind::Field { .. });
            probe.has_to_stay |= !is_field || self.has_close(&on);
            probe.pass(&on);
            place = object;
        }
        if let Some(param) = self.type_param_of(ty.target()) {
            probe.limits = self.symbols[param].limits.clone();
        }
        self.probe = Some(Probe { ty, ..probe });
    }

    fn field(&mut self, object: &Expr, field: &Ident) -> Ty {
        self.field_with(object, field, None)
    }

    /// The type of `object.field`, with the types in brackets after it.
    fn field_with(&mut self, object: &Expr, field: &Ident, given: Option<Vec<Ty>>) -> Ty {
        let ty = self.before_dot(object);
        self.field_of(ty, object, field, given)
    }

    /// The type of what stands before a dot. `int.max` belongs to the type, also in a file with a function `int`.
    fn before_dot(&mut self, object: &Expr) -> Ty {
        if let ExprKind::Ident(name) = &object.kind
            && PRIMITIVES.contains(&name.as_str())
            && self.item_named(object).is_some_and(|id| self.symbols[id].kind == Kind::Fn)
        {
            let ty = Ty::TypeName(name.clone(), Vec::new());
            self.remember(object.span, &ty);
            return ty;
        }
        self.expr(object)
    }

    /// The field of `object`, which has this type.
    fn field_of(&mut self, ty: Ty, object: &Expr, field: &Ident, given: Option<Vec<Ty>>) -> Ty {
        if field.name == PROBE {
            self.probe_value(object, ty);
            return Ty::Unknown;
        }
        // `Shape.area` as a value. The function type that is expected decides whose `area` it is.
        if let Some(id) = self.item_named(object)
            && self.symbols[id].kind == Kind::Trait
        {
            if let Some(wanted) = self.member_function(id, &field.name) {
                self.use_symbol(wanted, field.span);
            }
            return Ty::Unknown;
        }
        if let Ty::Module(name) = &ty {
            let module = self.module_named(object);
            let known = module.and_then(|id| self.symbols[id].origin.as_ref()?.module);
            return match module.and_then(|id| self.use_item_in(id, field)) {
                Some(id) => self.value_of(id, field.span, given),
                None if known.is_some() => Ty::Unknown,
                None => Ty::TypeName(format!("{name}.{}", field.name), Vec::new()),
            };
        }
        if let Ty::TypeName(name, _) = &ty {
            if let Some(id) = self.function_of_type(&ty, &field.name) {
                self.use_symbol(id, field.span);
                return self.function_value(id, field.span, &ty, given);
            }
            if let Some(parent) = self.global_of(&ty, Kind::Enum) {
                if let Some(id) = self.member(parent, &field.name) {
                    self.use_symbol(id, field.span);
                    return self.result_of(id, field.span, &ty, None, &[], Vec::new());
                }
                self.unknown_member(parent, field, "variant");
                return Ty::Unknown;
            }
            // `u8.max`, `f64.nan`
            if PRIMITIVES.contains(&name.as_str()) {
                return Ty::Named(name.clone());
            }
            if let Some(parent) = self.global_of(&ty, Kind::Struct) {
                self.error(
                    "unknown-method",
                    format!("`{name}` has no function called `{}`", field.name),
                    field.span,
                );
                let known = self.function_names(parent, false);
                self.suggest_or_list(&field.name, &known);
            }
            return Ty::Unknown;
        }
        if matches!(ty, Ty::Opt(_)) {
            self.error(
                "unhandled-none",
                format!("this could be `none`, so it has no `{}` yet", field.name),
                field.span,
            );
            self.help("handle `none` first: `let value = ... else { return }`");
            return Ty::Unknown;
        }
        self.check_handled(object, &ty);
        if ty == Ty::Unknown || self.is_type_param(ty.target()) {
            self.unresolved.push(field.clone());
        }
        let Some(parent) = self.global_of(ty.target(), Kind::Struct) else {
            return Ty::Unknown;
        };
        if let Some(id) = self.member(parent, &field.name) {
            self.use_symbol(id, field.span);
            return self.symbols[id].ty.fill(&self.types_in(ty.target()));
        }
        if let Some(id) = self.method_of(ty.target(), &field.name) {
            self.use_symbol(id, field.span);
            self.error(
                "unknown-field",
                format!("`{}` is a method, so it has to be called", field.name),
                field.span,
            );
            let params = params_text(&self.symbols[id].params);
            if !params.is_empty() {
                self.help(format!("write `.{}({params})`", field.name));
            } else {
                let end = field.span.end;
                let edits = vec![(Span::new(end, end), "()".to_string())];
                self.fix(format!("Call `{}`", field.name), false, edits);
            }
            return Ty::Unknown;
        }
        self.unknown_member(parent, field, "field");
        Ty::Unknown
    }

    /// The functions written inside a type: the ones called on a value, or on the type's name.
    fn function_names(&self, parent: SymbolId, on_value: bool) -> Vec<String> {
        self.symbols
            .iter()
            .filter(|s| s.parent == Some(parent) && s.kind == Kind::Method)
            .filter(|s| s.receiver.is_some() == on_value)
            .filter(|s| is_visible(&self.symbols, s, self.module))
            .map(|s| s.name.clone())
            .collect()
    }

    /// Suggests the closest known name, or lists them all if none is close.
    fn suggest_or_list(&mut self, name: &str, known: &[String]) {
        self.suggest(name, known);
        if self.lints.last().is_some_and(|l| l.help.is_none()) && !known.is_empty() {
            self.help(format!("it has {}", list_names(known, "and")));
        }
    }

    fn unknown_member(&mut self, parent: SymbolId, field: &Ident, what: &str) {
        let owner = self.symbols[parent].name.clone();
        self.error(
            if what == "field" {
                "unknown-field"
            } else {
                "unknown-variant"
            },
            format!("`{owner}` has no {what} called `{}`", field.name),
            field.span,
        );
        let members = self.members(parent).into_iter().map(|id| &self.symbols[id]);
        let mut known: Vec<String> = members
            .filter(|s| is_visible(&self.symbols, s, self.module))
            .map(|s| s.name.clone())
            .collect();
        if what == "variant" {
            known.extend(self.function_names(parent, false));
        }
        self.suggest_or_list(&field.name, &known);
    }

    // --- calls ---

    /// `s.map[str](x)` gives a method its types, and `r.handlers[i](x)` calls an item of a list. Only
    /// the type of the value in front tells which one it is. None if this isn't either of them.
    fn call_with_brackets(&mut self, whole: &Expr, callee: &Expr, args: &[CallArg]) -> Option<Ty> {
        let (inner, types) = bracket_types(callee)?;
        let ExprKind::Field { object, field } = &inner.kind else {
            return None;
        };
        // `User.parse[int](x)`, `Stack[int].of[str](x)` or `http.first[int](x)`
        let owner = bracket_types(object).map_or(&**object, |(owner, _)| owner);
        let is_item = |id: SymbolId| !self.symbols[id].kind.is_local();
        if self.item_named(owner).is_some_and(is_item) || self.item_named(inner).is_some() {
            return None;
        }
        let ty = self.before_dot(object);
        if self.are_types(&ty, &field.name, callee) {
            types.iter().for_each(|ty| self.type_expr(ty));
            let given = types.iter().map(|ty| self.ty(ty)).collect();
            return Some(self.method((whole, inner), ty, object, field, Some(given), args));
        }
        let list = self.field_of(ty, object, field, None);
        let item = match &callee.kind {
            ExprKind::Index { index, .. } => self.item_at(list, index),
            _ => {
                types.iter().for_each(|ty| self.type_expr(ty));
                Ty::Unknown
            }
        };
        self.args(args);
        Some(self.value_call(callee, &item, args))
    }

    /// True if a variable is part of this value, which can also be read as a type.
    fn has_variable(&self, value: &Expr) -> bool {
        match &value.kind {
            ExprKind::Ident(name) => self.is_variable(name),
            ExprKind::Field { object, .. } => self.has_variable(object),
            ExprKind::Unary { expr, .. } => self.has_variable(expr),
            ExprKind::Index { object, index } => {
                self.has_variable(object) || self.has_variable(index)
            }
            ExprKind::List(items) => items.iter().any(|item| self.has_variable(item)),
            _ => false,
        }
    }

    /// True if the brackets in `value.name[...](x)` hold types, and not an index.
    fn are_types(&self, ty: &Ty, name: &str, callee: &Expr) -> bool {
        if self.method_of(ty.target(), name).is_some() {
            return true;
        }
        let parent = self.global_of(ty.target(), Kind::Struct);
        // Every type has a method `copy`.
        if name != "copy" && parent.is_some_and(|id| self.member(id, name).is_some()) {
            return false;
        }
        // The type isn't known here, as with a `T`. A variable can only be in an index.
        if let ExprKind::Index { index, .. } = &callee.kind
            && self.has_variable(index)
        {
            return false;
        }
        self.symbols.iter().any(|s| match s.kind {
            // It can also be a method from another module.
            Kind::Module | Kind::Import => true,
            Kind::Method => s.name == name,
            _ => false,
        })
    }

    fn call(&mut self, whole: &Expr, callee: &Expr, args: &[CallArg]) -> Ty {
        if let Some(result) = self.call_with_brackets(whole, callee, args) {
            return result;
        }
        let (callee, given) = self.split_types(callee);
        let mut owner = Ty::Unknown;
        let item = match &callee.kind {
            // A variable with this name hides the function.
            ExprKind::Ident(name) if !self.is_variable(name) => self.globals.get(name).copied(),
            _ => None,
        };
        let (target, name_span) = match &callee.kind {
            ExprKind::Ident(_) if item.is_some() => {
                item.iter().for_each(|&id| self.use_symbol(id, callee.span));
                (item.map(|id| self.target(id)), callee.span)
            }
            ExprKind::Ident(name) if self.is_variable(name) => {
                let ty = self.name(name, callee.span);
                self.args_for_value(&ty, args);
                return self.value_call(callee, &ty, args);
            }
            ExprKind::Ident(name) => {
                let ty = self.name(name, callee.span);
                if let Some(id) = self.lookup(name) {
                    (Some(self.target(id)), callee.span)
                } else {
                    let actual = self.args(args);
                    if self.type_param(name).is_some() {
                        // `T(x: 1)` names a field of whatever type `T` is.
                        self.open_args(args);
                        let names = args.iter().filter_map(|a| a.name.clone());
                        self.unresolved.extend(names);
                        return Ty::named(name);
                    }
                    return match name.as_str() {
                        "str" => Ty::named("str"),
                        "read_file" => Ty::Fails(Box::new(Ty::named("str")), Box::new(Ty::view())),
                        "print" => Ty::Void,
                        "replace" => self.replaced(args, &actual),
                        "same_place" => Ty::named("bool"),
                        "assert" => {
                            if let Some(msg) = args.get(1) {
                                self.expect(&msg.value, &Ty::view());
                            }
                            Ty::Void
                        }
                        _ => {
                            if let Ty::TypeName(name, _) = ty {
                                self.error(
                                    "unknown-name",
                                    format!("`{name}` isn't a function"),
                                    callee.span,
                                );
                                self.help(format!("to convert a number, write `value as {name}`"));
                            }
                            Ty::Unknown
                        }
                    };
                }
            }
            ExprKind::Field { object, field } if self.item_named(callee).is_some() => {
                // `http.get(...)`, or `http.Client(...)`.
                self.field(object, field);
                (self.item_named(callee), field.span)
            }
            ExprKind::Field { object, field } => {
                let name = match &object.kind {
                    ExprKind::Index { object, .. } | ExprKind::TypeArgs { object, .. } => object,
                    _ => object,
                };
                if let Some(id) = self.item_named(name)
                    && self.symbols[id].kind == Kind::Trait
                {
                    return self.trait_call(id, object, field, args);
                }
                let is_type =
                    |&id: &SymbolId| matches!(self.symbols[id].kind, Kind::Enum | Kind::Struct);
                let Some(parent) = self.item_named(name).filter(is_type) else {
                    let ty = self.before_dot(object);
                    return self.method((whole, callee), ty, object, field, given, args);
                };
                if field.name == PROBE {
                    // With the types in brackets after the name.
                    let ty = self.expr(object);
                    self.probe_value(object, ty);
                    return Ty::Unknown;
                }
                // `User.create(...)`, or `Shape.Circle(...)`.
                owner = self.symbols[parent].ty.clone();
                if let Some(id) = self.function_of_type(&owner, &field.name) {
                    owner = self.expr(object);
                    self.use_symbol(id, field.span);
                    self.use_trait_of(id);
                    self.called.push((id, field.span));
                    let actual = self.args_of(id, &owner, &given, args);
                    self.check_aliases(args);
                    if self.symbols[id].receiver.is_some() {
                        self.error(
                            "wrong-arguments",
                            format!("`{}` is called on a value", field.name),
                            field.span,
                        );
                    } else {
                        self.name_args(id, args);
                        self.check_count(id, args, field.span);
                    }
                    return self.result_of(id, field.span, &owner, given, args, actual);
                }
                if let ExprKind::Index { .. } | ExprKind::TypeArgs { .. } = &object.kind
                    && let (_, Some(given)) = self.split_types(object)
                {
                    owner = Ty::TypeName(self.symbols[parent].shown.clone(), given);
                }
                self.field(name, field);
                (self.member(parent, &field.name), whole.span)
            }
            _ => {
                let ty = self.expr(callee);
                self.args_for_value(&ty, args);
                return self.value_call(callee, &ty, args);
            }
        };

        let Some(id) = target else {
            self.args(args);
            self.check_aliases(args);
            return Ty::Unknown;
        };
        let symbol = self.symbols[id].clone();
        let fields = self.fields_given(id, args);
        let of_type = || {
            symbol
                .type_params
                .iter()
                .cloned()
                .zip(given.iter().flatten().cloned())
                .collect::<Types>()
        };
        let actual = match symbol.kind {
            Kind::Struct => self.args_for(
                fields.clone(),
                (symbol.type_params.clone(), of_type()),
                args,
            ),
            _ => self.args_of(id, &owner, &given, args),
        };
        self.check_aliases(args);
        match symbol.kind {
            Kind::Struct => {
                self.check_struct_args(id, name_span, args);
                let written = fields;
                let known = of_type();
                let params = symbol.type_params;
                let itself = params.iter().map(|p| Ty::named(p)).collect();
                let result = version(&symbol.shown, itself);
                let call = GenericCall {
                    known,
                    defaults: Types::new(),
                    params,
                    args: arguments(written, args, actual),
                    result: result.clone(),
                };
                result.fill(&self.solve(name_span, call, args))
            }
            Kind::Fn | Kind::Variant => {
                self.name_args(id, args);
                self.check_count(id, args, name_span);
                let name = match &callee.kind {
                    ExprKind::Field { field, .. } => field.span,
                    _ => name_span,
                };
                if symbol.kind == Kind::Fn {
                    self.called.push((id, name));
                }
                let id = match given {
                    None => self.really_called(id, &actual),
                    Some(_) => id,
                };
                self.result_of(id, name, &owner, given, args, actual)
            }
            Kind::Enum => {
                self.error(
                    "wrong-arguments",
                    format!("pick one of the variants of `{}`", symbol.name),
                    whole.span,
                );
                Ty::Unknown
            }
            Kind::Import => {
                self.open_args(args);
                Ty::Unknown
            }
            _ => Ty::Unknown,
        }
    }

    /// `Shape.area(&circle)`. The first argument decides whose `area` it is.
    fn trait_call(
        &mut self,
        of_trait: SymbolId,
        object: &Expr,
        name: &Ident,
        args: &[CallArg],
    ) -> Ty {
        self.expr(object);
        let actual = self.args(args);
        if name.name == PROBE {
            self.probe_value(object, Ty::Unknown);
            return Ty::Unknown;
        }
        let Some(wanted) = self.member_function(of_trait, &name.name) else {
            let shown = self.symbols[of_trait].name.clone();
            let message = format!("the trait `{shown}` has no function `{}`", name.name);
            self.error("unknown-method", message, name.span);
            let known = self.symbols[of_trait].children.iter();
            let known: Vec<String> = known.map(|&id| self.symbols[id].name.clone()).collect();
            self.suggest_or_list(&name.name, &known);
            return Ty::Unknown;
        };
        self.use_symbol(wanted, name.span);
        let Some((owner, values)) = actual.split_first() else {
            return Ty::Unknown;
        };
        if self.symbols[wanted].receiver == Some("&mut self")
            && let ExprKind::Unary {
                op: UnaryOp::RefMut,
                expr,
            } = &args[0].value.kind
            && let Some((root, _)) = self.root(expr)
        {
            self.change(root, expr, "add to");
        }
        let owner = owner.0.target().clone();
        let stands_for_it = |id: SymbolId| {
            let s = &self.symbols[id];
            id == wanted || s.name == name.name && s.stands_for.contains(&wanted)
        };
        let all = match owner.parts().and_then(|(owner, _)| self.types.get(owner)) {
            Some(&parent) => Some(&self.symbols[parent].children),
            None => built_in_name(&owner).and_then(|name| self.built_in.get(name)),
        };
        let mut all = all.into_iter().flatten().copied();
        let of_impl = all.find(|&id| stands_for_it(id));
        // In generic code, only the limit says that there is one.
        let has_limit = || {
            let param = self.type_param_of(&owner)?;
            self.symbols[param]
                .limits
                .contains(&of_trait)
                .then_some(wanted)
        };
        let Some(id) = of_impl.or_else(has_limit) else {
            self.name_args(wanted, &args[1..]);
            return Ty::Unknown;
        };
        self.name_args(id, &args[1..]);
        self.called.push((id, name.span));
        self.result_of(id, name.span, &owner, None, &args[1..], values.to_vec())
    }

    /// The function with this name that is written in a type or a trait.
    fn member_function(&self, parent: SymbolId, name: &str) -> Option<SymbolId> {
        let mut children = self.symbols[parent].children.iter().copied();
        children.find(|&id| self.symbols[id].kind == Kind::Method && self.symbols[id].name == name)
    }

    /// The function that this value always is: `double`, `first[int]`, `User.new`, or a variable that was
    /// made with one of these and can't change.
    fn function_in(&self, value: &Expr) -> Option<SymbolId> {
        let value = without_types(value);
        if let Some(id) = self.item_named(value) {
            let is_function = self.symbols[id].kind == Kind::Fn;
            return self.held.get(&id).copied().or(is_function.then_some(id));
        }
        let ExprKind::Field { object, field } = &value.kind else {
            return None;
        };
        let owner = &self.symbols[self.item_named(without_types(object))?];
        // Without a call, `a.go` on a value is a field, even if there is a method `go` too.
        let is_type = matches!(owner.kind, Kind::Struct | Kind::Enum);
        let method = is_type.then(|| self.function_of_type(&owner.ty, &field.name));
        method.flatten()
    }

    /// The arguments of a call to a function value of this type.
    fn args_for_value(&mut self, ty: &Ty, args: &[CallArg]) -> Vec<(Ty, bool)> {
        let written = match ty.target() {
            Ty::Fn(f) => f.params.iter().map(|(_, ty, _)| ty.clone()).collect(),
            _ => Vec::new(),
        };
        self.args_for(written, Default::default(), args)
    }

    /// The type of a call to a function value, such as `f(2)`, `route.handler(&req)` or
    /// `handlers[0](2)`. The arguments have been read already.
    fn value_call(&mut self, callee: &Expr, ty: &Ty, args: &[CallArg]) -> Ty {
        match self.function_in(callee) {
            Some(id) => self.called.push((id, callee.span)),
            None => self.any_called.push(callee.span),
        }
        self.check_aliases(args);
        self.check_handled(callee, ty);
        let Ty::Fn(function) = ty.target() else {
            self.open_args(args);
            match ty.target() {
                Ty::Opt(inner) if matches!(inner.target(), Ty::Fn(_)) => {
                    let message = "this could be `none`, so it can't be called yet";
                    self.error("unhandled-none", message, callee.span);
                    self.help("handle `none` first: `let value = ... else { return }`");
                }
                Ty::Unknown | Ty::Fails(..) => {}
                target if self.is_open(target) || self.is_unread(target) => {}
                _ => {
                    let what = match &callee.kind {
                        ExprKind::Ident(name) => {
                            format!("`{name}` is a variable of type `{ty}` here")
                        }
                        _ => format!("this is a value of type `{ty}`"),
                    };
                    let message = format!("{what}, so it can't be called");
                    self.error("not-a-function", message, callee.span);
                }
            }
            return Ty::Unknown;
        };
        if let Some(name) = args.iter().find_map(|a| a.name.as_ref()) {
            let message = "the arguments of a function value have no names";
            self.error("wrong-arguments", message, name.span);
        }
        if args.len() != function.params.len() {
            let takes = count(function.params.len(), "value");
            let message = format!(
                "this function takes {takes}, but this gives it {}",
                args.len()
            );
            self.error("wrong-arguments", message, callee.span);
            self.help(format!("its type is `{}`", ty.target()));
        }
        for (arg, (_, wanted, _)) in args.iter().zip(&function.params) {
            self.expect(&arg.value, wanted);
        }
        function.result()
    }

    /// Which parameter of the function or variant `id` each argument is for. A name can leave out some with a default value:
    /// `connect("a", tls: true)`.
    fn places_of(&self, id: SymbolId, args: &[CallArg]) -> Vec<usize> {
        let params = &self.symbols[id].params;
        let mut next = 0;
        let place = |arg: &CallArg| {
            let is_it = |name: &Ident| params.iter().position(|(param, _)| param.as_ref().is_some_and(|param| is_name_of(&name.name, param)));
            let at = arg.name.as_ref().and_then(is_it).unwrap_or(next);
            next = at + 1;
            at
        };
        args.iter().map(place).collect()
    }

    /// The type that is written for the parameter of each argument, up to the first argument without one.
    fn written_for(&self, id: SymbolId, args: &[CallArg]) -> Vec<Ty> {
        let params = &self.symbols[id].params;
        self.places_of(id, args).into_iter().map_while(|at| params.get(at).map(|(_, ty)| ty.clone())).collect()
    }

    /// Remembers the names in `add(a: 1, b: 2)` as uses of the parameters they stand for.
    fn name_args(&mut self, id: SymbolId, args: &[CallArg]) {
        for (arg, at) in args.iter().zip(self.places_of(id, args)) {
            if let Some(&param) = self.params_of.get(&id).and_then(|params| params.get(at)) {
                let is_ascii = self.is_ascii(&arg.value);
                *self.given_ascii.entry(param).or_insert(true) &= is_ascii;
            }
            let Some(name) = &arg.name else {
                continue;
            };
            if self.symbols[id].kind != Kind::Variant {
                if let Some(param) = self.param_called(id, name) {
                    self.symbols[param].uses.push(name.span);
                }
            } else if let Some(field) = self.member(id, &name.name) {
                self.use_symbol(field, name.span);
            }
        }
    }

    /// The parameter of a function that has this name.
    fn param_called(&self, function: SymbolId, name: &Ident) -> Option<SymbolId> {
        let mut params = self.params_of.get(&function)?.iter().copied();
        params.find(|&id| is_name_of(&name.name, &self.symbols[id].name))
    }

    fn check_count(&mut self, id: SymbolId, args: &[CallArg], span: Span) {
        let symbol = self.symbols[id].clone();
        if symbol.params.len() == args.len() {
            return;
        }
        let given = self.places_of(id, args);
        let params = self.params_of.get(&id).map_or(&[][..], |params| params);
        let has_default = |at: usize| params.get(at).is_some_and(|&param| self.symbols[param].default.is_some());
        if args.len() < symbol.params.len() && (0..symbol.params.len()).all(|at| given.contains(&at) || has_default(at)) {
            return;
        }
        let params = params.to_vec();
        self.error(
            "wrong-arguments",
            format!(
                "`{}` takes {}, but this gives it {}",
                symbol.name,
                count(symbol.params.len(), "value"),
                args.len()
            ),
            span,
        );
        let default = |at: usize| params.get(at).map_or(String::new(), |&param| self.symbols[param].with_default());
        let params = symbol.params.iter().enumerate();
        let params: Vec<String> = params.map(|(at, param)| params_text(std::slice::from_ref(param)) + &default(at)).collect();
        self.help(format!("it is declared as `{}({})`", symbol.name, params.join(", ")));
    }

    /// The type of each argument, and whether that is only a guess because of a literal.
    fn args(&mut self, args: &[CallArg]) -> Vec<(Ty, bool)> {
        args.iter().map(|arg| self.arg(arg)).collect()
    }

    fn arg(&mut self, arg: &CallArg) -> (Ty, bool) {
        let outer = std::mem::take(&mut self.guessed);
        let mut ty = self.expr(&arg.value);
        self.check_handled(&arg.value, &ty);
        if let ExprKind::Closure(_) = &arg.value.kind
            && let Some(known) = self.closures.get(&arg.value.span)
        {
            ty = known.ty.clone();
        }
        (ty, std::mem::replace(&mut self.guessed, outer))
    }

    /// The same for a call to something that takes these types. The closures come after the other arguments, because
    /// those tell what a closure gets. What one closure gives can be what the next one gets, as in the checker.
    fn args_for(
        &mut self,
        written: Vec<Ty>,
        (params, known): (Vec<String>, Types),
        args: &[CallArg],
    ) -> Vec<(Ty, bool)> {
        if written.is_empty() || !args.iter().any(|arg| has_closure(&arg.value)) {
            return self.args(args);
        }
        for (ty, arg) in written.iter().zip(args) {
            if matches!(ty, Ty::Ref { inner, .. } if matches!(**inner, Ty::Fn(_))) {
                self.lends(arg);
            }
        }
        let mut actual = Vec::new();
        for arg in args {
            actual.push(if has_closure(&arg.value) {
                (Ty::Unknown, false)
            } else {
                self.arg(arg)
            });
        }
        let mut left: Vec<usize> = (0..args.len())
            .filter(|&i| has_closure(&args[i].value))
            .collect();
        while !left.is_empty() {
            let mut call = GenericCall {
                params: params.clone(),
                known: known.clone(),
                defaults: Types::new(),
                args: arguments(written.clone(), args, actual.clone()),
                result: Ty::Unknown,
            };
            self.note_functions(&mut call, args);
            let types = call.all(&call.solve(&call.known, None).0);
            let wanted = |i: usize| written.get(i).map_or(Ty::Unknown, |ty| ty.fill(&types));
            let is_ready = |i: usize| {
                let ExprKind::Closure(closure) = &args[i].value.kind else {
                    return true;
                };
                let ty = wanted(i);
                let gets = wanted_function(&ty).into_iter().flat_map(|f| &f.params);
                closure
                    .params
                    .iter()
                    .zip(gets)
                    .all(|(param, (_, ty, _))| param.ty.is_some() || ty.is_known())
            };
            let next = left.remove(left.iter().position(|&i| is_ready(i)).unwrap_or(0));
            self.tell_closures(&args[next].value, &wanted(next));
            actual[next] = self.arg(&args[next]);
        }
        actual
    }

    /// The call only uses the closure in `arg` while it runs.
    fn lends(&mut self, arg: &CallArg) {
        if self.file == 0 && matches!(arg.value.kind, ExprKind::Closure(_)) {
            self.lent_closures.push(arg.value.span);
        }
    }

    /// The arguments of a call to the function or variant `id`.
    fn args_of(
        &mut self,
        id: SymbolId,
        owner: &Ty,
        given: &Option<Vec<Ty>>,
        args: &[CallArg],
    ) -> Vec<(Ty, bool)> {
        // The compiler knows that this one runs its closure right away, although it takes a `fn`.
        if self.is_from(id, "std/sync", "catch_panic") {
            args.iter().take(1).for_each(|arg| self.lends(arg));
        }
        let written = self.written_for(id, args);
        self.args_for(written, self.params_of_call(id, owner, given.clone()), args)
    }

    /// The arguments of a call to something that only the type behind a `T` has, such as `T(x: 1)`.
    fn open_args(&mut self, args: &[CallArg]) {
        for arg in args {
            self.expect(&arg.value, &Ty::Unknown);
        }
    }

    /// The types of the fields that these arguments fill, if `id` is a struct.
    fn fields_given(&self, id: SymbolId, args: &[CallArg]) -> Vec<Ty> {
        if self.symbols[id].kind != Kind::Struct {
            return Vec::new();
        }
        let fields = self.members(id);
        let field = |(i, arg): (usize, &CallArg)| match &arg.name {
            Some(name) => self.member(id, &name.name),
            None => fields.get(i).copied(),
        };
        args.iter()
            .enumerate()
            .map(|at| field(at).map_or(Ty::Unknown, |f| self.symbols[f].ty.clone()))
            .collect()
    }

    fn check_struct_args(&mut self, id: SymbolId, span: Span, args: &[CallArg]) {
        let owner = self.symbols[id].name.clone();
        let fields = self.members(id);
        // The rest is zero, in a struct of C. What such a struct needs otherwise is for the checker to say.
        let has_rest = args.last().is_some_and(CallArg::is_rest);
        let args = &args[..args.len() - usize::from(has_rest)];
        let has_default = |f: &SymbolId| self.symbols[*f].default.is_some();
        if args.iter().any(|a| a.name.is_none()) {
            let can_end_here = fields.get(args.len()..).is_some_and(|rest| rest.iter().all(has_default));
            if !can_end_here {
                self.error(
                    "wrong-arguments",
                    format!(
                        "`{owner}` has {}, but this gives it {}",
                        count(fields.len(), "field"),
                        args.len()
                    ),
                    span,
                );
            }
            return;
        }
        let mut seen: Vec<&str> = Vec::new();
        for name in args.iter().filter_map(|a| a.name.as_ref()) {
            match self.member(id, &name.name) {
                Some(field) => self.use_symbol(field, name.span),
                None => self.unknown_member(id, name, "field"),
            }
            if seen.contains(&name.name.as_str()) {
                self.error(
                    "wrong-arguments",
                    format!("`{}` is given twice", name.name),
                    name.span,
                );
            }
            seen.push(&name.name);
        }
        let missing: Vec<String> = fields
            .iter()
            .filter(|&&f| self.symbols[f].default.is_none())
            .map(|&f| self.symbols[f].name.clone())
            .filter(|f| !seen.contains(&f.as_str()))
            .collect();
        let is_union = self.symbols[id].is_union;
        if !missing.is_empty() && !has_rest && !is_union {
            self.error(
                "wrong-arguments",
                format!("this `{owner}` is missing {}", list_names(&missing, "and")),
                span,
            );
        }
    }

    /// One call can't borrow a variable twice if one of the borrows can change it.
    fn check_aliases(&mut self, args: &[CallArg]) {
        let mut borrows: Vec<(String, bool)> = Vec::new();
        for arg in args {
            let ExprKind::Unary {
                op: op @ (UnaryOp::Ref | UnaryOp::RefMut),
                expr,
            } = &arg.value.kind
            else {
                continue;
            };
            let ExprKind::Ident(name) = &expr.kind else {
                continue;
            };
            let mutable = *op == UnaryOp::RefMut;
            if borrows.iter().any(|(n, m)| n == name && (*m || mutable)) {
                self.error(
                    "borrowed-twice",
                    format!("`{name}` is already borrowed by this call"),
                    arg.value.span,
                );
                self.help("a value being changed with `&mut` can only be passed once");
            }
            borrows.push((name.clone(), mutable));
        }
    }

    /// The field with this name and its type, if it holds a function. That can also be optional.
    fn function_field(&self, ty: &Ty, name: &str) -> Option<(SymbolId, Ty)> {
        let parent = self.global_of(ty.target(), Kind::Struct)?;
        let id = self.member(parent, name)?;
        let field = self.symbols[id].ty.fill(&self.types_in(ty.target()));
        let inner = match field.target() {
            Ty::Opt(inner) => inner.target(),
            other => other,
        };
        matches!(inner, Ty::Fn(_)).then_some((id, field))
    }

    fn method(
        &mut self,
        (whole, callee): (&Expr, &Expr),
        ty: Ty,
        object: &Expr,
        method: &Ident,
        given: Option<Vec<Ty>>,
        args: &[CallArg],
    ) -> Ty {
        let mut of_item = None;
        let own = self.method_of(ty.target(), &method.name);
        let actual = match own {
            Some(id) => {
                let owner = if matches!(ty, Ty::TypeName(..)) {
                    &ty
                } else {
                    ty.target()
                };
                self.args_of(id, owner, &given, args)
            }
            None => match self.function_field(&ty, &method.name) {
                Some((_, function)) if method.name != "copy" => {
                    self.args_for_value(&function, args)
                }
                _ => {
                    // `handlers.push(|request| ..)`
                    if let Ty::List(item) | Ty::Array(item, _) | Ty::Map(_, item) = ty.target() {
                        let functions = args.iter().filter(|_| wanted_function(item).is_some());
                        functions.for_each(|arg| self.tell_closures(&arg.value, item));
                    }
                    of_item = self.item_fn(&ty, object, method, args);
                    self.args(args)
                }
            },
        };
        if method.name == PROBE {
            self.probe_value(object, ty);
            return Ty::Unknown;
        }
        self.check_handled(object, &ty);
        if let Some(id) = own {
            self.use_symbol(id, method.span);
            self.use_trait_of(id);
            self.called.push((id, method.span));
            self.check_aliases(args);
            self.name_args(id, args);
            if matches!(ty, Ty::TypeName(..)) {
                // `bool.first()`, from an `impl` for `bool`
                self.check_count(id, args, method.span);
                return self.result_of(id, method.span, &ty, given, args, actual);
            }
            if self.symbols[id].receiver.is_none() {
                self.error(
                    "unknown-method",
                    format!("`{}` belongs to the type, not to a value", method.name),
                    method.span,
                );
                if let (Ty::Named(_) | Ty::Generic(..), ExprKind::Ident(_)) =
                    (ty.target(), &object.kind)
                {
                    let owner = ty.target().to_string();
                    let title = format!("Change to `{owner}.{}`", method.name);
                    self.fix(title, false, vec![(object.span, owner)]);
                }
                return self.result_of(id, method.span, ty.target(), given, args, actual);
            }
            self.check_count(id, args, method.span);
            if self.symbols[id].receiver == Some("&mut self")
                && let Some((root, _)) = self.root(object)
            {
                self.change(root, object, "add to");
            }
            return self.result_of(id, method.span, ty.target(), given, args, actual);
        }
        // Every type has a method `copy`, and a method wins over a field.
        if method.name != "copy"
            && let Some((id, function)) = self.function_field(&ty, &method.name)
        {
            self.use_symbol(id, method.span);
            return self.value_call(callee, &function, args);
        }
        let target = ty.target().clone();
        // Every value has `copy`, but a module or a type isn't a value.
        let is_value = !matches!(target, Ty::Module(_) | Ty::TypeName(..));
        let is_unread = self.is_unread(&target) && !(is_value && method.name == "copy");
        let known = METHODS.iter().find(|m| m.name == method.name);
        if let Some((id, _)) = self.root(object) {
            let is_open = is_unread || self.is_open(&target);
            if known.is_some_and(|m| m.changes) && !is_open {
                self.change(id, object, "add to");
            } else if known.is_none() || is_open {
                // This might change the value, so don't call its `mut` unused.
                self.symbols[id].changed = true;
            }
        }
        if is_unread {
            self.open_args(args);
            return Ty::Unknown;
        }

        let is_open = self.is_type_param(&target) && method.name != "copy";
        if target == Ty::Unknown || is_open {
            // This may be a call to any method with this name, so none of them is unused.
            for id in 0..self.symbols.len() {
                if self.symbols[id].kind == Kind::Variant && self.symbols[id].name == method.name {
                    // `T.Leaf(key: 1)`
                    for name in args.iter().filter_map(|a| a.name.as_ref()) {
                        let field = self.member(id, &name.name);
                        self.unresolved_args
                            .extend(field.map(|f| (f, name.clone())));
                    }
                }
                let s = &mut self.symbols[id];
                if s.kind == Kind::Method && s.name == method.name {
                    s.reads += 1;
                    self.use_trait_of(id);
                    for name in args.iter().filter_map(|a| a.name.as_ref()) {
                        let param = self.param_called(id, name);
                        self.unresolved_args.extend(param.map(|param| (param, name.clone())));
                    }
                }
            }
            self.unresolved.push(method.clone());
            self.open_args(args);
            return Ty::Unknown;
        }
        let is_text = target.receiver() == On::Text;
        let is_num = matches!(
            target.receiver(),
            On::Float | On::SignedInt | On::UnsignedInt
        );
        if let ("insert", Ty::List(item), [index, value, ..]) =
            (method.name.as_str(), &target, args)
        {
            self.expect(&index.value, &Ty::named("usize"));
            self.expect(&value.value, item);
        }
        let number_op = NumberOp::method(&method.name).filter(|_| is_bytes(&target));
        if let (Some(op), [at, rest @ ..]) = (number_op, args) {
            self.expect(&at.value, &Ty::named("usize"));
            for number in rest {
                self.expect(&number.value, &Ty::named(op.number.as_str()));
            }
        }
        if let ("get_or_insert", Ty::Map(key_ty, value_ty), [key, value, ..]) =
            (method.name.as_str(), &target, args)
        {
            self.expect(&key.value, key_ty);
            self.expect(&value.value, value_ty);
        }
        let own_bytes = || Ty::List(Box::new(Ty::named("u8")));
        let bytes = || Ty::reference(false, own_bytes());
        let takes_over = method.name == "from_utf8" && matches!(&actual[..], [(Ty::List(_), _)]);
        if takes_over {
            self.taken_over.insert(method.span.start);
        }
        let wanted = match (method.name.as_str(), &target) {
            ("push", Ty::List(item)) => Some((**item).clone()),
            ("append", Ty::List(_)) => Some(target.clone()),
            ("extend", Ty::List(_)) => Some(Ty::reference(false, target.clone())),
            ("contains" | "index_of", ty) if is_bytes(ty) && matches!(&actual[..], [(given, _)] if is_text_or_list(given)) => {
                Some(bytes())
            }
            ("contains" | "index_of", Ty::List(item) | Ty::Array(item, _)) => {
                Some((**item).clone())
            }
            ("split" | "starts_with" | "ends_with", ty) if is_bytes(ty) => Some(bytes()),
            ("join", Ty::List(_)) => Some(Ty::view()),
            ("get" | "swap" | "slice", Ty::List(_) | Ty::Array(..)) => Some(Ty::named("usize")),
            ("remove" | "remove_range" | "truncate", Ty::List(_)) | ("reserve", _) => Some(Ty::named("usize")),
            ("next_key", Ty::Map(..)) => Some(Ty::reference(true, Ty::named("usize"))),
            ("get" | "contains" | "remove", Ty::Map(key, _)) => Some((**key).clone()),
            ("push", _) if is_text => Some(Ty::named("char")),
            ("from", Ty::TypeName(..)) => Some(Ty::named("u32")),
            ("from_utf8", Ty::TypeName(..)) if takes_over => Some(own_bytes()),
            ("from_utf8", Ty::TypeName(..)) => Some(bytes()),
            ("byte" | "slice", _) if is_text => Some(Ty::named("usize")),
            (
                "min" | "max" | "clamp" | "wrapping_add" | "wrapping_sub" | "wrapping_mul"
                | "checked_add" | "checked_sub" | "checked_mul" | "saturating_add"
                | "saturating_sub" | "saturating_mul",
                _,
            ) if is_num => Some(target.settled()),
            _ if is_text => Some(Ty::view()),
            _ => None,
        };
        if let Some(wanted) = wanted {
            let looks_up = matches!(&method.name[..], "contains" | "index_of" | "get" | "remove");
            for arg in args {
                if looks_up { self.expect_to_read(&arg.value, &wanted) } else { self.expect(&arg.value, &wanted) }
            }
        }
        if !methods_on(&target).any(|m| m.name == method.name) {
            self.unknown_method(&target, method);
            return Ty::Unknown;
        }
        if matches!(&method.name[..], "contains" | "index_of")
            && let Ty::List(item) | Ty::Array(item, _) = &target
        {
            let name = if method.name == "contains" { "contains" } else { "index_of" };
            self.compare(name, method.span, None, &target);
            let equals = compared(item).and_then(|ty| self.method_of(ty, "equals"));
            self.called.extend(equals.map(|id| (id, method.span)));
        }
        if let Some(item) = of_item {
            return self.result_of_item_fn(item, (whole.span, object.span), &method.name, args, &actual);
        }
        if let Some(op) = number_op {
            return if op.writes { Ty::Void } else { Ty::named(op.number.as_str()) };
        }
        match (method.name.as_str(), target) {
            ("copy", _) => ty.copied(),
            ("string", _) => Ty::named("str"),
            ("len", _) => Ty::named("usize"),
            ("push" | "push_str" | "swap" | "reserve", _) => Ty::Void,
            ("insert" | "append" | "extend" | "truncate" | "remove_range" | "clear" | "reverse", Ty::List(_)) => {
                Ty::Void
            }
            ("pop" | "remove", Ty::List(item)) => Ty::opt(*item),
            ("next_key", Ty::Map(key, _)) => Ty::opt(Ty::reference(false, *key)),
            ("get", Ty::List(item) | Ty::Array(item, _) | Ty::Map(_, item))
            | ("first" | "last", Ty::List(item) | Ty::Array(item, _)) => {
                Ty::opt(Ty::reference(false, *item))
            }
            ("sum", Ty::List(item) | Ty::Array(item, _)) => item.settled(),
            ("min" | "max", Ty::List(item) | Ty::Array(item, _)) if is_number(&item) || *item == Ty::named("char") => {
                Ty::opt(item.settled())
            }
            ("min" | "max", Ty::List(item) | Ty::Array(item, _)) if item.receiver() == On::Text => Ty::opt(Ty::view()),
            ("min" | "max", Ty::List(item) | Ty::Array(item, _)) => Ty::opt(Ty::reference(false, *item)),
            ("remove", Ty::Map(_, value)) => Ty::opt(*value),
            ("get_or_insert", Ty::Map(_, value)) => Ty::reference(true, *value),
            ("take", target @ Ty::Opt(_)) => target,
            ("slice", Ty::List(item) | Ty::Array(item, _)) => {
                Ty::opt(Ty::reference(false, Ty::List(item)))
            }
            ("slice" | "strip_prefix" | "strip_suffix", _) => Ty::opt(Ty::view()),
            ("trim", ty) if is_bytes(&ty) => bytes(),
            ("trim", _) => Ty::view(),
            ("lines" | "split", ty) if is_bytes(&ty) => Ty::List(Box::new(bytes())),
            ("lines" | "split", _) => Ty::List(Box::new(Ty::view())),
            ("replace" | "to_lower" | "to_upper" | "join", _) => Ty::named("str"),
            ("byte", _) => Ty::opt(Ty::named("u8")),
            ("bytes", _) => bytes(),
            ("text", _) => Ty::opt(Ty::view()),
            ("find" | "index_of", _) => Ty::opt(Ty::named("usize")),
            ("parse_int", _) => Ty::opt(Ty::named("int")),
            ("parse_float", _) => Ty::opt(Ty::named("float")),
            ("from", _) => Ty::opt(Ty::named("char")),
            ("from_utf8", _) if takes_over => Ty::Fails(Box::new(Ty::named("str")), Box::new(own_bytes())),
            ("from_utf8", _) => Ty::opt(Ty::named("str")),
            (
                "abs" | "count_ones" | "leading_zeros" | "trailing_zeros" | "sqrt" | "floor" | "ceil" | "round" | "min" | "max" | "wrapping_add"
                | "wrapping_sub" | "wrapping_mul" | "saturating_add" | "saturating_sub"
                | "saturating_mul",
                target,
            ) => target.settled(),
            ("checked_add" | "checked_sub" | "checked_mul", target) => Ty::opt(target.settled()),
            ("is_empty" | "contains" | "starts_with" | "ends_with", _)
            | ("is_some" | "is_none" | "is_nan" | "is_inf" | "is_finite", _)
            | ("is_digit" | "is_letter" | "is_space", _) => Ty::named("bool"),
            _ => Ty::Unknown,
        }
    }

    /// The type of the items that `filter`, `map` and the other methods with a function go over. A closure gets one of
    /// them, and that is written down for it here.
    fn item_fn(&mut self, ty: &Ty, object: &Expr, method: &Ident, args: &[CallArg]) -> Option<Ty> {
        const WITH_ITEMS: [&str; 8] = ["filter", "map", "find", "any", "all", "count", "retain", "sort_by"];
        let (Ty::List(item) | Ty::Array(item, _)) = ty.target() else { return None };
        if !WITH_ITEMS.contains(&&method.name[..]) || self.method_of(ty.target(), &method.name).is_some() {
            return None;
        }
        let item = (**item).clone();
        let gets = item.clone().borrowed(false);
        for arg in args
            .iter()
            .filter(|arg| matches!(arg.value.kind, ExprKind::Closure(_)))
        {
            self.lends(arg);
            let told = self
                .closures
                .remove(&arg.value.span)
                .map_or(Ty::Unknown, |known| known.gives);
            let gives = if method.name == "map" {
                told
            } else {
                Ty::named("bool")
            };
            let count = if method.name == "sort_by" { 2 } else { 1 };
            self.closures.insert(
                arg.value.span,
                KnownClosure::new(vec![gets.clone(); count], gives),
            );
        }
        // `map` makes new values, and `filter` and `find` give those as they are.
        Some(if self.new_items.contains(&object.span) { item } else { gets })
    }

    fn result_of_item_fn(
        &mut self,
        item: Ty,
        (call, list): (Span, Span),
        name: &str,
        args: &[CallArg],
        actual: &[(Ty, bool)],
    ) -> Ty {
        match name {
            "filter" => {
                if self.new_items.contains(&list) {
                    self.new_items.insert(call);
                }
                Ty::List(Box::new(item))
            }
            "map" => {
                self.new_items.insert(call);
                let by_closure = args.first().and_then(|arg| self.closures.get(&arg.value.span)).map(|known| known.gives.clone());
                let gives = match actual.first() {
                    Some((Ty::Fn(f), _)) => f.result(),
                    _ => by_closure.unwrap_or(Ty::Unknown),
                };
                Ty::List(Box::new(gives.settled()))
            }
            "find" => Ty::opt(item),
            "count" => Ty::named("usize"),
            "retain" | "sort_by" => Ty::Void,
            _ => Ty::named("bool"),
        }
    }

    /// The type of `replace(&mut place, value)`: what was in the place before.
    fn replaced(&mut self, args: &[CallArg], actual: &[(Ty, bool)]) -> Ty {
        let Some((Ty::Ref { inner, .. }, _)) = actual.first() else {
            return Ty::Unknown;
        };
        let ty = (**inner).clone();
        if let Some(value) = args.get(1) {
            self.expect(&value.value, &ty);
        }
        ty
    }

    /// Advice for a method that this kind of value doesn't have.
    fn unknown_method(&mut self, target: &Ty, method: &Ident) {
        if matches!(target, Ty::Opt(_)) {
            self.error(
                "unhandled-none",
                format!("this could be `none`, so it has no `{}` yet", method.name),
                method.span,
            );
            self.help("handle `none` first: `let value = ... else { return }`");
            return;
        }
        self.error(
            "unknown-method",
            format!("`{target}` has no method called `{}`", method.name),
            method.span,
        );
        let function = self.globals.get(&method.name).copied();
        if let Some(id) = function.filter(|&id| self.symbols[id].kind == Kind::Fn) {
            let borrow = match self.symbols[id].params.first() {
                Some((_, Ty::Ref { mutable: true, .. })) => "&mut ",
                Some((_, Ty::Ref { .. })) => "&",
                _ => "",
            };
            self.help(format!(
                "`{0}` is a function, so write `{0}({borrow}...)`",
                method.name
            ));
            self.use_symbol(id, method.span);
            return;
        }
        let mut known: Vec<String> = methods_on(target).map(|m| m.name.to_string()).collect();
        if let Some(parent) = self
            .global_of(target, Kind::Struct)
            .or_else(|| self.global_of(target, Kind::Enum))
        {
            known.extend(self.function_names(parent, true));
        }
        match name_of_end(&method.name, |other| known.iter().any(|known| known == other)) {
            Some(end) => self.help(format!("did you mean `{end}`?")),
            None => self.suggest(&method.name, &known),
        }
    }

    // --- when ---

    fn when(&mut self, whole: &Expr, scrutinee: &Expr, arms: &[WhenArm], is_value: bool) -> Ty {
        let ty = self.expr(scrutinee);
        let target = ty.target().clone();
        if self.file == 0 && self.is_json(&target) {
            self.json_whens.push((whole.span, matches!(ty, Ty::Ref { mutable: false, .. })));
        }
        // If the type isn't known, the first variant name can still tell which enum this is.
        let is_open = self.is_open(&target);
        // It can also be an enum of a module that couldn't be read.
        let all_known = !self.symbols.iter().any(|s| match &s.origin {
            Some(origin) if origin.item.is_some() => origin.target.is_none(),
            Some(origin) => origin.module.is_none(),
            None => false,
        });
        let parent = self.global_of(&target, Kind::Enum).or_else(|| {
            if !is_open {
                return None;
            }
            let mut patterns = arms.iter().flat_map(WhenArm::patterns);
            patterns.find_map(|pattern| match pattern {
                Pattern::Variant {
                    module,
                    qualifier: Some(q),
                    ..
                } => self.enum_named(module.as_deref(), q),
                Pattern::Variant { name, .. } if all_known => {
                    let mut owners = self
                        .symbols
                        .iter()
                        .filter(|s| s.kind == Kind::Variant && s.name == name.name)
                        .filter_map(|s| s.parent);
                    owners.next().filter(|_| owners.next().is_none())
                }
                _ => None,
            })
        });

        let mut covered: Vec<String> = Vec::new();
        let mut wildcard = false;
        let mut result = Ty::Void;
        for arm in arms {
            // The compiler refuses a value that is there twice, and one message is enough.
            let known = covered.len();
            covered.extend(arm.patterns().map(pattern_label));
            let is_repeated = |i: usize| covered[..i].contains(&covered[i]);
            let is_refused = |(i, p)| !is_wildcard(p) && is_repeated(known + i);
            if wildcard && !arm.patterns().enumerate().any(is_refused) {
                let last = arm.others.last().unwrap_or(&arm.pattern);
                self.warn(
                    "duplicate-arm",
                    "an earlier arm already covers this one, so it never runs",
                    arm.pattern.span().merge(last.span()),
                );
                self.mark_unused();
            }
            self.scopes.push(HashMap::new());
            self.block_ends.push(arm.body.span.end);
            for (i, pattern) in arm.patterns().enumerate() {
                if is_refused((i, pattern)) {
                    // The compiler says which value it is.
                    let message = "an earlier arm already covers this value";
                    self.error("duplicate-arm", message, pattern.span());
                    self.help("remove one of the two");
                }
                wildcard |= is_wildcard(pattern);
                self.pattern(pattern, parent, &ty, arm.body.span);
                if parent.is_none()
                    && is_open
                    && let Pattern::Variant {
                        module: None,
                        qualifier: None,
                        name,
                        ..
                    } = pattern
                    && self.constant_in(None, name).is_none()
                {
                    self.unresolved.push(name.clone());
                }
            }
            let found = self.block(&arm.body, is_value);
            // The earlier arms say what type this one has to have.
            if is_value && result.decides() {
                self.expect_last(&arm.body, &result);
            }
            result = either(result, found);
            self.block_ends.pop();
            self.scopes.pop();
        }

        if wildcard {
            return result;
        }
        // Written like the arms that are there: `Ok`, `Status.Ok` or `http.Status.Ok`.
        let patterns = || arms.iter().flat_map(WhenArm::patterns);
        let owners = patterns().filter_map(|pattern| match pattern {
            Pattern::Variant {
                module, qualifier, ..
            } => Some(module.as_deref().into_iter().chain(qualifier)),
            _ => None,
        });
        let owner = owners.last();
        let owner: String = (owner.into_iter().flatten())
            .map(|name| format!("{}.", name.name))
            .collect();
        let missing: Vec<(String, String)> = if let Some(parent) = parent {
            self.members(parent)
                .into_iter()
                .map(|id| &self.symbols[id])
                .filter(|s| !covered.contains(&s.name))
                .map(|s| (s.name.clone(), format!("{owner}{}", arm_text(s))))
                .collect()
        } else if target == Ty::named("bool") && patterns().any(|p| p.constant().is_some()) {
            // Only the compiler works out what a constant is.
            return result;
        } else if target == Ty::named("bool") {
            ["true", "false"]
                .iter()
                .filter(|v| !covered.iter().any(|c| c == *v))
                .map(|v| (v.to_string(), v.to_string()))
                .collect()
        } else if !is_open
            || patterns().any(|pattern| {
                matches!(
                    pattern,
                    Pattern::Literal {
                        lit: Literal::Int { .. } | Literal::Str(_) | Literal::Char(_),
                        ..
                    }
                )
            })
        {
            self.error(
                "missing-arm",
                "this `when` doesn't cover every value",
                whole.span,
            );
            self.help("add a `_ { ... }` arm for everything else");
            self.fix(
                "Add a `_` arm",
                false,
                arms_edit(whole, arms, &["_".into()]),
            );
            return result;
        } else {
            Vec::new()
        };
        if !missing.is_empty() {
            let (names, texts): (Vec<String>, Vec<String>) = missing.into_iter().unzip();
            self.error(
                "missing-arm",
                format!("this `when` doesn't cover {}", list_names(&names, "or")),
                whole.span,
            );
            self.help(format!("add a `{} {{ ... }}` arm", texts[0]));
            let title = if texts.len() == 1 {
                format!("Add a `{}` arm", texts[0])
            } else {
                "Add the missing arms".to_string()
            };
            self.fix(title, false, arms_edit(whole, arms, &texts));
        }
        result
    }

    /// The enum in a pattern such as `http.Status.Ok`.
    fn enum_named(&self, module: Option<&Ident>, name: &Ident) -> Option<SymbolId> {
        let id = match module {
            Some(module) => self.item_in(*self.globals.get(&module.name)?, &name.name)?,
            None => self.target(*self.globals.get(&name.name)?),
        };
        (self.symbols[id].kind == Kind::Enum).then_some(id)
    }

    /// The constant `MAX`, or `limits.MAX` for the module `limits`.
    fn constant_in(&self, module: Option<&Ident>, name: &Ident) -> Option<SymbolId> {
        let id = match module {
            Some(module) => self.item_in(*self.globals.get(&module.name)?, &name.name)?,
            None => *self.globals.get(&name.name)?,
        };
        (self.symbols[self.target(id)].kind == Kind::Const).then_some(id)
    }

    fn pattern(&mut self, pattern: &Pattern, parent: Option<SymbolId>, ty: &Ty, body: Span) {
        if let Pattern::Range { start, end, .. } = pattern {
            self.pattern(start, parent, ty, body);
            self.pattern(end, parent, ty, body);
            return;
        }
        let Pattern::Variant {
            module,
            qualifier,
            name,
            bindings,
            ..
        } = pattern
        else {
            return;
        };
        if parent.is_none()
            && module.is_none()
            && bindings.is_empty()
            && let Some(id) = self.constant_in(qualifier.as_ref(), name)
        {
            match qualifier {
                Some(module) => _ = self.use_item(module, name),
                None => self.use_symbol(id, name.span),
            }
            return;
        }
        // What isn't an enum can only be compared with a constant.
        if parent.is_none() && module.is_none() && bindings.is_empty() && !self.is_open(ty.target()) {
            let first = qualifier.as_ref().unwrap_or(name);
            match self.globals.get(&first.name) {
                Some(&id) => self.use_symbol(id, first.span),
                None => self.unknown(&first.name, first.span, "unknown-constant"),
            }
            return;
        }
        match (module, qualifier) {
            (Some(module), Some(q)) => _ = self.use_item(module, q),
            (None, Some(q)) => {
                let id = self.globals.get(&q.name).copied();
                if let Some(id) = id.filter(|&id| self.symbols[id].kind.is_type()) {
                    self.use_symbol(id, q.span);
                } else {
                    let message = format!("there is no enum called `{}`", q.name);
                    self.error("unknown-enum", message, q.span);
                    let types = self.type_names();
                    self.suggest(&q.name, &types);
                }
            }
            _ => {}
        }
        let mut fields = Vec::new();
        let mut types = self.types_in(ty.target());
        // Depending on what `T` is, this could be a copy or a pointer.
        let is_guess = self.is_open(ty.target()) && !self.type_params.is_empty();
        if let Some(parent) = parent {
            for param in &self.symbols[parent].type_params {
                types.entry(param.clone()).or_insert(Ty::Unknown);
            }
            match self.member(parent, &name.name) {
                Some(id) => {
                    self.use_symbol(id, name.span);
                    fields = self.symbols[id].params.clone();
                    if fields.len() != bindings.len() {
                        self.error(
                            "wrong-arguments",
                            format!(
                                "`{}` holds {}, but this names {}",
                                name.name,
                                count(fields.len(), "value"),
                                bindings.len()
                            ),
                            name.span,
                        );
                    }
                }
                None => self.unknown_member(parent, name, "variant"),
            }
        }
        for (i, binding) in bindings.iter().enumerate() {
            let field = fields.get(i).map_or(Ty::Unknown, |f| f.1.fill(&types));
            let field = match ty {
                Ty::Ref { mutable: true, .. } => field.borrowed(true),
                _ if is_guess => Ty::Unknown,
                Ty::Ref { mutable: false, .. } => field.borrowed(false),
                _ => field,
            };
            // In `A(n) | B(n)`, both are the same variable.
            let scope = self.scopes.last();
            let known = scope.and_then(|scope| scope.get(&binding.name).copied());
            if let Some(id) = known {
                self.symbols[id].uses.push(binding.span);
                continue;
            }
            let id = self.declare_local(binding, Kind::Binding, binding.span, field);
            self.symbols[id].visible = body;
            self.needed.insert(id);
        }
    }

    // --- unused names ---

    fn report_unused(&mut self) {
        // Without either of these, the file could be an example, or not be finished.
        let is_used = self.globals.contains_key("main")
            || self.has_tests
            || (!self.paths.is_empty() && self.symbols.iter().any(|s| s.module == 0 && s.is_pub));
        for id in 0..self.symbols.len() {
            if self.symbols[id].file != 0 || self.symbols[id].name.starts_with('_') {
                continue;
            }
            let s = self.symbols[id].clone();
            if s.kind == Kind::Const {
                if is_used && s.reads == 0 && !s.is_pub {
                    self.warn(
                        "unused-constant",
                        format!("`{}` is never used", s.name),
                        s.span,
                    );
                    self.mark_unused();
                }
                continue;
            }
            if matches!(s.kind, Kind::Fn | Kind::Method) {
                let is_main = s.kind == Kind::Fn && s.name == "main";
                // Other modules can call a `pub` function.
                let is_for_compiler = s.is_auto || s.is_equals() || s.is_for_json;
                // What a trait asks for has to be there.
                let is_for_compiler =
                    is_for_compiler || s.of_trait.is_some() || !s.stands_for.is_empty();
                if is_used && s.reads == 0 && !is_main && !s.is_pub && !is_for_compiler {
                    self.warn(
                        "unused-function",
                        format!("`{}` is never called", s.name),
                        s.span,
                    );
                    self.mark_unused();
                }
                continue;
            }
            if s.kind == Kind::TypeParam && s.reads == 0 {
                let message = format!("`{}` is never used", s.name);
                self.warn("unused-type-parameter", message, s.span);
                self.mark_unused();
                self.help("remove it from the brackets");
                continue;
            }
            // A method takes `self` so that it can be called on a value, even if it never reads it.
            if !s.kind.is_local() || s.name == "self" {
                continue;
            }
            // In a trait, a parameter is there for the `impl`s, which have to use the same name.
            let is_trait = |id: SymbolId| self.symbols[id].kind == Kind::Trait;
            let is_in_trait = |id: SymbolId| self.symbols[id].parent.is_some_and(is_trait);
            if s.kind == Kind::Param && s.parent.is_some_and(is_in_trait) {
                continue;
            }
            // It can be there to stay open until the end of the block, as in `let guard = m.lock()`.
            if s.reads == 0 && !self.closes(&s.ty) {
                let (rule, message) = match s.kind {
                    Kind::Param => ("unused-parameter", format!("`{}` is never used", s.name)),
                    _ if s.writes > 0 => (
                        "unused-variable",
                        format!("`{}` gets a value, but nothing reads it", s.name),
                    ),
                    _ => ("unused-variable", format!("`{}` is never used", s.name)),
                };
                self.warn(rule, message, s.span);
                self.mark_unused();
                if let Some(&number) = self.numbers.get(&id) {
                    self.help("leave it out, and the loop only gives the items");
                    self.fix(format!("Remove `{}`", s.name), true, vec![(number, String::new())]);
                    continue;
                }
                // A trait says which parameters the functions of its `impl`s have.
                let is_asked_for = s.kind == Kind::Param
                    && s.parent.is_some_and(|id| {
                        let function = &self.symbols[id];
                        function.of_trait.is_some() || !function.stands_for.is_empty()
                    });
                let remove = match is_asked_for || self.needed.contains(&id) {
                    true => "",
                    false => "remove it, or ",
                };
                self.help(format!(
                    "{remove}call it `_{}` if that's on purpose",
                    s.name
                ));
                // A call can still say `by: 3` when the parameter is called `_by`.
                let is_inside = |at: &Span| {
                    s.kind != Kind::Param || s.visible.start <= at.start && at.end <= s.visible.end
                };
                let edits = std::iter::once(s.span)
                    .chain(s.uses.iter().copied().filter(is_inside))
                    .map(|at| (Span::new(at.start, at.start), "_".to_string()))
                    .collect();
                self.fix(format!("Rename to `_{}`", s.name), false, edits);
            } else if s.kind == (Kind::Let { mutable: true }) && !s.changed && !s.from_new {
                self.warn(
                    "unused-mut",
                    format!("`{}` never changes, so it doesn't need `mut`", s.name),
                    s.span,
                );
                // `lint::check` leaves the comments between `let` and the name alone.
                let start = s.full.start + "let".len();
                self.fix(
                    "Remove `mut`",
                    true,
                    vec![(Span::new(start, s.span.start), String::new())],
                );
            }
        }
    }

    fn report_unused_imports(&mut self, imports: &[Import]) {
        // They were declared first, in this order.
        let mut ids = 0..;
        for import in imports {
            let (count, braces) = match &import.kind {
                ImportKind::Module { .. } => (1, false),
                ImportKind::Names { names, braces } => (names.len(), *braces),
            };
            let ids: Vec<SymbolId> = ids.by_ref().take(count).collect();
            // What isn't there is a mistake of its own.
            let is_missing = |origin: &Origin| match &origin.item {
                _ if self.paths.is_empty() => false,
                Some(_) => origin.target.is_none(),
                None => origin.module.is_none(),
            };
            let is_unused = |id: &SymbolId| {
                let s = &self.symbols[*id];
                let is_missing = s.origin.as_ref().is_some_and(is_missing);
                s.reads == 0 && !s.name.starts_with('_') && !is_missing
            };
            let unused: Vec<SymbolId> = ids.iter().copied().filter(is_unused).collect();
            for id in unused {
                let Symbol { name, full, .. } = self.symbols[id].clone();
                let message = format!("`{name}` is never used");
                if count == 1 {
                    // Between braces, a comment that allows this is next to the name.
                    let span = if braces { full } else { import.span };
                    self.warn("unused-import", message, span);
                    let edits = vec![(import.span, String::new())];
                    self.fix("Remove this import", true, edits);
                } else {
                    self.warn("unused-import", message, full);
                    // Each name goes by itself, because a comment can allow one of the others. One of
                    // the commas next to it goes too.
                    let next = ids.iter().find(|&&other| other > id);
                    let before = ids.iter().rfind(|&&other| other < id);
                    let gone = match (next, before) {
                        (Some(&next), _) => Span::new(full.start, self.symbols[next].full.start),
                        (None, Some(&before)) => Span::new(self.symbols[before].full.end, full.end),
                        (None, None) => full,
                    };
                    let title = format!("Remove `{name}` from this import");
                    self.fix(title, true, vec![(gone, String::new())]);
                }
                self.mark_unused();
            }
        }
    }

    fn mark_unused(&mut self) {
        if let Some(lint) = self.lints.last_mut() {
            lint.unused = true;
        }
    }
}

// -------------------------------------------------------------------------------------------------
// Helpers
// -------------------------------------------------------------------------------------------------

fn names(params: &[Ident]) -> Vec<String> {
    params.iter().map(|p| p.name.clone()).collect()
}

/// The type of the function that a value of this type is, also behind a `&` or with a `?`.
fn wanted_function(mut ty: &Ty) -> Option<&FnTy> {
    while let Ty::Ref { inner, .. } | Ty::Opt(inner) = ty {
        ty = inner;
    }
    match ty {
        Ty::Fn(f) => Some(f),
        _ => None,
    }
}

/// True if a closure can be in this value, so its type has to be known before the value is read.
fn has_closure(value: &Expr) -> bool {
    let has_last = |block: &Block| matches!(block.stmts.last(), Some(Stmt { kind: StmtKind::Expr { expr, has_semi: false }, .. }) if has_closure(expr));
    match &value.kind {
        ExprKind::Closure(_) => true,
        ExprKind::Unary {
            op: UnaryOp::Ref | UnaryOp::RefMut,
            expr,
        } => has_closure(expr),
        ExprKind::List(items) => items.iter().any(has_closure),
        ExprKind::ArrayRepeat { value, .. } => has_closure(value),
        ExprKind::Map(entries) => entries.iter().any(|(_, value)| has_closure(value)),
        ExprKind::Ternary {
            then_expr,
            else_expr,
            ..
        } => has_closure(then_expr) || has_closure(else_expr),
        ExprKind::If {
            then_branch,
            else_branch,
            ..
        } => {
            has_last(then_branch)
                || match else_branch.as_deref() {
                    Some(ElseBranch::If(nested)) => has_closure(nested),
                    Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => has_last(block),
                    None => false,
                }
        }
        ExprKind::When { arms, .. } => arms.iter().any(|arm| has_last(&arm.body)),
        ExprKind::Block(block) => has_last(block),
        _ => false,
    }
}

fn arguments(
    written: impl IntoIterator<Item = Ty>,
    values: &[CallArg],
    actual: Vec<(Ty, bool)>,
) -> Vec<Arg> {
    let all = written.into_iter().zip(values).zip(actual);
    all.map(|((written, value), (actual, guess))| Arg {
        written,
        literal: fits_several_types(&value.value),
        quoted: has_only_quoted(&value.value),
        guess,
        function: None,
        is_closure: matches!(value.value.kind, ExprKind::Closure(_)),
        actual,
    })
    .collect()
}

/// The values that leave a closure with this body, and whether each one is an error: `return 1` and `fail 2`. Those of
/// closures inside it are for them.
fn exits_of(body: &Block) -> Vec<(&Expr, bool)> {
    let (mut exits, mut inside) = (Vec::new(), Vec::new());
    in_block(body, &mut |node| match node {
        Node::Stmt(Stmt {
            kind: StmtKind::Fail(value),
            ..
        }) => exits.push((value, true)),
        Node::Stmt(Stmt {
            kind: StmtKind::Return(Some(value)),
            ..
        }) => exits.push((value, false)),
        Node::Expr(Expr {
            kind: ExprKind::Closure(_),
            span,
        }) => inside.push(*span),
        _ => {}
    });
    let is_inside = |at: Span| {
        inside
            .iter()
            .any(|c: &Span| c.start <= at.start && at.end <= c.end)
    };
    exits.retain(|(value, _)| !is_inside(value.span));
    exits
}

/// `Stack[int]`, or just `User` for a type that isn't generic.
fn version(name: &str, args: Vec<Ty>) -> Ty {
    if args.is_empty() {
        Ty::named(name)
    } else {
        Ty::Generic(name.to_string(), args)
    }
}

/// True for a module, or for a type of a module that couldn't be read. Its fields, variants and
/// functions aren't known.
fn is_unread(
    symbols: &[Symbol],
    globals: &HashMap<String, SymbolId>,
    types: &HashMap<String, SymbolId>,
    ty: &Ty,
) -> bool {
    let is_import = |name| {
        let id: Option<&SymbolId> = globals.get(name);
        id.is_some_and(|&id| symbols[id].kind == Kind::Import)
    };
    match ty.parts() {
        Some((name, _)) => !types.contains_key(name) && (name.contains('.') || is_import(name)),
        None => matches!(ty, Ty::Module(_)),
    }
}

/// True if a value of this type closes itself: it has an `auto fn close`, or it holds something that
/// has one.
fn closes(
    symbols: &[Symbol],
    types: &HashMap<String, SymbolId>,
    ty: &Ty,
    seen: &mut Vec<Ty>,
) -> bool {
    // Nothing is in an array without items. What is behind a pointer belongs to something else.
    let has_none = |ty: &Ty| matches!(ty, Ty::Array(_, Len::Number(0)) | Ty::Ref { .. });
    holds(symbols, types, ty, seen, &|ty| {
        has_none(ty).then_some(false)
    })
}

/// The same, or it holds a `&mut` pointer. The compiler doesn't make an exception for an empty array.
fn is_one_only(
    symbols: &[Symbol],
    types: &HashMap<String, SymbolId>,
    ty: &Ty,
    seen: &mut Vec<Ty>,
) -> bool {
    let is_mut = |ty: &Ty| match ty {
        Ty::Ref { mutable, .. } => Some(*mutable),
        _ => None,
    };
    holds(symbols, types, ty, seen, &is_mut)
}

/// True if a value of this type has an `auto fn close`, or holds something that has one. `known` answers
/// this for some types without a look inside. A type can hold itself, so `seen` are the ones that were
/// looked at already.
fn holds(
    symbols: &[Symbol],
    types: &HashMap<String, SymbolId>,
    ty: &Ty,
    seen: &mut Vec<Ty>,
    known: &dyn Fn(&Ty) -> Option<bool>,
) -> bool {
    if let Some(answer) = known(ty) {
        return answer;
    }
    let id = match ty {
        Ty::List(inner) | Ty::Array(inner, _) | Ty::Opt(inner) => {
            return holds(symbols, types, inner, seen, known);
        }
        Ty::Map(key, value) => {
            return holds(symbols, types, key, seen, known)
                || holds(symbols, types, value, seen, known);
        }
        Ty::Named(name) | Ty::Generic(name, _) => types.get(name),
        _ => return false,
    };
    // A generic type that holds a bigger version of itself never ends.
    let Some(&id) = id.filter(|_| !seen.contains(ty) && seen.len() < 100) else {
        return false;
    };
    seen.push(ty.clone());
    let filled = types_in(symbols, types, ty);
    symbols[id].children.iter().any(|&child| {
        let child = &symbols[child];
        let mut parts = match child.kind {
            Kind::Method => return child.is_auto,
            Kind::Variant => child.params.iter().map(|p| &p.1).collect(),
            _ => vec![&child.ty],
        }
        .into_iter();
        parts.any(|part| holds(symbols, types, &part.fill(&filled), seen, known))
    })
}

fn target(symbols: &[Symbol], id: SymbolId) -> SymbolId {
    let origin = symbols[id].origin.as_ref();
    origin.and_then(|origin| origin.target).unwrap_or(id)
}

/// True if code in this module can use a field or function of a type. All variants can be used.
fn is_visible(symbols: &[Symbol], symbol: &Symbol, module: usize) -> bool {
    let is_variant = |s: &Symbol| s.kind == Kind::Variant;
    symbol.module == module
        || symbol.is_pub
        || is_variant(symbol)
        || symbol.parent.is_some_and(|p| is_variant(&symbols[p]))
}

/// What the type parameters of a struct or enum are in this type.
fn types_in(symbols: &[Symbol], globals: &HashMap<String, SymbolId>, ty: &Ty) -> Types {
    let Some((name, args)) = ty.target().parts() else {
        return Types::new();
    };
    let params = globals.get(name).map(|&id| symbols[id].type_params.iter());
    let params = params.into_iter().flatten().cloned();
    params.zip(args.iter().cloned()).collect()
}

/// The `first` in `first[int]`.
fn without_types(value: &Expr) -> &Expr {
    bracket_types(value).map_or(value, |(value, _)| value)
}

/// The function called `name` that is written inside a struct or enum, or in an `impl` for the type.
fn method_of(
    symbols: &[Symbol],
    globals: &HashMap<String, SymbolId>,
    built_in: &BuiltIn,
    ty: &Ty,
    name: &str,
) -> Option<SymbolId> {
    let ty = ty.target();
    let children = match ty.parts().and_then(|(owner, _)| globals.get(owner)) {
        Some(&parent) => &symbols[parent].children,
        // What the language gives to these types comes first, except for the methods of a letter.
        None if methods_on(ty).any(|m| m.name == name && m.on != On::Letter) => return None,
        None => built_in.get(built_in_name(ty)?)?,
    };
    let methods = || children.iter().copied().filter(|&id| symbols[id].kind == Kind::Method);
    let by_name = methods().find(|&id| symbols[id].name == name);
    // The old name of an own function comes before one from an `impl`, as for the compiler.
    let own = by_name.filter(|&id| symbols[id].of_trait.is_none());
    own.or_else(|| methods().find(|&id| symbols[id].old_name == Some(name))).or(by_name)
}

/// True for `is_letter` of a `char` and the like. In a file that has a trait with this name for `char`, that one comes first,
/// and in every other file this is the one of the language.
fn is_method_of_letter(ty: &Ty, name: &str) -> bool {
    methods_on(ty.target()).any(|m| m.name == name && m.on == On::Letter)
}

/// The name of a type like `int`, which is the same as `i64`.
fn built_in_name(ty: &Ty) -> Option<&str> {
    match ty {
        Ty::AnyInt => Some("i64"),
        Ty::AnyFloat => Some("f64"),
        Ty::Named(name) | Ty::TypeName(name, _) => Some(match name.as_str() {
            "int" => "i64",
            "float" => "f64",
            name => name,
        }),
        _ => None,
    }
}

/// `fn User.next(&mut self, n: int) -> &str from self.text`, and the parts after the parameters.
#[allow(clippy::type_complexity)]
fn fn_header(
    f: &FnDecl,
    name: &str,
    receiver: Option<&str>,
    to_type: &dyn Fn(&TypeExpr) -> Ty,
) -> (String, Vec<(&'static str, Ty, String)>) {
    let params: Vec<String> = f
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let what = match receiver {
                Some(receiver) if i == 0 => receiver.to_string(),
                _ if p.ty.is_c_part() => p.name.name.clone(),
                _ if f.is_c => format!("{}: {}", p.name.name, fmt_type(&p.ty)),
                _ => format!("{}: {}", p.name.name, to_type(&p.ty)),
            };
            let default = p.default.as_deref().map(|value| format!(" = {}", value_text(value)));
            format!("{what}{}{}", from_text(&p.from), default.unwrap_or_default())
        })
        .collect();
    let results = results(
        (&f.return_type, &f.return_from),
        (&f.error_type, &f.error_from),
        to_type,
    );
    let defaults = f
        .type_defaults
        .iter()
        .map(|(i, ty)| (*i, to_type(ty).to_string()));
    let defaults: Vec<(usize, String)> = defaults.collect();
    let header = format!(
        "{}fn {name}{}({}){}",
        if f.is_auto { "auto " } else { "" },
        fmt_type_params(&f.type_params, &f.type_limits, &defaults),
        params.join(", "),
        results_text(&results, &Types::new()),
    );
    (header, results)
}

/// ` from text, self.name`, or nothing.
fn from_text(paths: &[FromPath]) -> String {
    match paths {
        [] => String::new(),
        _ => {
            let paths: Vec<String> = paths.iter().map(FromPath::to_string).collect();
            format!(" from {}", paths.join(", "))
        }
    }
}

/// What a function gives and how it fails, each with the word in front of it.
fn results(
    ok: (&Option<TypeExpr>, &[FromPath]),
    err: (&Option<TypeExpr>, &[FromPath]),
    to_type: &dyn Fn(&TypeExpr) -> Ty,
) -> Vec<(&'static str, Ty, String)> {
    let part = |word, (ty, from): (&Option<TypeExpr>, &[FromPath])| {
        let ty = ty.as_ref()?;
        Some((word, to_type(ty), from_text(from)))
    };
    let parts = [part("->", ok), part("fails", err)];
    parts.into_iter().flatten().collect()
}

/// ` -> &str from text fails int`, with actual types in place of type parameters.
pub fn results_text(results: &[(&'static str, Ty, String)], types: &Types) -> String {
    let text = |(i, (word, ty, from)): (usize, &(&str, Ty, String))| {
        let ty = ty.fill(types);
        match from.is_empty() && i + 1 == results.len() {
            true => format!(" {word} {ty}"),
            false => format!(" {word} {}{from}", ty.before_more()),
        }
    };
    results.iter().enumerate().map(text).collect()
}

fn literal_type(lit: &Literal) -> Ty {
    match lit {
        Literal::Int { suffix, .. } => suffix.map_or(Ty::AnyInt, |s| Ty::named(s.as_str())),
        Literal::Float { suffix, .. } => suffix.map_or(Ty::AnyFloat, |s| Ty::named(s.as_str())),
        Literal::Char(_) => Ty::named("char"),
        Literal::Str(_) => Ty::view(),
        Literal::Bool(_) => Ty::named("bool"),
        Literal::None => Ty::None,
    }
}

/// True for a letter such as `'a'` that is one byte, so it can also be a `u8`.
fn is_letter(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Literal(Literal::Char(c)) if c.is_ascii())
}

fn is_letter_cast(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Cast { expr, .. } if is_letter(expr))
}

fn is_comparison(op: BinaryOp) -> bool {
    use BinaryOp::*;
    matches!(op, Eq | NotEq | Lt | LtEq | Gt | GtEq)
}

/// The type of a value that comes from one of two branches. This follows `merge_branch_expr_infos`
/// in the checker.
fn either(a: Ty, b: Ty) -> Ty {
    if let Some(ty) = a.before(&b) {
        return ty;
    }
    match (a, b) {
        // A branch that ends with `return` has no value.
        (Ty::Void, ty) | (ty, Ty::Void) => ty,
        // `none` fits any optional type, and makes any other type optional.
        (Ty::None, ty @ (Ty::None | Ty::Opt(_))) | (ty @ Ty::Opt(_), Ty::None) => ty,
        (Ty::None, ty) | (ty, Ty::None) => Ty::opt(ty),
        (a, b) if b == Ty::opt(a.settled()) => b,
        (Ty::AnyInt | Ty::AnyFloat, b @ (Ty::Named(_) | Ty::Opt(_))) => b,
        // Inside the second branch, a literal took the type of the first.
        (a, Ty::Opt(_)) if !matches!(a, Ty::Opt(_)) => Ty::opt(a),
        // Two pointers, where the other one can be used as `b`.
        (
            Ty::Ref {
                inner: from,
                mutable,
            },
            Ty::Ref {
                inner: to,
                mutable: false,
            },
        ) if mutable && from == to
            || matches!((&*from, &*to), (Ty::Array(a, _), Ty::List(b)) if a == b) =>
        {
            Ty::Ref {
                inner: to,
                mutable: false,
            }
        }
        (a, _) => a,
    }
}

/// Whether `expr` is written with a `&` or `&mut` in front.
fn is_lent(expr: &Expr) -> bool {
    matches!(expr.kind, ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut, .. })
}

fn is_mut_reference(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Unary {
            op: UnaryOp::RefMut,
            ..
        }
    )
}

/// The type left after `else` has dealt with an error or a `none`.
fn unwrap(expr: &Expr, ty: Ty) -> Ty {
    // A value inside something else stays there, so this borrows it: `n.next else { return }`.
    let in_place = |inside: &Ty| match inside {
        Ty::Ref { inner, .. } => Ty::Ref {
            mutable: false,
            inner: inner.clone(),
        },
        other => other.clone().borrowed(false),
    };
    match &ty {
        Ty::Fails(ok, _) => (**ok).clone(),
        Ty::Opt(inner) if !is_part(expr) => (**inner).clone(),
        Ty::Ref { inner, .. } => match (&**inner, ty.target()) {
            // `&mut o else { return }` gives a pointer to what is in `o`.
            (Ty::Opt(inside), _) if is_mut_reference(expr) => match &**inside {
                Ty::Ref { mutable: true, .. } => (**inside).clone(),
                other => Ty::reference(true, other.clone()),
            },
            // A pointer to an optional works like the optional that it points at.
            (_, Ty::Opt(inside)) => in_place(inside),
            _ => Ty::Unknown,
        },
        Ty::Opt(inner) => in_place(inner),
        _ => Ty::Unknown,
    }
}

fn is_self(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Ident(name) if name == "self")
}

/// True for a value that is made here, rather than one that a variable already holds.
fn is_new(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Call { .. }
        | ExprKind::Try(_)
        | ExprKind::ElseValue { .. }
        | ExprKind::ElseBlock { .. } => true,
        ExprKind::Ternary {
            then_expr,
            else_expr,
            ..
        } => is_new(then_expr) || is_new(else_expr),
        _ => false,
    }
}

/// True for a new value, and for a part of one, such as `keep().names[0]`.
fn is_made_here(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Field { object, .. } | ExprKind::Index { object, .. } => is_made_here(object),
        ExprKind::List(_) | ExprKind::Map(_) | ExprKind::Format(_) => true,
        _ => is_new(expr),
    }
}

/// True for a field, an item, or what a pointer points at, rather than a whole variable.
fn is_part(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Field { .. }
            | ExprKind::Index { .. }
            | ExprKind::Unary {
                op: UnaryOp::Deref,
                ..
            }
    )
}

fn is_simple(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Ident(_)
            | ExprKind::Field { .. }
            | ExprKind::Index { .. }
            | ExprKind::Call { .. }
    )
}

/// True for `i += 1` and `i = i + 1`, with any number.
fn is_step(target: &Expr, op: AssignOp, value: &Expr) -> bool {
    match op {
        AssignOp::AddAssign | AssignOp::SubAssign => {
            matches!(value.kind, ExprKind::Literal(Literal::Int { .. }))
        }
        AssignOp::Assign => {
            let (start, number) = split_number(value);
            number != 0 && same_place(target, start)
        }
        _ => false,
    }
}

/// Splits `i + 1` and `1 + i` into `i` and 1, and `i + 1 - 3` into `i` and -2. Everything else has a 0.
fn split_number(expr: &Expr) -> (&Expr, i128) {
    let number = |expr: &Expr| match expr.kind {
        ExprKind::Literal(Literal::Int { value, .. }) => i128::try_from(value).ok(),
        _ => None,
    };
    let ExprKind::Binary { left, op, right } = &expr.kind else {
        return (expr, 0);
    };
    let (rest, added) = match (op, number(left), number(right)) {
        (BinaryOp::Add, _, Some(n)) => (left, n),
        (BinaryOp::Sub, _, Some(n)) => (left, -n),
        (BinaryOp::Add, Some(n), _) => (right, n),
        _ => return (expr, 0),
    };
    let (base, number) = split_number(rest);
    (base, number.saturating_add(added))
}

/// True for the bounds of `i..i + 1`, `i - 1..i` and `i..i + word.len()`.
fn is_window(start: &Expr, end: &Expr) -> bool {
    let is_after = |expr: &Expr| match &expr.kind {
        ExprKind::Binary {
            left,
            op: BinaryOp::Add,
            right,
        } => same_value(left, start) || same_value(right, start),
        _ => false,
    };
    is_after(end) || same_value(split_number(start).0, split_number(end).0)
}

/// True when both expressions are written in the same way.
fn same_value(a: &Expr, b: &Expr) -> bool {
    match (&a.kind, &b.kind) {
        (ExprKind::Literal(a), ExprKind::Literal(b)) => a == b,
        (ExprKind::Cast { expr: a, .. }, ExprKind::Cast { expr: b, .. }) => same_value(a, b),
        (
            ExprKind::Binary {
                left: a,
                op: x,
                right: c,
            },
            ExprKind::Binary {
                left: b,
                op: y,
                right: d,
            },
        ) => x == y && same_value(a, b) && same_value(c, d),
        _ => same_place(a, b),
    }
}

/// True when both expressions name the same variable, field or element.
fn same_place(a: &Expr, b: &Expr) -> bool {
    match (&a.kind, &b.kind) {
        (ExprKind::Ident(a), ExprKind::Ident(b)) => a == b,
        (
            ExprKind::Field {
                object: a,
                field: x,
            },
            ExprKind::Field {
                object: b,
                field: y,
            },
        ) => x.name == y.name && same_place(a, b),
        (
            ExprKind::Index {
                object: a,
                index: x,
            },
            ExprKind::Index {
                object: b,
                index: y,
            },
        ) => {
            let same_end = |a: &Option<Box<Expr>>, b: &Option<Box<Expr>>| match (a, b) {
                (Some(a), Some(b)) => same_value(a, b),
                (a, b) => a.is_none() && b.is_none(),
            };
            let same_index = match (&x.kind, &y.kind) {
                (ExprKind::Literal(x), ExprKind::Literal(y)) => x == y,
                (
                    ExprKind::Range { start, end, with_last },
                    ExprKind::Range { start: a, end: b, with_last: last },
                ) => {
                    with_last == last && same_end(start, a) && same_end(end, b)
                }
                _ => same_place(x, y),
            };
            same_index && same_place(a, b)
        }
        _ => false,
    }
}

/// True when running this block always leaves it early. `ends` are the calls to `os.exit` in it.
fn block_exits(block: &Block, ends: &[Span]) -> bool {
    block.stmts.iter().any(|stmt| stmt_exits(stmt, ends))
}

fn stmt_exits(stmt: &Stmt, ends: &[Span]) -> bool {
    match &stmt.kind {
        StmtKind::Return(_) | StmtKind::Fail(_) | StmtKind::Break | StmtKind::Continue => true,
        StmtKind::While { cond, body } => {
            matches!(cond.kind, ExprKind::Literal(Literal::Bool(true))) && !has_break(body)
        }
        StmtKind::Expr { expr, .. } => expr_exits(expr, ends),
        StmtKind::Let { value, .. } | StmtKind::Assign { value, .. } => expr_exits(value, ends),
        _ => false,
    }
}

fn expr_exits(expr: &Expr, ends: &[Span]) -> bool {
    let exits = |block: &Block| block_exits(block, ends);
    match &expr.kind {
        ExprKind::Call { .. } => ends.contains(&expr.span),
        ExprKind::Block(block) => exits(block),
        ExprKind::Ternary {
            then_expr,
            else_expr,
            ..
        } => expr_exits(then_expr, ends) && expr_exits(else_expr, ends),
        ExprKind::If {
            then_branch,
            else_branch: Some(other),
            ..
        } => {
            exits(then_branch)
                && match &**other {
                    ElseBranch::If(nested) => expr_exits(nested, ends),
                    ElseBranch::Block(block) | ElseBranch::Named(_, block) => exits(block),
                }
        }
        ExprKind::When { arms, .. } => !arms.is_empty() && arms.iter().all(|arm| exits(&arm.body)),
        _ => false,
    }
}

/// Whether a `break` in this block, which is the body of a loop, ends that loop. It can be deep in an expression, as in
/// `all.push(next() else { break })`. One in the list of an inner `for` counts too, because that is before the inner loop.
fn has_break(body: &Block) -> bool {
    let mut others: Vec<Span> = Vec::new();
    let mut found = false;
    in_block(body, &mut |node| match node {
        Node::Stmt(stmt) => match &stmt.kind {
            StmtKind::While { body, .. } | StmtKind::For { body, .. } => others.push(body.span),
            StmtKind::Break => found |= !others.iter().any(|other| other.start <= stmt.span.start && stmt.span.end <= other.end),
            _ => {}
        },
        Node::Expr(expr) => {
            if let ExprKind::Closure(closure) = &expr.kind { others.push(closure.body.span) }
        }
    });
    found
}

fn ends_with_value(block: &Block) -> bool {
    matches!(
        block.stmts.last().map(|s| &s.kind),
        Some(StmtKind::Expr { .. })
    )
}

fn is_wildcard(pattern: &Pattern) -> bool {
    matches!(pattern, Pattern::Wildcard(_))
}

fn pattern_label(pattern: &Pattern) -> String {
    match pattern {
        Pattern::Wildcard(_) => "_".to_string(),
        Pattern::Variant { name, .. } => name.name.clone(),
        Pattern::Range { start, end, with_last, .. } => {
            let dots = if *with_last { "..=" } else { ".." };
            format!("{}{dots}{}", pattern_label(start), pattern_label(end))
        }
        Pattern::Literal { neg, lit, .. } => {
            let is_zero = match lit {
                Literal::Int { value, .. } => *value == 0,
                Literal::Float { value, .. } => *value == 0.0,
                _ => false,
            };
            let sign = if *neg && !is_zero { "-" } else { "" };
            match lit {
                Literal::Int { value, .. } => format!("{sign}{value}"),
                Literal::Float { value, .. } => format!("{sign}{value:?}"),
                Literal::Bool(value) => value.to_string(),
                other => format!("{other:?}"),
            }
        }
    }
}

/// The pattern for a variant, like `Rect(w, h)`.
fn arm_text(variant: &Symbol) -> String {
    if variant.params.is_empty() {
        return variant.name.clone();
    }
    let taken: Vec<&String> = variant.params.iter().flat_map(|(name, _)| name).collect();
    let mut letters = ('a'..='z')
        .map(String::from)
        .chain((1..).map(|n| format!("a{n}")))
        .filter(|letter| !taken.contains(&letter));
    let names: Vec<String> = (variant.params.iter())
        .filter_map(|(name, _)| name.clone().or_else(|| letters.next()))
        .collect();
    format!("{}({})", variant.name, names.join(", "))
}

/// Adds empty arms after the last one. `kraken fmt` lines them up afterwards.
fn arms_edit(whole: &Expr, arms: &[WhenArm], texts: &[String]) -> Vec<(Span, String)> {
    let at = arms.last().map_or(whole.span.end - 1, |a| a.span.end);
    let arms: String = texts.iter().map(|t| format!("\n{t} {{}}")).collect();
    vec![(Span::new(at, at), arms)]
}

pub fn list_names(names: &[String], word: &str) -> String {
    let quoted: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
    match quoted.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} {word} {last}", rest.join(", ")),
        _ => quoted.concat(),
    }
}

fn count(n: usize, noun: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{s}")
}

fn to_snake(name: &str) -> String {
    let mut out = String::new();
    let mut before = '_';
    for c in name.chars() {
        if c.is_ascii_uppercase() && before != '_' && !before.is_ascii_uppercase() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
        before = c;
    }
    out
}

fn to_camel(name: &str) -> String {
    name.split('_')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

/// How many letters have to change to turn one name into the other.
pub(crate) fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            let next = (diagonal + cost).min(row[j] + 1).min(row[j + 1] + 1);
            diagonal = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ast::{Node, in_block};
    use crate::checker::tests::programs;
    use crate::token::TokenKind;
    use crate::{checker, ir, lexer, modules, parser};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::thread;

    /// Every variable in a program, with its type here and its type in the compiler. The compiler
    /// writes out each version of a generic function, so those are compared one by one.
    fn compare(src: &str) -> Option<Vec<(String, Ty, String)>> {
        let all = compare_by(src, |_, ours, _, real| (ours.clone(), real.to_string()));
        let all = all?.into_iter();
        Some(all.map(|(name, (ours, real))| (name, ours, real)).collect())
    }

    /// The same for a program that needs the library. What the library itself does isn't compared.
    fn compare_with_library(src: &str) -> Option<Vec<(String, Ty, String)>> {
        let main = Path::new("/nowhere/main.kr");
        compare_project(&modules::load(main, &[(main.to_path_buf(), src.to_string())].into()).ok()?)
    }

    /// The same for the first file of a project.
    fn compare_project(project: &Project) -> Option<Vec<(String, Ty, String)>> {
        let src = &project.files[0].source.src;
        let (program, registry, errors) = project.check_all();
        if project.errors().next().is_some() || !errors.is_empty() {
            return None;
        }
        let analysis = Analysis::of_project(project, &project.files[0].program, |_| true);
        let compared = (&program, &registry, &analysis);
        let all = compare_all(src, compared, |_, ours, _, real| {
            (ours.clone(), real.to_string())
        });
        // The compiler writes the whole path in front: `std/sync::Mutex[Db]`.
        let short = |real: String| real.replace("std/sync::", "sync.");
        Some(
            all.into_iter()
                .map(|(name, (ours, real))| (name, ours, short(real)))
                .collect(),
        )
    }

    /// What `look` finds for each variable, from its type here and its type in the compiler.
    fn compare_by<R>(
        src: &str,
        look: impl Fn(&Analysis, &Ty, &crate::types::TypeRegistry, &crate::types::Type) -> R,
    ) -> Option<Vec<(String, R)>> {
        let program = parser::parse(&lexer::lex(src).ok()?).ok()?;
        let registry = checker::check(&program).ok()?;
        let analysis = Analysis::new(&program);
        Some(compare_all(src, (&program, &registry, &analysis), look))
    }

    fn compare_all<R>(
        src: &str,
        (program, registry, analysis): (&Program, &crate::types::TypeRegistry, &Analysis),
        look: impl Fn(&Analysis, &Ty, &crate::types::TypeRegistry, &crate::types::Type) -> R,
    ) -> Vec<(String, R)> {
        let module = ir::lower(program, registry);
        let mut named = program.clone();
        for item in &mut named.items {
            if let Item::Impl(i) = item {
                crate::names::name_functions(i);
            }
        }
        let mut functions: Vec<&FnDecl> = named.items.iter().flat_map(Item::functions).collect();
        // What a trait gives to a type has its code in the trait.
        let in_traits: Vec<FnDecl> = named.items.iter().flat_map(given_in).collect();
        functions.extend(&in_traits);
        // A closure is a function of its own in the compiler.
        let mut closures: Vec<Span> = Vec::new();
        // The two parts of each `if let`. The variables of the `else` come first in the compiler.
        let mut parts: Vec<(Span, Span)> = Vec::new();
        for f in &functions {
            in_block(&f.body, &mut |node| match node {
                Node::Expr(Expr { kind: ExprKind::Closure(_), span }) => closures.push(*span),
                Node::Expr(Expr { kind: ExprKind::If { cond, then_branch, else_branch: Some(other) }, .. })
                    if matches!(cond.kind, ExprKind::Let { .. }) =>
                {
                    let other = match &**other {
                        ElseBranch::Block(block) | ElseBranch::Named(_, block) => block.span,
                        ElseBranch::If(nested) => nested.span,
                    };
                    parts.push((Span::new(cond.span.start, then_branch.span.end), other));
                }
                _ => {}
            });
        }
        // The compiler has no name for a pointer into a map. `loop_variables_match_the_compiler` looks
        // at those.
        let in_maps = names_in_map_loops(src);
        let is_nameless = |s: &Symbol, ty: &Ty| {
            in_maps.contains(&s.span) && matches!(ty, Ty::Ref { .. }) && *ty != Ty::view()
        };
        let mut out = Vec::new();
        // The closures of each function in the compiler, such as `closure 2 in main`, by the name of that function. Those that
        // only call another function have no code here.
        let mut lowered_in: HashMap<&str, Vec<(usize, &ir::IrFunction)>> = HashMap::new();
        for lowered in &module.functions {
            if let Some((number, around)) = lowered
                .name
                .strip_prefix("closure ")
                .and_then(|rest| rest.split_once(" in "))
                && let Ok(number) = number.parse()
            {
                lowered_in
                    .entry(around)
                    .or_default()
                    .push((number, lowered));
            }
        }
        lowered_in
            .values_mut()
            .for_each(|all| all.sort_by_key(|(number, _)| *number));
        // A closure that uses nothing from outside is lowered like any other function. It has no name in the program, and
        // neither has `start of task 1 in main`.
        let has_words = |name: &str| {
            name.split('[')
                .next()
                .is_some_and(|name| name.contains(' '))
        };
        let has_name = |f: &&ir::IrFunction| f.closure.is_none() && !has_words(&f.name);
        for lowered in module.functions.iter().filter(has_name) {
            let (name, args) = split_name(&lowered.name);
            let full_name = |f: &&&FnDecl| match &f.owner {
                Some(owner) if owner == SELF => name.ends_with(&format!(".{}", f.name.name)),
                Some(owner) => format!("{owner}.{}", f.name.name) == name,
                None => f.name.name == name,
            };
            let f = functions.iter().find(full_name);
            // What comes from the library has its path in the name, and isn't in `src`.
            assert!(
                f.is_some() || lowered.name.contains("::"),
                "{}",
                lowered.name
            );
            let Some(f) = f.filter(|f| f.span.end <= src.len()) else {
                continue;
            };
            let params = type_params_around(analysis, f, f.owner.clone());
            let mut names: Vec<String> = params.map(|p| p.name.clone()).collect();
            let mut args = args;
            if f.owner.as_deref() == Some(SELF) {
                // `Self` is one of its type parameters, and the brackets of `Pair[int]` belong to the type.
                names.retain(|name| name != SELF);
                let own = lowered.name.rsplit("::").next().unwrap_or(&lowered.name);
                let own = split_name(own.split_once('.').map_or(own, |(_, own)| own)).1;
                let count = args.len() + names.len() - own.len();
                args = with_nothing(args, count);
                let of_type = args.len() - names.len();
                let owner = name.split('.').next().unwrap_or_default().to_string();
                let of_type: Vec<Ty> = args.drain(..of_type).collect();
                names.push(SELF.to_string());
                args.push(match of_type.is_empty() {
                    true => Ty::named(&owner),
                    false => Ty::Generic(owner, of_type),
                });
            }
            let args = with_nothing(args, names.len());
            let types: Types = names.into_iter().zip(args).collect();
            // The function, and then the closures in it.
            let mut left = vec![(f.span, lowered)];
            while let Some((span, lowered)) = left.pop() {
                let is_in =
                    |inner: Span, outer: Span| outer.start <= inner.start && inner.end <= outer.end;
                let inside: Vec<Span> = closures
                    .iter()
                    .copied()
                    .filter(|&c| c != span && is_in(c, span))
                    .collect();
                let is_direct =
                    |c: &Span| !inside.iter().any(|other| other != c && is_in(*c, *other));
                let mut direct: Vec<Span> = inside.iter().copied().filter(is_direct).collect();
                direct.sort_by_key(|c| c.start);
                let lowered_here = lowered_in.get(&lowered.name[..]).map_or(&[][..], |all| all);
                // Some have no function of their own, such as the ones for `filter` and `map`.
                if lowered_here.len() == direct.len() {
                    left.extend(
                        direct
                            .into_iter()
                            .zip(lowered_here.iter().map(|(_, lowered)| *lowered)),
                    );
                }
                let is_own =
                    |s: &&Symbol| is_in(s.span, span) && !inside.iter().any(|c| is_in(s.span, *c));
                let mut own: Vec<(usize, &Symbol)> = analysis.symbols.iter().filter(is_own).enumerate().collect();
                let parts: Vec<_> = parts.iter().filter(|(then, _)| is_in(*then, span)).collect();
                own.sort_by(|(i, a), (j, b)| {
                    let is_later = |a: &Symbol, b: &Symbol| {
                        parts.iter().any(|(then, other)| is_in(a.span, *then) && is_in(b.span, *other))
                    };
                    is_later(a, b).cmp(&is_later(b, a)).then(i.cmp(j))
                });
                let own: Vec<&Symbol> = own.into_iter().map(|(_, symbol)| symbol).collect();
                let mut seen: HashMap<&str, usize> = HashMap::new();
                for s in &own {
                    if !s.kind.is_local() || s.name.starts_with('_') {
                        continue;
                    }
                    let ty = s.ty.fill(&types);
                    if is_nameless(s, &ty) {
                        continue;
                    }
                    // After `let parts = text.split(",")`, there is no variable in the compiler if only one loop uses it.
                    let variables = own
                        .iter()
                        .filter(|other| other.name == s.name && other.kind.is_local())
                        .count();
                    let is_left_out =
                        variables > lowered.locals.iter().filter(|l| l.name == s.name).count();
                    if is_left_out && matches!(&ty, Ty::List(item) if **item == Ty::view()) {
                        continue;
                    }
                    let nth = seen.entry(&s.name).or_default();
                    let real = lowered.locals.iter().filter(|l| l.name == s.name).nth(*nth);
                    *nth += 1;
                    if let Some(real) = real {
                        // `x.tags` has another type in each version if `x` is a `T`.
                        if ty.is_known() || types.is_empty() {
                            let found = look(analysis, &ty, registry, &real.ty);
                            out.push((s.name.clone(), found));
                        }
                    }
                }
            }
        }
        out
    }

    /// Adds what the name of a version leaves out until there are `count`: errors at the end that are nothing. See
    /// `name_of_version` in the checker.
    fn with_nothing(mut types: Vec<Ty>, count: usize) -> Vec<Ty> {
        types.resize(types.len().max(count), Ty::Void);
        types
    }

    /// The functions with a body in a trait, called as every type has them, with `Self` in front.
    fn given_in(item: &Item) -> Vec<FnDecl> {
        let Item::Trait(t) = item else {
            return Vec::new();
        };
        let with_body = t.functions.iter().filter(|f| f.has_body());
        let named = with_body.map(|f| {
            let mut f = f.clone();
            f.name.name = crate::names::name_in_trait(&t.name.name, &f.name.name);
            f.owner = Some(SELF.to_string());
            f
        });
        named.collect()
    }

    /// The type parameters of a function, and those of the type or the `impl` around it.
    fn type_params_around<'a>(
        analysis: &'a Analysis,
        f: &'a FnDecl,
        owner: Option<String>,
    ) -> impl Iterator<Item = &'a Symbol> {
        analysis.symbols.iter().filter(move |s| {
            let is_owner = |p: SymbolId| owner.as_ref() == Some(&analysis.symbols[p].name);
            let is_around = s.visible.start <= f.span.start && f.span.end <= s.visible.end;
            let owns = s.parent.is_some_and(is_owner) && is_around;
            s.kind == Kind::TypeParam && (s.visible == f.span || owns)
        })
    }

    /// Every call to generic code in a program, with its types here and in the compiler, as in
    /// `Box[&str]`. The compiler puts the full name in the program it writes out.
    fn compare_calls(src: &str) -> Option<Vec<(usize, String, String)>> {
        let tokens = lexer::lex(src).ok()?;
        let program = parser::parse(&tokens).ok()?;
        let registry = checker::check(&program).ok()?;
        let analysis = Analysis::new(&program);
        let mut out = Vec::new();
        let expanded = registry.expanded.as_ref();
        for f in expanded
            .into_iter()
            .flat_map(|p| &p.items)
            .flat_map(Item::functions)
        {
            // The types of the function around the call.
            let own = split_name(&f.key());
            let owner = f.owner.as_ref().map(|o| split_name(o).0);
            let around: Vec<String> = type_params_around(&analysis, f, owner)
                .map(|p| p.name.clone())
                .collect();
            let own = with_nothing(own.1, around.len());
            let mut around: Types = around.into_iter().zip(own).collect();
            let is_generic = !around.is_empty();
            // In a trait, the editor shows `Self` for the type of the `impl`.
            if let Some(owner) = &f.owner {
                around.insert("Self".to_string(), read(owner));
            }
            // Names are easiest to find in the debug text: `"first[i64]"`, then where it starts.
            let text = format!("{:?}", f.body);
            for part in text.split('"').collect::<Vec<_>>().windows(2) {
                if !part[0].ends_with(']') || !part[0].starts_with(char::is_alphabetic) {
                    continue;
                }
                // A text in the program can end like that as well: `"a-c]"`.
                if part[0].matches('[').count() != part[0].matches(']').count() {
                    continue;
                }
                let (name, types) = split_name(part[0]);
                let start = part[1].split("start: ").nth(1);
                let digits = start.and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next());
                let Some(mut start) = digits.and_then(|d| d.parse::<usize>().ok()) else {
                    continue;
                };
                if types.is_empty() || !src[start..].starts_with(&name) {
                    continue;
                }
                let used = |s: &&Symbol| s.uses.iter().any(|u| u.start == start);
                let Some(symbol) = analysis.symbols.iter().find(used) else {
                    // A method of a `T`, so each version calls something else.
                    assert!(is_generic, "{name} at {start}");
                    continue;
                };
                if !analysis.filled.contains_key(&start) {
                    // `Tree[int].Leaf(1)`: the types are kept with `Leaf`.
                    let mut depth = 0;
                    let mut after = tokens.iter().skip_while(|t| t.span.start <= start);
                    let dot = after.find(|t| {
                        depth += i32::from(t.kind == TokenKind::LBracket);
                        depth -= i32::from(t.kind == TokenKind::RBracket);
                        depth == 0 && t.kind != TokenKind::RBracket
                    });
                    if dot.is_none_or(|t| t.kind != TokenKind::Dot) {
                        continue;
                    }
                    start = after.next()?.span.start;
                }
                let filled = analysis.filled.get(&start).cloned().unwrap_or_default();
                let found = symbol.type_params.iter().map(|p| {
                    let ty = filled.get(p).cloned().unwrap_or(Ty::Unknown);
                    in_compiler(&ty.fill(&around))
                });
                let found: Vec<String> = found.collect();
                let types = with_nothing(types, found.len());
                let real: Vec<String> = types.iter().map(Ty::to_string).collect();
                out.push((start, found.join(", "), real.join(", ")));
            }
        }
        Some(out)
    }

    /// The type as the compiler writes it: `int` is `i64` there.
    fn in_compiler(ty: &Ty) -> String {
        let names = [("int", "i64"), ("float", "f64")];
        let names = names.map(|(ours, theirs)| (ours.to_string(), Ty::named(theirs)));
        ty.settled().fill(&names.into()).to_string()
    }

    /// True if two lists of types are the same. The compiler gives the parameters in a function type
    /// names of its own, so then the texts can be different.
    fn is_same(ours: &str, real: &str) -> bool {
        let read = |types: &str| read(&format!("fn({types})"));
        ours == real || (real.contains("fn(") && read(ours) == read(real)) || is_same_but_lengths(ours, real)
    }

    /// The same for arrays, where the compiler works out `SIZE * 2`, and the editor shows it.
    fn is_same_but_lengths(ours: &str, real: &str) -> bool {
        let split = |types: &str| {
            let (mut rest, mut lengths, mut open) = (String::new(), Vec::new(), None);
            for c in types.chars() {
                match (&mut open, c) {
                    (Some(0), ']') => open = None,
                    (Some(depth), '[') => *depth += 1,
                    (Some(depth), ']') => *depth -= 1,
                    _ => {}
                }
                match open {
                    Some(_) => lengths.last_mut().map_or((), |len: &mut String| len.push(c)),
                    None => rest.push(c),
                }
                if open.is_none() && c == ';' {
                    open = Some(0);
                    lengths.push(String::new());
                }
            }
            (rest, lengths)
        };
        let (ours, real) = (split(ours), split(real));
        let fits = |(ours, real): (&String, &String)| ours == real || ours.trim().parse::<usize>().is_err();
        ours.0 == real.0 && ours.1.len() == real.1.len() && ours.1.iter().zip(&real.1).all(fits)
    }

    fn parsed(src: &str) -> Program {
        let tokens = lexer::lex(src).expect("lexes");
        parser::parse(&tokens).unwrap_or_else(|e| panic!("{e:?}\n{src}"))
    }

    /// The names of each `for` loop, and where its body starts.
    fn loops_in(src: &str) -> Vec<(Vec<Span>, usize)> {
        let tokens = lexer::lex(src).expect("lexes");
        let analysis = Analysis::new(&parser::parse(&tokens).expect("parses"));
        // `impl Shape for Circle {` isn't a loop.
        let is_loop = |i: &usize| {
            tokens[*i].kind == TokenKind::For
                && matches!(tokens[i + 2].kind, TokenKind::In | TokenKind::Comma)
        };
        let starts = (0..tokens.len()).filter(is_loop);
        let names = starts.map(|i| match tokens[i + 2].kind {
            TokenKind::Comma => vec![tokens[i + 1].span, tokens[i + 3].span],
            _ => vec![tokens[i + 1].span],
        });
        let body = |names: Vec<Span>| {
            let mut symbols = analysis.symbols.iter();
            let first = symbols.find(|s| s.span == names[0]).expect("a variable");
            (names, first.visible.start + 1)
        };
        names.map(body).collect()
    }

    /// The compiler has a declaration for almost every method of text. The ones here are the same.
    #[test]
    fn text_methods_match_the_compiler() {
        use crate::types::TextOp;
        let mut found = 0;
        for m in METHODS.iter().chain([&FROM_OWN_BYTES]) {
            let op = match m.on {
                On::Text => TextOp::method(m.name),
                On::CharType => TextOp::of_type("char"),
                On::Bytes if NumberOp::method(m.name).is_none() => TextOp::of_bytes(m.name),
                On::StrType if m.signature == FROM_OWN_BYTES.signature => Some(TextOp::TakeUtf8),
                On::StrType => TextOp::of_type("str"),
                _ => continue,
            };
            let Some(op) = op else {
                // The checker handles these by itself.
                let own = ["len", "is_empty", "trim", "lines", "slice", "byte", "reserve"];
                assert!(own.contains(&m.name), "{}", m.name);
                continue;
            };
            let sig = if m.on == On::Bytes { op.sig_of_bytes() } else { op.sig() };
            let params = sig.params.iter().filter(|p| p.0 != "self");
            let params: Vec<String> = params.map(|p| format!("{}: {}", p.0, p.1)).collect();
            let result = sig.result().to_string();
            let result = result.replace("i64", "int").replace("f64", "float");
            let end = match &result[..] {
                "void" => String::new(),
                result => format!(" -> {result}"),
            };
            let real = format!("{}({}){end}", m.name, params.join(", "));
            assert_eq!(m.signature, real);
            assert_eq!(m.changes, op.changes(), "{}", m.name);
            found += 1;
        }
        assert_eq!(found, 24);
    }

    /// The new methods of lists and maps, and `replace`, have the same names and types in the compiler.
    #[test]
    fn list_methods_match_the_compiler() {
        use crate::types::{FnSig, ListOp, Type};
        let item = || Type::Struct("T".to_string());
        let mut found = 0;
        for m in METHODS.iter().filter(|m| m.on == On::List) {
            let Some(op) = ListOp::method(m.name) else {
                // The checker handles these by itself.
                let own = [
                    "len", "is_empty", "contains", "index_of", "push", "pop", "get", "first", "last", "slice",
                    "swap", "reserve", "retain",
                ];
                assert!(own.contains(&m.name), "{}", m.name);
                continue;
            };
            let params = op.params(&item()).into_iter();
            let params = params.map(|(name, ty)| match ty {
                Some(ty) => format!("{name}: {ty}"),
                None => format!("{name}: usize"),
            });
            let params = params.collect::<Vec<_>>().join(", ");
            let result = if m.name == "remove" { " -> T?" } else { "" };
            assert_eq!(m.signature, format!("{}({params}){result}", m.name));
            assert!(m.changes, "{}", m.name);
            found += 1;
        }
        assert_eq!(found, 8);
        let written = |name: &str, sig: FnSig| {
            let params = sig.params.iter().filter(|p| p.0 != "self");
            let params: Vec<String> = params.map(|p| format!("{}: {}", p.0, p.1)).collect();
            format!("{name}({}) -> {}", params.join(", "), sig.return_type)
        };
        let replace = BUILTIN_FUNCTIONS.iter().find(|b| b.0 == "replace").unwrap();
        assert_eq!(replace.1, written("replace", FnSig::replace(item())));
        let same_place = BUILTIN_FUNCTIONS.iter().find(|b| b.0 == "same_place").unwrap();
        assert_eq!(same_place.1, written("same_place", FnSig::same_place(item())));
        let key = Type::Struct("K".to_string());
        let next = METHODS.iter().find(|m| m.name == "next_key").unwrap();
        assert_eq!(
            next.signature,
            written("next_key", FnSig::next_key(key.clone(), item()))
        );
        assert!(!next.changes);
        let value = Type::Struct("V".to_string());
        let inserts = METHODS.iter().find(|m| m.name == "get_or_insert").unwrap();
        let sig = FnSig::get_or_insert(key, value, [false; 2]);
        assert_eq!(inserts.signature, written("get_or_insert", sig));
        assert!(inserts.changes);
        let on_bytes = METHODS.iter().filter(|m| m.on == On::Bytes);
        let numbers: Vec<_> = on_bytes.filter_map(|m| Some((m, NumberOp::method(m.name)?))).collect();
        assert_eq!(numbers.len(), 12);
        for (m, op) in numbers {
            let number = op.number.as_str();
            let rest = if op.writes { format!(", number: {number})") } else { format!(") -> {number}") };
            assert_eq!(m.signature, format!("{}(at: usize{rest}", op.name()));
            assert_eq!(m.changes, op.writes);
        }
    }

    /// The names of every loop over a map.
    fn names_in_map_loops(src: &str) -> Vec<Span> {
        let tokens = lexer::lex(src).expect("lexes");
        let analysis = Analysis::new(&parsed(src));
        let is_map = |(names, body): &(Vec<Span>, usize)| {
            let last = names.last().expect("a loop has a name");
            // What comes after the `in`, up to the `{`.
            let mut inside = tokens.iter().filter(|t| last.end <= t.span.start && t.span.end < *body).skip(1);
            let first = inside.next().expect("a loop goes over something").span;
            let goes_over = inside.last().map_or(first, |last| first.merge(last.span));
            let mut ty = analysis.values.iter().rfind(|(span, _)| *span == goes_over).map_or(Ty::Unknown, |(_, ty)| ty.clone());
            while let Ty::Ref { inner, .. } = &ty {
                ty = (**inner).clone();
            }
            matches!(ty, Ty::Map(..))
        };
        loops_in(src).into_iter().filter(is_map).flat_map(|(names, _)| names).collect()
    }

    /// Two variables with one name. The compiler has no name for the first one, unless it is a view.
    #[test]
    fn names_that_are_used_twice() {
        const SRC: &str = "struct Bag[T] {\n    all: [T: bool]\n\n    fn iter(&self) -> &[T: bool] { return &self.all }\n}\n\nfn show[T](bag: &Bag[T], names: &[str]) {\n    for x in bag.iter() { print(x) }\n    for x in names { print(x) }\n    for x in 0..2 { print(x) }\n}\n\nfn main() {\n    show(&Bag(all: [1: true]), &[])\n    show(&Bag(all: [str(\"a\"): true]), &[])\n}\n";
        let maps = names_in_map_loops(SRC);
        assert_eq!(maps.len(), 1, "{maps:?}");
        assert!(SRC[maps[0].start..].starts_with("x in bag.iter()"));
        let vars = compare(SRC).expect("it compiles");
        let types = vars.iter().filter(|(name, ..)| name == "x");
        let types: Vec<(String, &str)> = types
            .map(|(_, ty, real)| (in_compiler(ty), &real[..]))
            .collect();
        let want = ["&str", "i64", "&str", "&str", "i64"];
        assert_eq!(types.len(), want.len(), "{types:?}");
        for ((ours, real), want) in types.iter().zip(want) {
            assert!(is_same(ours, real) && *real == want, "{types:?}");
        }
    }

    /// Asks the compiler for the type of every variable of a loop, by using it where nothing fits.
    #[test]
    fn loop_variables_match_the_compiler() {
        const MORE: &str = "struct Id { n: int }\nenum Kind { A, B }\nstruct Each[T] {\n    all: &[T]\n    i: usize\n    fn next(&mut self) -> &T? from self.all { return none }\n}\nstruct Own[T] {\n    all: [T]\n    fn next(&mut self) -> T? { return self.all.pop() }\n}\nstruct Pairs[K, V] {\n    all: [K: V]\n    fn next(&mut self) -> Own[V]? { return none }\n}\nfn all[T](xs: &[T], own: Own[T], each: &mut Each[T]) {\n    for x in xs {}\n    for x in own {}\n    for x in each {}\n}\nfn main() {\n    let mut ids: [int: Id] = [:]\n    let mut kinds: [&str: [str]] = [:]\n    let mut nested: [str: [int: bool]] = [:]\n    for k, v in &ids {}\n    for k, v in &mut ids {}\n    for k in &ids {}\n    for k, v in &kinds {}\n    for k, v in &mut kinds { for x in v {} }\n    for k, v in &mut nested { for a, b in v {} for c in k {} }\n    for k, v in &nested { for a, b in v {} }\n    for c in \"abc\" {}\n    let s = str(\"abc\")\n    for c in &s {}\n    for c in s.trim() {}\n    for x in Own(all: [1]) {}\n    for x in Own[str](all: []) { for c in &x {} }\n    let p = Pairs[str, int](all: [:])\n    for own in p { for x in own {} }\n    let xs = [Id(n: 1)]\n    let mut each = Each(all: &xs, i: 0)\n    for x in &mut each {}\n    for x in each {}\n    for k, v in ids {}\n    all(&[1], Own(all: [1]), &mut Each(all: &[1], i: 0))\n}\n";
        let files = [
            include_str!("../tests/programs/loops_run.txt"),
            include_str!("../tests/programs/struct_keys_run.txt"),
            include_str!("../tests/programs/pointer_equality_run.txt"),
            include_str!("../tests/programs/numbers_read_run.txt"),
            include_str!("../tests/programs/defaults_run.txt"),
            include_str!("../tests/programs/equality_run.txt"),
            include_str!("../tests/programs/taken_run.txt"),
            include_str!("../tests/programs/moved_run.txt"),
            include_str!("../tests/programs/lists_run.txt"),
            include_str!("../tests/programs/bytes_run.txt"),
            include_str!("../tests/programs/slices_run.txt"),
            include_str!("../tests/programs/text_run.txt"),
            include_str!("../tests/programs/quoted_run.txt"),
            include_str!("../tests/programs/patterns_run.txt"),
            include_str!("../tests/programs/if_let_run.txt"),
            include_str!("../tests/programs/lengths_run.txt"),
            include_str!("../tests/programs/traits_run.txt"),
            include_str!("../tests/programs/limits_run.txt"),
            include_str!("../tests/programs/self_run.txt"),
            include_str!("../tests/programs/optional_run.txt"),
            include_str!("../tests/programs/else_run.txt"),
            include_str!("../tests/programs/letters_run.txt"),
            include_str!("../tests/programs/ranges_run.txt"),
            include_str!("../tests/programs/bytes_text_run.txt"),
            include_str!("../tests/programs/fields_run.txt"),
            include_str!("../tests/programs/values_run.txt"),
            include_str!("../tests/programs/generics_run.txt"),
            include_str!("../tests/programs/methods_run.txt"),
            include_str!("../tests/programs/closing_run.txt"),
        ];
        let all = files.into_iter().flat_map(programs);
        let mut all: Vec<(String, String)> = all.map(|p| (p.0.to_string(), p.1)).collect();
        all.push(("more".to_string(), MORE.to_string()));
        all.extend(library());
        let (mut checked, mut open, mut uncalled) = (0, 0, 0);
        for (name, src) in &all {
            let analysis = Analysis::new(&parsed(src));
            // One wrong line for every variable, so the compiler says all their types at once.
            let mut lines: Vec<(usize, &Symbol)> = Vec::new();
            for (names, body) in loops_in(src) {
                for span in names {
                    let mut symbols = analysis.symbols.iter();
                    let s = symbols.find(|s| s.span == span).expect("a variable");
                    if s.name != "_" && s.ty == Ty::Unknown {
                        open += 1;
                    } else if s.name != "_" {
                        lines.push((body, s));
                    }
                }
            }
            lines.sort_by_key(|(body, _)| *body);
            let (mut wrong, mut copied, mut places) = (String::new(), 0, Vec::new());
            for (body, s) in lines {
                wrong.push_str(&src[copied..body]);
                copied = body;
                let start = wrong.len();
                wrong.push_str(&format!(" let _q: fn(fn()) = {}\n", s.name));
                places.push((start..wrong.len(), s));
            }
            wrong.push_str(&src[copied..]);
            let found = checker::check_with_recovery(&parsed(&wrong)).1;
            let params = analysis.symbols.iter();
            let params = params.filter(|s| s.kind == Kind::TypeParam);
            let params: Vec<String> = params.map(|p| p.name.clone()).collect();
            for (place, s) in places {
                let mut here = found.iter().filter(|d| place.contains(&d.span.start));
                let real = here.find_map(|d| {
                    let real = d.message.split("expected `fn(fn())`, found `").nth(1)?;
                    real.strip_suffix('`')
                });
                let Some(real) = real else {
                    // A generic function that nothing calls is only checked for what is always wrong.
                    let text = s.ty.to_string();
                    let mut words = text.split(|c: char| !c.is_alphanumeric());
                    let is_generic = words.any(|w| params.iter().any(|p| p == w));
                    assert!(is_generic, "no type for {} in {name}: {found:?}", s.name);
                    uncalled += 1;
                    continue;
                };
                // In generic code, the compiler says what `T` is in one version of it.
                let mut types = Types::new();
                s.ty.fit(&read(real), &params, &mut types);
                let ours = in_compiler(&s.ty.fill(&types));
                assert!(
                    is_same(&ours, real),
                    "{} in {name}: {ours} and {real}",
                    s.name
                );
                checked += 1;
            }
        }
        // Loops over a `T` or one of its fields. That can be anything.
        assert!(checked > 200 && open == 2, "{checked} and {open}");
        assert!(uncalled < checked / 2, "{uncalled} and {checked}");
    }

    /// The compiler and `block_exits` have to agree on which blocks never get to their end.
    #[test]
    fn endless_loops_match_the_compiler() {
        /// Up to three statements, with others inside.
        fn block(next: &mut dyn FnMut(usize) -> usize, depth: usize, in_loop: bool) -> String {
            let mut out = String::from("{\n");
            for _ in 0..next(3) + usize::from(depth == 3) {
                let simple = [
                    "print(1)",
                    "return 1",
                    "let _a = 1",
                    "if c { return 1 }",
                    "break",
                    "continue",
                ];
                let kind = next(if depth == 0 { 6 } else { 14 });
                let text = match kind {
                    4 | 5 if !in_loop => "print(2)".to_string(),
                    0..6 => simple[kind].to_string(),
                    6..9 => format!("while true {}", block(next, depth - 1, true)),
                    9 => format!("while c {}", block(next, depth - 1, true)),
                    10 => format!("for _ in 0..3 {}", block(next, depth - 1, true)),
                    11 => {
                        let (a, b) = (
                            block(next, depth - 1, in_loop),
                            block(next, depth - 1, in_loop),
                        );
                        format!("if c {a} else {b}")
                    }
                    12 => format!("for _, _ in m {}", block(next, depth - 1, true)),
                    _ => {
                        let (a, b) = (
                            block(next, depth - 1, in_loop),
                            block(next, depth - 1, in_loop),
                        );
                        format!("when o {{ A {a}\n B {b}\n }}")
                    }
                };
                out.push_str(&text);
                out.push('\n');
            }
            out + "}"
        }
        let mut seed = 7_u64;
        let mut next = |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        let (mut ends, mut never, mut wrong) = (0, 0, Vec::new());
        for _ in 0..4000 {
            let body = block(&mut next, 3, false);
            let src = format!(
                "enum O {{ A, B }}\nfn f(c: bool, o: O, m: &[int: int]) -> int {body}\nfn main() {{}}\n"
            );
            let program = parsed(&src);
            let found = checker::check_with_recovery(&program).1;
            let is_missing = |d: &&crate::span::Diagnostic| d.code == Some("missing-return");
            let real = !found.iter().any(|d| is_missing(&d));
            let functions = program.items.iter().flat_map(Item::functions);
            let f = functions
                .into_iter()
                .find(|f| f.name.name == "f")
                .expect("f");
            *(if real { &mut never } else { &mut ends }) += 1;
            if block_exits(&f.body, &[]) != real {
                wrong.push(format!("{real}:\n{body}"));
            }
        }
        wrong.sort_by_key(String::len);
        assert!(
            wrong.is_empty(),
            "{} wrong, such as {}",
            wrong.len(),
            wrong[0]
        );
        assert!(ends > 500 && never > 500, "{ends} and {never}");
    }

    /// `os.exit` ends the program, so it counts like a `return`.
    #[test]
    fn code_after_exit_never_runs() {
        let main = Path::new("/nowhere/main.kr");
        let start = "import \"std/os\"\nimport { exit as stop } from \"std/os\"\n\nfn unused() { stop(1) }\nfn exit(n: int) { print(n) }\n\n\
                     struct P { x: int }\nfn p(n: int) -> int? { return n }\nfn some(n: int) -> [int] { return [n] }\nfn run(f: fn()) { f() }\n\n";
        for (body, never_runs) in [
            ("os.exit(1)", ""),
            ("stop(1)", ""),
            ("os.exit(1)\nprint(2)", "print(2)"),
            ("stop(1)\nprint(2)\nprint(3)", "print(2)\nprint(3)"),
            (
                "if c { os.exit(1) } else { return 1 }\nprint(2)",
                "print(2)",
            ),
            (
                "when n { 1 { os.exit(1) } _ { return 2 } }\nprint(2)",
                "print(2)",
            ),
            ("while true { os.exit(1) }\nprint(2)", "print(2)"),
            ("let _a = os.exit(1)\nprint(2)", "print(2)"),
            ("let _a = { return 1 }\nprint(2)", "print(2)"),
            ("m = os.exit(1)\nprint(2)", "print(2)"),
            ("c ? os.exit(1) : (os.exit(2))\nprint(2)", "print(2)"),
            ("return c ? n : os.exit(1)", ""),
            // The rest can still run.
            ("if c { os.exit(1) }\nprint(2)", ""),
            ("while c { os.exit(1) }\nprint(2)", ""),
            ("c ? os.exit(1) : print(3)\nprint(2)", ""),
            ("let a = o else { os.exit(1) }\nprint(a)", ""),
            ("let a = o else os.exit(1)\nprint(a)", ""),
            ("let a = c ? 5 : os.exit(1)\nprint(a)", ""),
            (
                "if let a = o { return a } else { return 1 }\nprint(2)",
                "print(2)",
            ),
            ("if let a = o { return a }\nprint(2)", ""),
            // A `break` in front of the block.
            (
                "while true { if let a = (o else { break }); a == 3 { m = 2 } }\nreturn m",
                "",
            ),
            // A `break` can be in every kind of statement and expression.
            ("while true { break }\nprint(2)", ""),
            ("while true { let _a = o else { break } }\nprint(2)", ""),
            ("while true { m = o else { break } }\nprint(2)", ""),
            ("while true { xs[o else { break }] = 1 }\nprint(2)", ""),
            ("while true { xs[0] = o else { break } }\nprint(2)", ""),
            ("while true { return o else { break } }\nprint(2)", ""),
            ("while true { for i in 0..(o else { break }) { print(i) } }\nprint(2)", ""),
            ("while true { for i in some(o else { break }) { print(i) } }\nprint(2)", ""),
            ("while true { print(f\"{o else { break }}\") }\nprint(2)", ""),
            ("while true { print([1, o else { break }]) }\nprint(2)", ""),
            ("while true { print([o else { break }; 3]) }\nprint(2)", ""),
            ("while true { print([1: o else { break }]) }\nprint(2)", ""),
            ("while true { print([(o else { break }): 1]) }\nprint(2)", ""),
            ("while true { print(-(o else { break })) }\nprint(2)", ""),
            ("while true { print(1 + (o else { break })) }\nprint(2)", ""),
            ("while true { print((o else { break }) + 1) }\nprint(2)", ""),
            ("while true { print((o else { break }) as u8) }\nprint(2)", ""),
            ("while true { print(xs[(o else { break })..]) }\nprint(2)", ""),
            ("while true { print(xs[..(o else { break })]) }\nprint(2)", ""),
            ("while true { print(xs[o else { break }]) }\nprint(2)", ""),
            ("while true { print((o else { break }) == 1 ? 2 : 3) }\nprint(2)", ""),
            ("while true { print(c ? (o else { break }) : 3) }\nprint(2)", ""),
            ("while true { print(c ? 3 : (o else { break })) }\nprint(2)", ""),
            ("while true { if (o else { break }) == 1 { print(3) } }\nprint(2)", ""),
            ("while true { if c { break } }\nprint(2)", ""),
            ("while true { if c { print(3) } else { break } }\nprint(2)", ""),
            ("while true { if c { print(3) } else if n == 1 { break } }\nprint(2)", ""),
            ("while true { if let a = p(o else { break }) { print(a) } }\nprint(2)", ""),
            ("while true { when o else { break } { 1 { print(3) } _ {} } }\nprint(2)", ""),
            ("while true { when n { 1 { break } _ {} } }\nprint(2)", ""),
            ("while true { xs.push(o else { break }) }\nprint(2)", ""),
            ("while true { print(some(o else { break })[0]) }\nprint(2)", ""),
            ("while true { print(some(o else { break }).len()) }\nprint(2)", ""),
            ("while true { print(P(x: o else { break }).x) }\nprint(2)", ""),
            ("while true { print(p(o else { break }) else 3) }\nprint(2)", ""),
            ("while true { print(o else (o else { break })) }\nprint(2)", ""),
            ("while true { print(p(o else { break }) else { return 3 }) }\nprint(2)", ""),
            ("while true { let _a = { print(3)\n(o else { break }) } }\nprint(2)", ""),
            // One that ends another loop.
            ("while true { while c { break } }\nprint(2)", "print(2)"),
            ("while true { for i in xs { if i == 1 { break } } }\nprint(2)", "print(2)"),
            ("while true { for i in xs { print(o else { break }, i) } }\nprint(2)", "print(2)"),
            ("while true { run(|| { while true { break } }) }\nprint(2)", "print(2)"),
            ("while true { while c { break }\nif c { break } }\nprint(2)", ""),
            ("let stop = 2\nprint(stop)", ""),
            ("os.eprint(\"a\")\nprint(2)", ""),
            // Another function with the same name.
            ("exit(1)\nprint(2)", ""),
        ] {
            let src = format!(
                "{start}fn f(n: int, o: int?, c: bool) -> int {{\nlet mut m = 1\nlet mut xs = [1, 2]\n{body}\n}}\n\nfn main() {{ unused(); print(f(1, none, true)) }}\n"
            );
            let mut unsaved = modules::Unsaved::new();
            unsaved.insert(main.to_path_buf(), src.clone());
            let project = modules::load(main, &unsaved).expect("loads");
            let errors = project.check().2;
            let only = |d: &crate::span::Diagnostic| d.code == Some("missing-return");
            assert!(errors.iter().all(only), "{body}: {errors:?}");
            let analysis = Analysis::of_project(&project, &project.files[0].program, |_| true);
            let find = |rule: &str| {
                let lint = analysis.lints.iter().find(|l| l.rule == rule);
                lint.map_or("", |l| &src[l.span.start..l.span.end])
            };
            assert_eq!(find("unreachable-code"), never_runs, "{body}");
            assert_eq!(
                find("missing-return").is_empty(),
                errors.is_empty(),
                "{body}"
            );
            assert_eq!(find("else-without-value"), "", "{body}");
        }
    }

    /// Many programs without a mistake, with their names.
    fn programs_that_compile() -> Vec<(String, String)> {
        let files = [
            include_str!("../tests/programs/methods_run.txt"),
            include_str!("../tests/programs/values_run.txt"),
            include_str!("../tests/programs/generics_run.txt"),
            include_str!("../tests/programs/functions_run.txt"),
            include_str!("../tests/programs/closures_run.txt"),
            include_str!("../tests/programs/stored_closures_run.txt"),
            include_str!("../tests/programs/closure_errors_run.txt"),
            include_str!("../tests/programs/list_functions_run.txt"),
            include_str!("../tests/programs/closing_run.txt"),
            include_str!("../tests/programs/loops_run.txt"),
            include_str!("../tests/programs/struct_keys_run.txt"),
            include_str!("../tests/programs/pointer_equality_run.txt"),
            include_str!("../tests/programs/numbers_read_run.txt"),
            include_str!("../tests/programs/defaults_run.txt"),
            include_str!("../tests/programs/equality_run.txt"),
            include_str!("../tests/programs/taken_run.txt"),
            include_str!("../tests/programs/moved_run.txt"),
            include_str!("../tests/programs/lists_run.txt"),
            include_str!("../tests/programs/bytes_run.txt"),
            include_str!("../tests/programs/slices_run.txt"),
            include_str!("../tests/programs/text_run.txt"),
            include_str!("../tests/programs/quoted_run.txt"),
            include_str!("../tests/programs/patterns_run.txt"),
            include_str!("../tests/programs/if_let_run.txt"),
            include_str!("../tests/programs/lengths_run.txt"),
            include_str!("../tests/programs/traits_run.txt"),
            include_str!("../tests/programs/limits_run.txt"),
            include_str!("../tests/programs/self_run.txt"),
            include_str!("../tests/programs/optional_run.txt"),
            include_str!("../tests/programs/else_run.txt"),
            include_str!("../tests/programs/letters_run.txt"),
            include_str!("../tests/programs/ranges_run.txt"),
            include_str!("../tests/programs/bytes_text_run.txt"),
            include_str!("../tests/programs/fields_run.txt"),
        ];
        let files = files.into_iter().flat_map(programs);
        let mut all: Vec<(String, String)> = files
            .map(|(name, src, _)| (name.to_string(), src))
            .collect();
        for (name, src) in [
            ("generics", GENERICS),
            ("expected types", EXPECTED),
            ("open", OPEN),
            ("behind a `&`", BEHIND_A_POINTER),
        ] {
            all.push((name.to_string(), src.to_string()));
        }
        all.extend(library());
        all
    }

    /// `fn read[T = Json]`: the default only counts if nothing else decides the type.
    #[test]
    fn defaults_of_type_parameters() {
        const DEFAULTS: &str = r#"struct Json { n: int }
fn read[T = Json](text: &str) -> T fails str { fail str(text) }
fn make[T = int]() -> [T] { return [] }
fn second[A, B = [Json]](a: A) -> B? { return none }
fn small(n: u8) -> u8 { return n }
fn from_result() -> Json fails str { return try read("x") }
fn from_other() -> bool fails str { return try read("x") }
fn main() {
    let a = read("x") else { return }
    let b: int = read("x") else { return }
    let c = read[bool]("x") else { return }
    small(read("x") else 0u8)
    let d = make()
    let e: [u8] = make()
    let f = second(5)
    let g: bool? = second("x")
    let h = second[int, char](5)
    print(a, b, c, d, e, f, g, h)
}
"#;
        let calls = compare_calls(DEFAULTS).expect("compiles");
        let found: Vec<&str> = calls.iter().map(|(_, ours, _)| &ours[..]).collect();
        let want = ["Json", "bool", "Json", "i64", "bool", "u8", "i64", "u8", "i64, [Json]", "&str, bool", "i64, char"];
        assert_eq!(found, want);
        for (at, ours, real) in &calls {
            assert!(is_same(ours, real), "{}: {ours}, not {real}", &DEFAULTS[*at..at + 30]);
        }
    }

    /// The types that hover and call help show for a call are the ones the compiler picked.
    #[test]
    fn calls_match_the_compiler() {
        let all = programs_that_compile();
        let (mut checked, mut open, mut wrong) = (0, 0, Vec::new());
        for (name, src) in &all {
            let calls = compare_calls(src).unwrap_or_else(|| panic!("{name} has to compile"));
            for (at, ours, real) in calls {
                checked += 1;
                if ours == "?" && ["types_from_a_method_of_t", "open"].contains(&&name[..]) {
                    // `x.put(Stack.new())`: what `put` takes depends on the type of `x`.
                    open += 1;
                } else if !is_same(&ours, &real) {
                    let line = src[..at].matches('\n').count();
                    let line = src.lines().nth(line).unwrap_or_default().trim();
                    wrong.push(format!("{name}: `{line}` shows {ours}, not {real}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(open, 24);
        assert!(checked > 700, "{checked}");
    }

    /// The compiler can write a loop twice: a fast one, behind checks that say if it can be used, and
    /// the ordinary one. These are the blocks of the fast ones.
    fn second_copies(f: &ir::IrFunction) -> HashSet<ir::BlockId> {
        let checked = f.blocks.iter().filter_map(|block| match block.term {
            ir::IrTerm::BranchLikely { then_bb, .. } => Some(then_bb),
            _ => None,
        });
        let checked: HashSet<_> = checked.collect();
        let starts = f.blocks.iter().filter_map(|block| match block.term {
            ir::IrTerm::Jump(to) if checked.contains(&block.id) => Some(to),
            _ => None,
        });
        let starts: HashSet<_> = starts.collect();
        let fast = f
            .loop_regions
            .iter()
            .filter(|l| starts.contains(&l.preheader));
        fast.flat_map(|l| l.body_blocks.iter().copied()).collect()
    }

    /// The name of a compiled function in the words of the editor: `Pair.size` for `Pair[i64].Size@::size`, which is
    /// from an `impl`, and `size` for `i64.Size@::size`, because a built-in type isn't declared anywhere.
    fn as_written(name: &str) -> String {
        let name = split_name(name).0;
        let name = crate::names::without_impls(&name).unwrap_or(name);
        let owner = |name: &str| name.split_once('.').map(|(owner, _)| owner.to_string());
        let is_built_in = owner(&name).is_some_and(|owner| checker::is_builtin_type(&owner));
        match name.split_once('.') {
            Some((_, name)) if is_built_in => name.to_string(),
            _ => name,
        }
    }

    /// Compares the calls in a program with the ones in the compiled program. Returns how many there
    /// are, and each difference that has no good reason.
    fn compare_called(src: &str) -> (usize, Vec<String>) {
        let program = parsed(src);
        let registry = checker::check(&program).expect("no mistakes");
        let analysis = Analysis::new(&program);
        let symbols = &analysis.symbols;
        let full_name = |s: &Symbol| match s.parent {
            Some(parent) => format!("{}.{}", symbols[parent].name, s.name),
            None => s.name.clone(),
        };
        // The code of what a trait gives to its types is only in the trait: `Shape.twice` for `Circle.Shape@::twice`.
        let mut given: Vec<(String, String)> = Vec::new();
        for item in &program.items {
            let Item::Trait(t) = item else { continue };
            let names = given_in(item).into_iter().map(|f| f.name.name);
            given.extend(names.map(|name| {
                let shown = format!("{}.{}", t.name.name, crate::names::without_impl(&name));
                (format!(".{name}"), shown)
            }));
        }
        let written: HashSet<String> = {
            let mut named = program.clone();
            for item in &mut named.items {
                if let Item::Impl(i) = item {
                    crate::names::name_functions(i);
                }
            }
            let impls = named
                .items
                .iter()
                .filter(|item| matches!(item, Item::Impl(_)));
            impls.flat_map(Item::functions).map(FnDecl::key).collect()
        };
        let as_written = |full: &str| {
            let name = split_name(full).0;
            let of_trait = given.iter().find(|(end, _)| name.ends_with(end));
            match of_trait.filter(|_| !written.contains(&name)) {
                Some((_, shown)) => shown.clone(),
                None => as_written(full),
            }
        };
        let mut ours: HashMap<(String, String), HashSet<Span>> = HashMap::new();
        // The ones that a limit allows. The editor shows the function in the trait, and each version calls another one.
        let mut by_limit: HashMap<(String, String), String> = HashMap::new();
        for &(callee, span) in &analysis.called {
            let is_around = |s: &&Symbol| {
                s.is_function() && s.full.start <= span.start && span.end <= s.full.end
            };
            let caller = symbols.iter().find(is_around).expect("a caller");
            let pair = (full_name(caller), full_name(&symbols[callee]));
            if symbols[callee]
                .parent
                .is_some_and(|parent| symbols[parent].kind == Kind::Trait)
            {
                by_limit.insert(
                    (pair.0.clone(), symbols[callee].name.clone()),
                    pair.1.clone(),
                );
            }
            ours.entry(pair).or_default().insert(span);
        }
        let mut real: HashMap<(String, String), usize> = HashMap::new();
        let mut compiled = HashSet::new();
        // There is one for each version of a generic function.
        let mut here: HashMap<String, usize> = HashMap::new();
        for f in ir::lower(&program, &registry).functions {
            // The calls in a closure are calls of the function around it, which comes right after its closures.
            let (closure, function) = f.name.rsplit_once(" in ").unwrap_or(("", &f.name));
            // `apply(double, 1)` for a `&fn` makes a closure that calls `double`.
            if closure.contains(" of ") {
                continue;
            }
            let caller = as_written(function);
            let copied = second_copies(&f);
            let blocks = f.blocks.iter().filter(|b| !copied.contains(&b.id));
            for inst in blocks.flat_map(|block| &block.insts) {
                if let ir::IrInst::Call {
                    callee: ir::IrCallee::Function(name),
                    ..
                } = inst
                {
                    let callee = as_written(name);
                    let last = callee.rsplit('.').next().unwrap_or_default().to_string();
                    let of_trait = by_limit.get(&(caller.clone(), last)).cloned();
                    let is_ours = ours.contains_key(&(caller.clone(), callee.clone()));
                    *here
                        .entry(of_trait.filter(|_| !is_ours).unwrap_or(callee))
                        .or_default() += 1;
                }
            }
            // A closure that uses nothing from outside is a function for itself, between those that use something.
            if f.with_next || closure.starts_with("closure ") {
                continue;
            }
            compiled.insert(caller.clone());
            for (callee, count) in here.drain() {
                let most = real.entry((caller.clone(), callee)).or_default();
                *most = count.max(*most);
            }
        }
        let calls = real.values().sum();
        // The method of a `T` is only known once the program is compiled.
        let is_open = |name: &str| {
            let name = name.rsplit('.').next().unwrap_or_default();
            analysis.unresolved.iter().any(|n| n.name == name)
                || (name == "next" && analysis.loops.iter().any(|(next, _)| next.is_none()))
        };
        // The compiler has no call for `==`, or for a variable that holds a function.
        let is_hidden = |name: &str| {
            let mut held = analysis.held.values();
            name.ends_with(".equals") || held.any(|&id| full_name(&symbols[id]) == name)
        };
        // `xs.map(double)` is a loop in the compiled program that calls `double`.
        let is_in_a_loop = |name: &str| ["filter", "map", "count"].iter().any(|m| src.contains(&format!(".{m}({name})")));
        // Where a function passes on the error of its closure, `f() else err { .. }` has no code for a closure that can't fail.
        let mut after_errors: Vec<Span> = Vec::new();
        for f in program.items.iter().flat_map(Item::functions) {
            let is_own = |ty: &TypeExpr| matches!(&ty.kind, TypeKind::Named(name) if f.type_params.iter().any(|p| p.name == *name));
            if f.error_type.as_ref().is_some_and(is_own) {
                in_block(&f.body, &mut |node| {
                    if let Node::Expr(Expr {
                        kind: ExprKind::ElseBlock { block, .. },
                        ..
                    }) = node
                    {
                        after_errors.push(block.span);
                    }
                });
            }
        }
        let is_after_error = |at: &Span| {
            after_errors
                .iter()
                .any(|block| block.start <= at.start && at.end <= block.end)
        };
        // A generic function that nothing uses isn't compiled.
        let ours = ours
            .into_iter()
            .filter(|((caller, _), _)| compiled.contains(caller));
        let ours: HashMap<_, _> = ours.collect();
        let pairs: HashSet<_> = ours.keys().chain(real.keys()).collect();
        let wrong = pairs.into_iter().filter_map(|pair| {
            let found = ours.get(pair).map_or(0, HashSet::len);
            let wanted = real.get(pair).copied().unwrap_or(0);
            let without_errors = ours
                .get(pair)
                .map_or(0, |all| all.iter().filter(|at| !is_after_error(at)).count());
            let is_fine = match found.cmp(&wanted) {
                std::cmp::Ordering::Equal => true,
                std::cmp::Ordering::Less => is_open(&pair.1) || is_in_a_loop(&pair.1),
                std::cmp::Ordering::Greater => is_hidden(&pair.1) || without_errors == wanted,
            };
            let (caller, callee) = pair;
            (!is_fine).then(|| format!("{caller} calls {callee} {wanted} times, not {found}"))
        });
        (calls, wrong.collect())
    }

    /// The call hierarchy shows the calls that the compiled program makes.
    #[test]
    fn called_functions_match_the_compiler() {
        let all = programs_that_compile();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut found = (0, Vec::new());
            while let Some((name, src)) =
                all.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
            {
                let (calls, wrong) = compare_called(src);
                found.0 += calls;
                let wrong = wrong.iter().map(|wrong| format!("{name}: {wrong}"));
                found.1.extend(wrong);
            }
            found
        };
        let found: Vec<(usize, Vec<String>)> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
            let found = threads.into_iter().map(|t| t.join().expect("no crash"));
            found.collect()
        });
        let (calls, wrong): (Vec<usize>, Vec<Vec<String>>) = found.into_iter().unzip();
        assert!(
            wrong.iter().all(Vec::is_empty),
            "{}",
            wrong.concat().join("\n")
        );
        let calls: usize = calls.iter().sum();
        assert!(calls > 2000, "{calls}");
    }

    /// What a program calls: the line of the call, what is written there, and the function.
    fn called(src: &str) -> Vec<String> {
        let analysis = Analysis::new(&parsed(src));
        let mut called = analysis.called.clone();
        called.sort_by_key(|(_, span)| (span.start, span.end));
        called.dedup();
        let show = |(id, span): (SymbolId, Span)| {
            let text = &src[span.start..span.end];
            format!("{text} -> {}", analysis.symbols[id].name)
        };
        called.into_iter().map(show).collect()
    }

    #[test]
    fn what_counts_as_a_call() {
        const START: &str = "\
struct User { name: str
    fn new() -> User { return User(name: str(\"\")) }
    fn greet(&self) {}
}
enum Shape { Dot, Circle(r: int)
    fn of(r: int) -> Shape { return Shape.Circle(r) }
}
struct Bag[T] { items: [T]
    fn new() -> Bag[T] { return Bag[T](items: []) }
    fn map[U](&self, f: fn(&T) -> U) {}
}
struct Route { handler: fn(int) -> int }
struct Both { go: fn(int) -> int
    fn go(&self, n: int) -> int { return n }
}
struct Up { n: int
    fn next(&mut self) -> int? { return none }
    fn equals(&self, other: &Up) -> bool { return true }
}
fn double(n: int) -> int { return n }
fn first[T](items: &[T]) -> int { return 1 }
fn text(n: &int) -> str { return str(\"\") }
fn up() -> Up { return Up(n: 1) }
";
        let of = |body: &str| {
            let before = called(START).len();
            let calls = called(&format!(
                "{START}fn main(up1: Up, up2: Up, u: &User) {{\n{body}\n}}\n"
            ));
            calls[before..].join(", ")
        };
        for (body, want) in [
            // Functions and methods.
            (
                "print(double(double(1)))",
                "double -> double, double -> double",
            ),
            ("u.greet()", "greet -> greet"),
            ("User.new().greet()", "new -> new, greet -> greet"),
            (
                "User\n    .new()\n    .greet()",
                "new -> new, greet -> greet",
            ),
            ("print(Shape.of(1))", "of -> of"),
            (
                "print(f\"{double(1)} {double(2)}\")",
                "double -> double, double -> double",
            ),
            // With types in brackets.
            (
                "print(first[int](&[1]), first(&[2]))",
                "first -> first, first -> first",
            ),
            (
                "let b = Bag[int].new()\nb.map[str](text)\nb.map(text)",
                "new -> new, map -> map, map -> map",
            ),
            // These aren't calls of a function in the program.
            (
                "print(User(name: str(\"\")).name, Shape.Circle(1), Shape.Dot)",
                "",
            ),
            ("print(str(\"a\").len(), char.from(65))", ""),
            ("let r = Route(handler: double)\nprint(r.handler(1))", ""),
            // `go` is a field here, and only a call finds the method with that name.
            (
                "let b = Both(go: double)\nlet f = b.go\nprint(f(1), b.go(1))",
                "go -> go",
            ),
            ("let f = Both.go\nprint(f(&Both(go: double), 1))", "f -> go"),
            // A variable that is always the same function.
            ("let f = double\nprint(f(1))", "f -> double"),
            (
                "let f: fn(int) -> int = double\nlet g = f\nprint(g(1))",
                "g -> double",
            ),
            ("let f = User.new\nf().greet()", "f -> new, greet -> greet"),
            ("let f = first[int]\nprint(f(&[1]))", "f -> first"),
            (
                "let f = Bag[int].map[str]\nf(&Bag[int].new(), text)",
                "f -> map, new -> new",
            ),
            ("let double = double\nprint(double(1))", "double -> double"),
            ("print((double)(1))", "(double) -> double"),
            ("(User.new)().greet()", "new -> new, greet -> greet"),
            ("(Bag[int].new)()", "new -> new"),
            ("let f = Shape.of\nprint(f(1))", "f -> of"),
            // One that can be another function.
            ("let mut f = double\nprint(f(1))\nf = double", ""),
            ("for f in [double] { print(f(1)) }", ""),
            ("let double = 1\nprint(double)", ""),
            // What runs without a name in the program.
            ("for n in up() { print(n) }", "up -> up, up() -> next"),
            (
                "print(up1 == up2, up1 != up2)",
                "up1 == up2 -> equals, up1 != up2 -> equals",
            ),
            ("print(*(&up1) == up2)", "*(&up1) == up2 -> equals"),
            ("print(&up1 == &up2, up1.n == up2.n)", "&up1 == &up2 -> equals"),
            ("print(same_place(&up1, &up2))", ""),
            (
                "let xs = [up1]\nprint(xs[..1] != xs[1..], &xs == &xs, xs == xs)",
                "xs[..1] != xs[1..] -> equals, &xs == &xs -> equals, xs == xs -> equals",
            ),
            (
                "let xs = [[up1]]\nprint(xs.contains(&xs[0]), xs[0].contains(up2), [&up1].contains(&up2))",
                "contains -> equals, contains -> equals, contains -> equals",
            ),
            (
                "let a: Up? = up1\nlet b: [Up]? = none\nprint(a == none, none != a, b == none, (none) == b)",
                "",
            ),
            (
                "let a: Up? = up1\nlet b: [Up]? = none\nprint(a == a, b != b)",
                "a == a -> equals, b != b -> equals",
            ),
            (
                "let xs = [&up1]\nlet a = [1]\nprint(xs == xs, a[..] == a[1..])",
                "xs == xs -> equals",
            ),
        ] {
            assert_eq!(of(body), want, "{body}");
        }
        // What `f` is depends on who calls this, and what `x` can do on its type.
        let open = "fn run[T](f: fn(int) -> int, x: T) { print(f(1)); x.go(); for y in x {} }\n";
        assert_eq!(called(open), Vec::<String>::new());
    }

    /// Splits `Stack[i64].map[&str]` into `Stack.map` and the types in its brackets.
    fn split_name(full: &str) -> (String, Vec<Ty>) {
        let (mut name, mut args, mut arg) = (String::new(), Vec::new(), String::new());
        let mut depth = 0;
        for c in full.chars() {
            depth += usize::from(matches!(c, '[' | '('));
            match c {
                '[' if depth == 1 => {}
                ']' if depth == 1 => args.push(std::mem::take(&mut arg)),
                ',' if depth == 1 => args.push(std::mem::take(&mut arg)),
                _ if depth == 0 => name.push(c),
                _ => arg.push(c),
            }
            depth -= usize::from(matches!(c, ']' | ')'));
        }
        let read = |arg: &String| match arg.trim().strip_suffix('?') {
            Some(inner) if !inner.starts_with("fn(") => Ty::opt(Ty::named(inner)),
            _ => Ty::named(arg.trim()),
        };
        (name, args.iter().map(read).collect())
    }

    /// These write JSON as it looks. The compiler knows `Json` by its full name, so that needs the real library and can't be put in
    /// one text. `types_beside_json_match_the_compiler` looks at them.
    const WITH_SHORT_JSON: [&str; 12] = [
        "fuzz_json.kr", "fuzz_server.kr", "fuzz_website.kr", "test_http.kr", "test_json.kr", "test_json_changes.kr",
        "test_json_defaults.kr", "test_json_equal.kr", "test_json_fields.kr", "test_json_structs.kr", "test_json_tree.kr",
        "test_website.kr",
    ];

    /// Modules that write JSON as it looks. Each is compared as the main file of a project.
    const MODULES_WITH_SHORT_JSON: [&str; 2] = ["website/api.kr", "website/website.kr"];

    /// Every program in `stdlib`, each in one text with the modules that it needs.
    pub fn library() -> Vec<(String, String)> {
        let paths = |folder: &Path| -> Vec<PathBuf> {
            let entries = fs::read_dir(folder).expect("a folder");
            let mut paths: Vec<PathBuf> = entries.map(|e| e.expect("an entry").path()).collect();
            paths.sort();
            paths
        };
        let is_code = |path: &&PathBuf| path.extension().is_some_and(|e| e == "kr");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("stdlib");
        let top = paths(&root);
        let mut read = HashSet::new();
        let mut programs = Vec::new();
        for path in top.iter().filter(is_code) {
            let project = modules::load(path, &modules::Unsaved::new()).expect("loads");
            // `import "std/json"` gives the same file, out of the compiler.
            let same = |path: &Path| path.strip_prefix("<std>").map_or(path.to_path_buf(), |path| root.join(path));
            read.extend(project.files.iter().map(|file| same(&file.path)));
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            // It is about `encode` and `decode`, see `in_one_text`.
            if name != "test_json_own.kr" && !WITH_SHORT_JSON.contains(&&*name) {
                programs.push((name.to_string(), in_one_text(&project)));
            }
        }
        for folder in top.iter().filter(|path| path.is_dir()) {
            for path in paths(folder).iter().filter(is_code) {
                assert!(read.contains(path), "no program in stdlib uses {path:?}");
            }
        }
        programs
    }

    /// Puts a program in one text. Two modules can use the same name for different things, so
    /// `path.join` becomes `join_path`.
    fn in_one_text(project: &Project) -> String {
        let analysis = Analysis::of_project(project, &project.files[0].program, |_| true);
        let symbols = &analysis.symbols;
        let new_name = |s: &Symbol| {
            let path = project.modules[s.module].path.replace('/', "_");
            match s.module {
                0 => s.name.clone(),
                _ => format!("{}_{path}", s.name),
            }
        };
        // The compiler knows `sync.spawn` and `sync.catch_panic` by their names, and takes another function if there is no
        // `R`.
        let name_at = |s: &Symbol, at: Span| {
            let types = analysis.filled.get(&at.start);
            let is_known = matches!(s.name.as_str(), "spawn" | "spawn_os" | "catch_panic");
            match is_known && types.is_some_and(|t| !t.contains_key("R")) {
                true => new_name(s).replace(&s.name, &format!("{}_only", s.name)),
                false => new_name(s),
            }
        };
        let imports = project.files.iter().flat_map(|f| &f.program.imports);
        let mut edits: Vec<(Span, String)> = imports.map(|i| (i.span, String::new())).collect();
        // It knows `Task[void]` by its name, too. These take one, and no program in `stdlib` needs them.
        let functions = project.files.iter().flat_map(|f| &f.program.items).filter_map(|item| match item {
            Item::Fn(f) if f.name.name.starts_with("wait_each_") => Some(f.span),
            _ => None,
        });
        let gone: Vec<Span> = functions.collect();
        for s in symbols
            .iter()
            .filter(|s| !s.kind.is_local() && s.parent.is_none())
        {
            let uses = s.uses.iter().copied();
            match &s.origin {
                // The dot goes away too.
                Some(origin) if origin.item.is_none() => {
                    edits.extend(uses.map(|u| (Span::new(u.start, u.end + 1), String::new())));
                }
                Some(origin) => {
                    let item = &symbols[origin.target.expect("an item")];
                    edits.extend(uses.map(|u| (u, name_at(item, u))));
                }
                None if s.kind != Kind::TypeParam => {
                    let all = uses.chain([s.span]);
                    edits.extend(all.map(|u| (u, name_at(s, u))));
                }
                None => {}
            }
        }
        // It knows a `Receiver` by its name, too. So a loop over one is written with `recv()`.
        let is_recv = |id: &Option<SymbolId>| id.is_some_and(|id| symbols[id].name == "recv");
        for at in analysis.loops.iter().filter(|(id, _)| is_recv(id)).map(|(_, at)| *at) {
            let is_here =
                |file: &&modules::LoadedFile| (file.start..=file.start + file.source.src.len()).contains(&at.start);
            let file = project.files.iter().find(is_here).expect("a loop is in a file");
            let (before, after) = (&file.source.src[..at.start - file.start], &file.source.src[at.end - file.start..]);
            let start = before.rfind("for ").expect("a loop has a `for`");
            let name = before[start + 4..].trim_end().strip_suffix(" in").expect("a name, and `in`");
            assert!(!name.contains(','), "a loop that counts the values of a channel can't be put in one text yet");
            let body = after.find('{').expect("a loop has a body");
            edits.push((Span::new(file.start + start, at.start), format!("while true {{ let {name} = (")));
            edits.push((Span::new(at.end, at.end + body + 1), ").recv() else { break }\n".to_string()));
        }
        // In one text, nothing is from the library any more, so the old name of a function means nothing.
        let renamed = symbols.iter().filter(|s| s.old_name.is_some());
        edits.extend(renamed.flat_map(|s| s.uses.iter().map(|at| (*at, s.name.clone()))));
        edits.retain(|(at, _)| !gone.iter().any(|f| f.start <= at.start && at.end <= f.end));
        edits.extend(gone.iter().map(|f| (*f, String::new())));
        // JSON knows `encode` by the full name of the trait, and in one text the trait has another name.
        let of_json = ["collections/json.kr", "uuid/json.kr"];
        let files = project.files.iter().filter(|file| !of_json.iter().any(|name| file.path.ends_with(name)));
        let texts = files.map(|file| {
            let end = file.start + file.source.src.len();
            let here = edits
                .iter()
                .filter(|(span, _)| (file.start..=end).contains(&span.start));
            let here = here.map(|(span, text)| {
                (
                    Span::new(span.start - file.start, span.end - file.start),
                    text.clone(),
                )
            });
            crate::lint::apply(&file.source.src, here.collect())
        });
        texts.collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn modules_with_the_same_names_in_one_text() {
        let project = modules::tests::project_in(
            "--- main.kr\nimport \"a\"\nimport { Box as Crate, open } from \"b\"\nfn help() -> int { return 1 }\nfn main() {\n    let c: Crate[a.Box] = open(a.open())\n    print(c.item.n, help())\n}\n--- a.kr\npub struct Box { pub n: int }\npub fn open() -> Box { return Box(n: help()) }\nfn help() -> int { return 2 }\n--- b.kr\npub struct Box[T] { pub item: T }\npub fn open[T](item: T) -> Box[T] { help(); return Box(item: item) }\nfn help() {}\n",
        );
        let src = in_one_text(&project);
        assert!(
            src.contains("let c: Box_b[Box_a] = open_b(open_a())"),
            "{src}"
        );
        let vars = compare(&src).expect("compiles");
        let c = vars.iter().find(|v| v.0 == "c").expect("a variable");
        assert_eq!(c.2, "Box_b[Box_a]");
    }

    /// Locks pass on the error of a closure, and the compiler knows them by their names. So these programs aren't put in one text.
    #[test]
    fn types_in_locks_and_tasks_match_the_compiler() {
        let files = [
            include_str!("../tests/programs/lock_closures_run.txt"),
            include_str!("../tests/programs/task_closures_run.txt"),
        ];
        let (mut errors, mut wrong) = (0, Vec::new());
        for (name, src, _) in files.into_iter().flat_map(programs) {
            let vars =
                compare_with_library(&src).unwrap_or_else(|| panic!("{name} has to compile"));
            for (var, ty, real) in vars {
                let ours = in_compiler(&ty);
                if !is_same(&ours, &real) {
                    wrong.push(format!("{var} in {name}: {ours} and {real}"));
                }
                errors += usize::from(var == "err" && real == "str");
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        // `fail "too few"` in a lock gives a `str`.
        assert!(errors > 2, "{errors}");
    }

    #[test]
    fn types_beside_json_match_the_compiler() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("stdlib");
        let mut all: Vec<(String, Project)> = Vec::new();
        for name in WITH_SHORT_JSON.into_iter().chain(MODULES_WITH_SHORT_JSON) {
            let project = modules::load(&folder.join(name), &modules::Unsaved::new()).expect("loads");
            all.push((name.to_string(), project));
        }
        for (name, src, _) in programs(include_str!("../tests/programs/short_json_run.txt")) {
            all.push((name.to_string(), modules::tests::project_in(&format!("--- main.kr\n{src}"))));
        }
        // The compiler writes `std/json::Json`, and the editor `Json` or `json.Json`.
        let bare = |ty: &str| {
            let words = ty.split_inclusive(|c: char| !c.is_alphanumeric() && !"_/.:".contains(c));
            let last = |word: &str| word.rsplit(['.', ':']).next().unwrap_or(word).to_string();
            words.map(last).collect::<String>()
        };
        let (mut checked, mut wrong) = (0, Vec::new());
        for (name, project) in &all {
            for (var, ty, real) in compare_project(project).unwrap_or_else(|| panic!("{name} has to compile")) {
                let ours = in_compiler(&ty);
                checked += 1;
                if !is_same(&bare(&ours), &bare(&real)) {
                    wrong.push(format!("{var} in {name}: {ours} and {real}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{} of {checked}:\n{}", wrong.len(), wrong.join("\n"));
        assert!(checked > 100, "{checked}");
    }

    const COPIES: &str = "struct P { n: int }\nfn main() {\n    let p = P(n: 1)\n    let one = &p\n    let two = &one\n    let three = &two\n    let a = p.copy()\n    let b = one.copy()\n    let c = two.copy()\n    let d = three.copy()\n    let e = three.copy().copy()\n    let list = [1, 2]\n    let near = &list\n    let far = &near\n    let f = near.copy()\n    let g = far.copy()\n    let text = \"a\"\n    let seen = &text\n    let h = text.copy()\n    let i = seen.copy()\n    print(a.n, b.n, c.n, d.n, e.n, f.len(), g.len(), h, i)\n}\n";

    /// `contains`, `join`, and the options in formatted text.
    const WRITTEN: &str = r#"struct Point { x: int, y: int }

fn shown[T](values: &[T], one: T) -> str {
    let has = values.contains(&one)
    let count = values.len()
    return f"{has} {count:03}"
}

fn main() {
    let numbers = [1, 2, 3]
    let fixed: [u8; 3] = [1, 2, 3]
    let words = [str("a"), str("b")]
    let views = ["a", "b"]
    let points = [Point(x: 1, y: 2)]
    let near = &numbers

    let a = numbers.contains(&2)
    let b = fixed.contains(&fixed[0])
    let c = words.contains(&words[0])
    let d = views.contains(&"b")
    let e = points.contains(&Point(x: 1, y: 2))
    let f = near.contains(&4)
    let g = words.join(", ")
    let h = views.join("")
    let i = views.join(", ").len()
    let dashes = words.join("-")
    let j = dashes.split("-")
    let k = [1.5, 2.5].contains(&1.5)

    let price = 3.14159
    let small: u8 = 200
    let l = f"{price:.2}"
    let m = f"{small:x} {small:X} {small:04} {small:08x} {small:02X}"
    let n = f"{price > 3.0 ? 1 : 2:04}"
    let o = f"{views.join("+")} {numbers.contains(&1)} {numbers.len():x}"
    let p = f"{price:.0}".len()
    let q = [f"{price:.1}", f"{price:.3}"].join(" ")
    let r = shown(&numbers, 2)
    let s = shown(&views, "a")
    print(a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p, q, r, s)
}
"#;

    /// Something of each module whose functions are in the runtime.
    const RUNTIME: &str = r#"import "std/clock"
import "std/exec"
import "std/fs"
import "std/net"
import "std/os"
import "std/sqlite"
import "std/sync"
import "std/tls"
import { catch_panic as caught } from "std/sync"

fn work(jobs: sync.Receiver[int], total: sync.Mutex[int]) {
    while true {
        let job = jobs.recv() else { break }
        total.update_with(job, add)
    }
}

fn add(sum: &mut int, job: int) { *sum += job }

fn read(sum: &mut int) -> int { return *sum }

fn talk(port: u16) fails str {
    let server = try net.TcpListener.bind("127.0.0.1", port)
    let real = server.port()
    let mut stream = try net.TcpStream.connect("127.0.0.1", real, 100)
    let mut buf: [u8] = []
    let count = try stream.read(&mut buf, 10, 100)
    try stream.write_str("hello", 100)
    print(count)
}

fn secure(certs: &[tls.TlsCert]) fails str {
    let trust = try tls.Trust.system()
    let server = try tls.TlsServer.new(certs, "http/1.1")
    let mut stream = try tls.TlsStream.connect_with("127.0.0.1", 1, "http/1.1", &trust, 100)
    let chosen = stream.protocol()
    let mut buf: [u8] = []
    let count = try stream.read(&mut buf, 10, 100)
    let port = stream.peer_port
    print(chosen, count, port, buf.index_of(10))
    server.close()
}

fn half(n: int) -> int { return n / 2 }

fn shown[T](x: T) { print(1) }

fn panics(on_job: fn(int), config: str) {
    let is_well = sync.catch_panic(on_job, 1)
    let is_shown = caught(shown[int], 1)
    let is_any = sync.catch_panic(shown, config)
    let result = sync.catch_panic(half, 2)
    let other = caught(half, 2) else 0
    if sync.catch_panic(on_job, 2) && is_well { print(is_shown, is_any, result, other) }
}

fn pieces() fails str {
    let mut file = try fs.open("a")
    let mut part: [u8] = []
    let count = try file.read(&mut part, 65536)
    print(count, part.len())
}

fn store() -> int fails str {
    let db = try sqlite.Db.open(":memory:")
    let mut rows = try db.prepare("select 1")
    let has_row = try rows.step()
    let first = try rows.column_int(0)
    let text = try rows.column_text(0)
    let bytes = try rows.column_bytes(0)
    let last = db.last_id()
    print(has_row, text, bytes.len(), last)
    return first
}

fn main() {
    let start = clock.now_ms()
    let date = clock.http_date(start)
    let home = os.env("HOME")
    let args = os.args()
    let text = fs.read_file("a") else str("")
    let bytes = fs.read_bytes("a") else []
    let done = exec.run("ls", &[], 1000) else { return }
    let code = done.code
    let out = done.stdout.trim()
    let jobs = sync.channel[int](4)
    let names = sync.Channel[str].new(2)
    let total = sync.mutex(0)
    let same = jobs.receiver.share()
    let other = jobs.sender.share()
    sync.spawn2(work, same, total.share())
    let was_sent = jobs.sender.send(1)
    let name = names.receiver.try_recv() else { return }
    let has_ended = names.receiver.has_ended()
    names.sender.send_timeout(str("a"), 1) else back {
        let text = back.value()
        print(text)
        return
    }
    let next = jobs.receiver.recv_timeout(10) else { return }
    let is_done = sync.wait_all(100)
    let sum = total.with_lock(read)
    let config = sync.shared([str("a")])
    let first = config.get()[0].len()
    talk(0) else { return }
    secure(&[]) else { return }
    pieces() else { return }
    panics(shown[int], str("a"))
    let stored = store() else 0
    print(date, home, args, text, bytes, code, out, was_sent, name, next, is_done, stored, sum, first)
}
"#;

    #[test]
    fn types_match_the_compiler() {
        let files = [
            include_str!("../tests/programs/methods_run.txt"),
            include_str!("../tests/programs/values_run.txt"),
            include_str!("../tests/programs/generics_run.txt"),
            include_str!("../tests/programs/functions_run.txt"),
            include_str!("../tests/programs/closures_run.txt"),
            include_str!("../tests/programs/stored_closures_run.txt"),
            include_str!("../tests/programs/closure_errors_run.txt"),
            include_str!("../tests/programs/list_functions_run.txt"),
            include_str!("../tests/programs/closing_run.txt"),
            include_str!("../tests/programs/loops_run.txt"),
            include_str!("../tests/programs/struct_keys_run.txt"),
            include_str!("../tests/programs/pointer_equality_run.txt"),
            include_str!("../tests/programs/numbers_read_run.txt"),
            include_str!("../tests/programs/defaults_run.txt"),
            include_str!("../tests/programs/equality_run.txt"),
            include_str!("../tests/programs/taken_run.txt"),
            include_str!("../tests/programs/moved_run.txt"),
            include_str!("../tests/programs/lists_run.txt"),
            include_str!("../tests/programs/bytes_run.txt"),
            include_str!("../tests/programs/slices_run.txt"),
            include_str!("../tests/programs/text_run.txt"),
            include_str!("../tests/programs/quoted_run.txt"),
            include_str!("../tests/programs/fields_run.txt"),
            include_str!("../tests/programs/order_run.txt"),
            include_str!("../tests/programs/parts_run.txt"),
            include_str!("../tests/programs/patterns_run.txt"),
            include_str!("../tests/programs/if_let_run.txt"),
            include_str!("../tests/programs/lengths_run.txt"),
            include_str!("../tests/programs/traits_run.txt"),
            include_str!("../tests/programs/limits_run.txt"),
            include_str!("../tests/programs/self_run.txt"),
            include_str!("../tests/programs/optional_run.txt"),
            include_str!("../tests/programs/else_run.txt"),
            include_str!("../tests/programs/letters_run.txt"),
            include_str!("../tests/programs/ranges_run.txt"),
            include_str!("../tests/programs/bytes_text_run.txt"),
        ];
        let mut all: Vec<(&str, String)> = files
            .into_iter()
            .flat_map(programs)
            .map(|(name, src, _)| (name, src))
            .collect();
        all.push((
            "showcase",
            include_str!("../examples/showcase.kr").to_string(),
        ));
        all.push(("every way to get a value", TOUR.to_string()));
        all.push(("generics", GENERICS.to_string()));
        all.push(("expected types", EXPECTED.to_string()));
        all.push(("open", OPEN.to_string()));
        all.push(("copies", COPIES.to_string()));
        all.push(("written", WRITTEN.to_string()));
        let main = Path::new("/nowhere/main.kr");
        let unsaved = [(main.to_path_buf(), RUNTIME.to_string())].into();
        let project = modules::load(main, &unsaved).expect("loads");
        all.push(("runtime", in_one_text(&project)));
        let library = library();
        assert!(library.len() > 5);
        all.extend(library.iter().map(|(name, src)| (&name[..], src.clone())));
        let (next, checked) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let wrong = std::sync::Mutex::new(Vec::new());
        let work = || {
            while let Some((name, src)) = all.get(next.fetch_add(1, Relaxed)) {
                let vars = compare(src).unwrap_or_else(|| panic!("{name} has to compile"));
                for (var, ty, real) in vars {
                    let ours = in_compiler(&ty);
                    // Inside the compiler, a loop over letters counts their numbers, and the parts of bytes are texts.
                    let is_kept_as = matches!((&ours[..], &real[..]), ("char", "u32") | ("&[u8]", "&str") | ("[&[u8]]", "[&str]"));
                    let is_loop_or_part = ["loops over letters", "parts of bytes"].contains(&&name[..]);
                    let is_right = is_same(&ours, &real) || is_loop_or_part && is_kept_as;
                    if !is_right {
                        wrong
                            .lock()
                            .unwrap()
                            .push(format!("{var} in {name}: {ours} and {real}"));
                    }
                    checked.fetch_add(1, Relaxed);
                }
            }
        };
        thread::scope(|scope| (0..4).for_each(|_| _ = scope.spawn(work)));
        let wrong = wrong.into_inner().unwrap();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        let checked = checked.into_inner();
        assert!(checked > 1500, "{checked}");
        // `T` is several types here, and each one is compared.
        let vars = compare(GENERICS).expect("compiles");
        let real = |name: &str| -> Vec<&str> {
            let found = vars.iter().filter(|v| v.0 == name);
            found.map(|v| v.2.as_str()).collect()
        };
        assert_eq!(real("found").len(), 2, "{:?}", real("found"));
        assert_eq!(real("s"), ["Stack[i64]"]);
    }

    /// The type of a variable at the end of `main`, from the error for using it as something else.
    /// There is none if every branch of its value returns.
    fn type_in_checker(src: &str, name: &str) -> Option<String> {
        let body = src.trim_end().strip_suffix('}').expect("ends with main");
        let src = format!("{body}    let probe: Probe = {name}\n}}\nstruct Probe {{ a: int }}\n");
        let program = lexer::lex(&src).and_then(|t| parser::parse(&t));
        let errors = checker::check(&program.expect("parses")).err()?;
        let message = errors[0].message.trim_end_matches('`');
        assert!(message.starts_with("type mismatch"), "{message}");
        message.rsplit('`').next().map(String::from)
    }

    /// The program with each `.copy()` that the compiler asks for. One that the parser refuses stays as it is.
    fn with_copies(mut src: String) -> String {
        for _ in 0..10 {
            let Ok(program) = lexer::lex(&src).and_then(|t| parser::parse(&t)) else { return src };
            let errors = checker::check(&program).err().unwrap_or_default();
            let missing = errors.into_iter().find(|error| error.code == Some("missing-copy"));
            let Some(missing) = missing else { return src };
            src = crate::lint::apply(&src, missing.change);
        }
        panic!("still needs a copy: {src}")
    }

    /// Every mix of three branches has the type that the compiler gives it, and so do the generic
    /// calls in them.
    #[test]
    fn branches_match_the_compiler() {
        const VALUES: [&str; 7] = [
            "none",
            "return",
            "small()",
            "maybe()",
            "maybe_int()",
            "1",
            "id(2)",
        ];
        const TYPES: &str = "fn id[T](x: T) -> T { return x }\nfn small() -> u8 { return 1 }\nfn maybe() -> u8? { return 1 }\nfn maybe_int() -> int? { return 1 }\n";
        let mut checked = 0;
        let mut wrong = Vec::new();
        for i in 0..VALUES.len().pow(3) {
            let [a, b, c] = [i / 49, i / 7 % 7, i % 7].map(|i| VALUES[i]);
            let ways = [
                format!("when n {{ 0 {{ {a} }} 1 {{ {b} }} _ {{ {c} }} }}"),
                format!("if n > 1 {{ {a} }} else if n > 2 {{ {b} }} else {{ {c} }}"),
                format!("if n > 1 {{ {a} }} else {{ if n > 2 {{ {b} }} else {{ {c} }} }}"),
                format!("n > 1 ? {a} : n > 2 ? {b} : {c}"),
            ];
            for value in ways {
                let src = format!("{TYPES}fn main() {{\n    let n = 1\n    let x = {value}\n}}\n");
                // Most mixes don't fit together, so the compiler refuses them.
                let Some(vars) = compare(&src) else {
                    continue;
                };
                let Some(real) = type_in_checker(&src, "x") else {
                    continue;
                };
                checked += 1;
                let ours = vars.into_iter().find(|v| v.0 == "x").expect("x");
                if in_compiler(&ours.1) != real {
                    wrong.push(format!("{value}: `x` is {real}, not {}", ours.1));
                }
                for (_, ours, real) in compare_calls(&src).expect("compiles") {
                    if ours != real {
                        wrong.push(format!("{value}: calls {real}, not {ours}"));
                    }
                }
            }
        }
        assert_eq!(checked, 788);
        assert!(
            wrong.is_empty(),
            "{} of {checked}:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    /// Formatted text is a `str`, or a `&str` where one is expected.
    #[test]
    fn formatted_text_matches_the_compiler() {
        const VALUES: [&str; 9] = [
            "none",
            "return",
            "\"a\"",
            "f\"a{n}\"",
            "id(f\"{n}\")",
            "own()",
            "view()",
            "maybe()",
            "maybe_view()",
        ];
        const TYPES: &str = "struct Box[T] { a: T, b: T }\nfn id[T](v: T) -> T { return v }\nfn two[T](a: T, _b: T) -> T { return a }\nfn own() -> str { return str(\"a\") }\nfn view() -> &str { return \"a\" }\nfn maybe() -> str? { return none }\nfn maybe_view() -> &str? { return none }\nfn take(_a: &str?, _b: [&str]) -> int { return 1 }\n";
        let mut checked = 0;
        let mut wrong = Vec::new();
        for i in 0..VALUES.len().pow(3) {
            let [a, b, c] = [i / 81, i / 9 % 9, i % 9].map(|i| VALUES[i]);
            let mut ways = vec![
                format!("let x = when n {{ 0 {{ {a} }} 1 {{ {b} }} _ {{ {c} }} }}"),
                format!("let x = n > 1 ? {a} : n > 2 ? {b} : {c}"),
                format!("let x = [{a}, {b}, {c}]"),
                format!("let x = two({a}, two({b}, {c}))"),
                format!("let x = Box(a: {a}, b: n > 1 ? {b} : {c})"),
            ];
            if c == "none" {
                ways.extend([
                    format!("let x = {a} else {b}"),
                    format!("let x = [{a}: {b}]"),
                    format!("let mut x = {a}\n    x = {b}"),
                    format!("let x: &str? = {a}\n    let y = [x, {b}]"),
                    format!("let x = take({a}, [{b}])"),
                    format!("let x: [&str: &str?] = [{a}: {b}]"),
                    format!("let mut x: &str? = none\n    x = n > 1 ? {a} : {b}"),
                    format!("let x: &str = {{ let _z = {a}; {b} }}"),
                ]);
            }
            for value in ways {
                let src = with_copies(format!("{TYPES}fn main() {{\n    let n = 1\n    {value}\n}}\n"));
                let Some(vars) = compare(&src) else { continue };
                let Some(real) = type_in_checker(&src, "x") else {
                    continue;
                };
                // The compiler leaves out what comes after a `return`.
                let Some(ours) = vars.into_iter().find(|v| v.0 == "x") else {
                    continue;
                };
                checked += 1;
                if in_compiler(&ours.1) != real {
                    wrong.push(format!("{value}: `x` is {real}, not {}", ours.1));
                }
                for (_, ours, real) in compare_calls(&src).expect("compiles") {
                    if ours != real {
                        wrong.push(format!("{value}: calls {real}, not {ours}"));
                    }
                }
            }
        }
        // Also 24 like `when n { 0 { view() } 1 { f"a{n}" } _ { own() } }`: formatted text at the end of a block is a `str`, so the
        // compiler asks for the `.copy()` of the others that makes them right.
        assert!(
            wrong.is_empty(),
            "{} of {checked}:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
        assert_eq!(checked, 1570);
    }

    /// Functions as values: every way to get one, and to call one.
    const FUNCTIONS: &str = r#"struct Request { path: str }

struct Route {
    path: str
    handler: fn(&Request, int) -> str
    maybe: (fn(int) -> int)?

    fn len(&self) -> usize { return self.path.len() }

    fn echo[T](x: T) -> T { return x }

    fn make(path: str) -> Route { return Route(path: path, handler: show, maybe: none) }
}

// `Box` has a generic method called `all` too.
struct Many { all: [fn(int) -> int] }

struct Box[T] {
    val: T

    fn all[U](&self, _to: U) -> int { return 1 }

    fn new(val: T) -> Box[T] { return Box(val: val) }

    fn get(&self) -> &T { return &self.val }

    fn map[U](&self, f: fn(&T) -> U) -> U { return f(&self.val) }
}

fn show(req: &Request, n: int) -> str { return f"{req.path} {n}" }

fn double(n: int) -> int { return n * 2 }

fn triple(n: int) -> int { return n * 3 }

fn id[T](x: T) -> T { return x }

fn size_of(s: &str) -> usize fails str {
    if s.is_empty() { fail str("empty") }
    return s.len()
}

fn pick(names: &[str], _key: &str) -> &str from names { return &names[0] }

fn apply(f: fn(int) -> int, n: int) -> int { return f(n) }

fn map[T, U](xs: &[T], f: fn(&T) -> U) -> [U] {
    let mut out: [U] = []
    for x in xs { out.push(f(x)) }
    return out
}

fn twice(x: &int) -> int { return *x * 2 }

fn run(f: fn(fn(u8) -> u8) -> u8) -> u8 { return f(id) }

fn on_three(f: fn(u8) -> u8) -> u8 { return f(3) }

fn choose(n: int) -> fn(int) -> int { return n > 0 ? double : triple }

fn main() {
    let a = double
    let b = a(4)
    let c = choose(1)(5)
    let d = [double, triple]
    let e = d[1](2)
    let r = Route.make(str("/"))
    let g = r.handler(&Request(path: str("/x")), 3)
    let h = Route.len
    let i = h(&r)
    let j = map(&[1, 2], twice)
    let k: fn(int) -> int = id
    let l = k(1)
    let m = id[str]
    let o = m(str("o"))
    let p = r.maybe else double
    let q = p(3)
    let s = Box[int].new
    let t = s(3)
    let u = t.map(twice)
    let v = size_of
    let w = v("abc") else 0
    let x = pick
    let names = [str("n")]
    let y = x(&names, "k")
    let numbers = [1, 2]
    let z = map(&numbers, id)
    let aa = apply(id, 3)
    let bb = Box.new(double)
    let cc = bb.val(3)
    let many = Many(all: [double])
    let at = 0
    let dd = many.all[at](2)
    let ee = Route.echo[int]
    let ff = ee(1)
    let gg = t.all[bool](true)
    print(dd, ff, gg, run(on_three))
    print(t.get(), b, c, e, g, i, j[0], l, o, q, u, w, y, *z[0], aa, cc)
}
"#;

    /// Reads a type as it is written in a message. Names of parameters and every `from` can be
    /// written in several ways, so texts can't be compared.
    fn read(ty: &str) -> Ty {
        let src = format!("fn f(x: {ty}) {{}}");
        let program = parser::parse(&lexer::lex(&src).expect(ty)).expect(ty);
        let functions = program.items.iter().flat_map(Item::functions);
        let mut types = functions.map(|f| Ty::from_expr(&f.params[0].ty));
        types.next().expect("a parameter")
    }

    /// Every mix of function values has the type that the compiler gives it, and so do the generic
    /// functions in them.
    #[test]
    fn mixed_function_values_match_the_compiler() {
        const VALUES: [&str; 12] = [
            "double",
            "id",
            "id[int]",
            "Box.new",
            "Box[int].new",
            "Box.size",
            "choose()",
            "maybe()",
            "none",
            "same",
            "pair",
            "n > 1 ? double : id",
        ];
        const TYPES: &str = "struct Box[T] {\n    val: T\n\n    fn new(val: T) -> Box[T] { return Box(val: val) }\n\n    fn size(&self) -> int { return 1 }\n}\nfn double(n: int) -> int { return n * 2 }\nfn id[T](v: T) -> T { return v }\nfn same[T](v: &T) -> &T { return v }\nfn pair[A, B](a: A, _b: B) -> A { return a }\nfn choose() -> fn(int) -> int { return double }\nfn maybe() -> (fn(int) -> int)? { return double }\nfn map[T, U](xs: &[T], f: fn(&T) -> U) -> [U] {\n    let mut out: [U] = []\n    for i in xs { out.push(f(i)) }\n    return out\n}\nfn apply[A, B](a: A, f: fn(A) -> B) -> B { return f(a) }\nfn both[A, B](f: fn(A) -> B, _g: fn(B) -> A, a: A) -> B { return f(a) }\n";
        let (mut checked, mut functions, mut wrong) = (0, 0, Vec::new());
        for i in 0..VALUES.len().pow(2) {
            let [a, b] = [i / 12, i % 12].map(|i| VALUES[i]);
            let mut ways = vec![
                format!("let x = [{a}, {b}]"),
                format!("let x = if n > 1 {{ {a} }} else {{ {b} }}"),
                format!("let x = ({a}) else {b}"),
                format!("let x = both({a}, {b}, 1)"),
                format!("let x = both({a}, {b}, \"a\")"),
                format!("let x = apply(1, {a}) == apply(1, {b})"),
            ];
            if i / 12 == 0 {
                ways.extend([
                    format!("let x = {b}"),
                    format!("let x: fn(int) -> int = {b}"),
                    format!("let x: (fn(u8) -> Box[u8])? = {b}"),
                    format!("let x = Box(val: {b})"),
                    format!("let x: Box[fn(&int) -> &int] = Box(val: {b})"),
                    format!("let x = Box.new({b}).val"),
                    format!("let x = apply(\"a\", {b})"),
                    format!("let x = apply(1u8, {b})"),
                    format!("let xs = [1u8]\n    let x = map(&xs, {b})"),
                    format!("let xs = [Box(val: \"a\")]\n    let x = map(&xs, {b})"),
                    format!("let x: [fn(int, bool) -> int] = [{b}]"),
                    format!("let x = apply({b}, id)"),
                    format!("let x = id({b})"),
                ]);
            }
            for value in ways {
                let src = format!("{TYPES}fn main() {{\n    let n = 1\n    {value}\n}}\n");
                // Most mixes don't fit together, so the compiler refuses them.
                let Some(vars) = compare(&src) else {
                    continue;
                };
                checked += 1;
                for (name, ours, real) in vars {
                    functions += usize::from(real.contains("fn("));
                    if read(&in_compiler(&ours)) != read(&real) {
                        wrong.push(format!("{value}: `{name}` is {real}, not {ours}"));
                    }
                }
                for (_, ours, real) in compare_calls(&src).expect("compiles") {
                    if ours != real {
                        wrong.push(format!("{value}: calls {real}, not {ours}"));
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {checked}:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
        assert_eq!((checked, functions), (181, 211));
    }

    /// Values close themselves here exactly when they do in the compiler. They can also be copied when
    /// the compiler can copy them.
    #[test]
    fn closing_matches_the_compiler() {
        const MORE: &str = "struct L {\n    id: int\n\n    auto fn close(self) {}\n}\nstruct Holds[T] { val: T }\nstruct Tree { kids: [Tree], lock: L }\nstruct Plain { kids: [Plain], n: int }\nstruct Sees { lock: &L, make: fn(int) -> L }\nstruct Moves { n: &mut int, all: [Moves] }\nenum Way {\n    None2\n    Some2(m: Moves)\n}\nenum Slot {\n    Empty\n    Full(lock: L)\n}\nfn make(id: int) -> L { return L(id: id) }\nfn main() {\n    let a = make(1)\n    let b = &a\n    let c = Sees(lock: b, make: make)\n    let d: [L; 0] = []\n    let e: [L; 1] = [make(1)]\n    let f: [int: Slot] = [:]\n    let g: [Holds[Slot]?] = []\n    let h: Holds[&L] = Holds(val: b)\n    let i = Tree(kids: [], lock: make(2))\n    let j = Plain(kids: [], n: 1)\n    let k: Holds[Holds[[int]]] = Holds(val: Holds(val: [1]))\n    let l: L? = none\n    let m = make\n    let n: [str: int] = [:]\n    let mut o = 1\n    let p = &mut o\n    let q: [&mut int] = []\n    let r: Moves? = none\n    let s: [int: Way] = [:]\n    let t: Holds[&mut int]? = none\n    let u: &&mut int = &p\n    let v: [&Moves] = []\n    let w: [&mut int; 0] = []\n}\n";
        let files = [
            include_str!("../tests/programs/closing_run.txt"),
            include_str!("../tests/programs/loops_run.txt"),
            include_str!("../tests/programs/struct_keys_run.txt"),
            include_str!("../tests/programs/pointer_equality_run.txt"),
            include_str!("../tests/programs/numbers_read_run.txt"),
            include_str!("../tests/programs/defaults_run.txt"),
            include_str!("../tests/programs/equality_run.txt"),
            include_str!("../tests/programs/taken_run.txt"),
            include_str!("../tests/programs/moved_run.txt"),
            include_str!("../tests/programs/lists_run.txt"),
            include_str!("../tests/programs/bytes_run.txt"),
            include_str!("../tests/programs/slices_run.txt"),
            include_str!("../tests/programs/text_run.txt"),
            include_str!("../tests/programs/quoted_run.txt"),
            include_str!("../tests/programs/patterns_run.txt"),
            include_str!("../tests/programs/if_let_run.txt"),
            include_str!("../tests/programs/lengths_run.txt"),
            include_str!("../tests/programs/traits_run.txt"),
            include_str!("../tests/programs/limits_run.txt"),
            include_str!("../tests/programs/self_run.txt"),
            include_str!("../tests/programs/optional_run.txt"),
            include_str!("../tests/programs/else_run.txt"),
            include_str!("../tests/programs/letters_run.txt"),
            include_str!("../tests/programs/ranges_run.txt"),
            include_str!("../tests/programs/bytes_text_run.txt"),
            include_str!("../tests/programs/fields_run.txt"),
            include_str!("../tests/programs/functions_run.txt"),
            include_str!("../tests/programs/closures_run.txt"),
            include_str!("../tests/programs/stored_closures_run.txt"),
            include_str!("../tests/programs/closure_errors_run.txt"),
            include_str!("../tests/programs/list_functions_run.txt"),
            include_str!("../tests/programs/generics_run.txt"),
        ];
        let all = files.into_iter().flat_map(programs);
        let mut all: Vec<(&str, String)> = all.map(|(name, src, _)| (name, src)).collect();
        all.push(("more", MORE.to_string()));
        let (mut closing, mut others, mut single) = (0, 0, 0);
        for (name, src) in &all {
            let vars = compare_by(src, |analysis, ours, registry, real| {
                let found = (analysis.closes(ours), !registry.closers(real).is_empty());
                let copies = (analysis.can_copy(ours), registry.can_explicit_copy(real));
                (ours.clone(), found, copies)
            });
            for (var, (ty, (ours, real), copies)) in vars.unwrap_or_else(|| panic!("{name}")) {
                // In one version of generic code, a `T` is a single name here, as in `Box[int]` or
                // `&mut User`.
                if matches!(&ty, Ty::Named(name) if name.contains(['[', '&'])) {
                    continue;
                }
                assert_eq!(ours, real, "{var} in {name}: {ty}");
                assert_eq!(copies.0, copies.1, "copying {var} in {name}: {ty}");
                single += usize::from(!copies.1 && !real);
                *if real { &mut closing } else { &mut others } += 1;
            }
        }
        assert!(closing > 100 && others > 700, "{closing} and {others}");
        assert!(single > 20, "{single}");
    }

    /// `&mut o else ...` gives a pointer to what is inside `o`. A `&T` in there stays whole, because
    /// another one can be put in its place.
    #[test]
    fn pointers_into_an_optional_match_the_compiler() {
        for (value, kind, want) in [
            ("a", "int", "&mut i64"),
            ("&a", "&int", "&mut &i64"),
            ("&mut a", "&mut int", "&mut i64"),
            ("\"a\"", "&str", "&mut &str"),
            ("[a]", "[int]", "&mut [i64]"),
        ] {
            let src = format!(
                "fn main() {{\n    let mut a = 1\n    let mut o: {kind}? = {value}\n    let q = &mut o else {{ return }}\n}}\n"
            );
            let vars = compare(&src).unwrap_or_else(|| panic!("{src} has to compile"));
            let (_, ours, real) = vars.iter().find(|v| v.0 == "q").expect("the variable");
            assert_eq!((in_compiler(ours).as_str(), real.as_str()), (want, want));
        }
        // What is behind another pointer can't change here.
        for (ty, want) in [
            ("&(int?)", "i64"),
            ("&(str?)", "&str"),
            ("&mut (int?)", "i64"),
            ("&mut (str?)", "&str"),
            ("&(&str?)", "&str"),
            ("&mut ([int]?)", "&[i64]"),
        ] {
            for value in ["p", "&p", "&mut p"] {
                let src = format!(
                    "fn f(o: {ty}) {{\n    let mut p = o\n    let q = {value} else {{ return }}\n    print(q)\n}}\nfn main() {{}}\n"
                );
                let vars = compare(&src).unwrap_or_else(|| panic!("{src} has to compile"));
                let (_, ours, real) = vars.iter().find(|v| v.0 == "q").expect("the variable");
                assert_eq!(&in_compiler(ours), real, "{value} of {ty}");
                assert_eq!(real, want, "{value} of {ty}");
            }
        }
    }

    /// The types of function values and of their calls are the ones in the compiler.
    #[test]
    fn function_values_match_the_compiler() {
        let in_compiler = |ty: &Ty| read(&in_compiler(ty));
        let vars = compare(FUNCTIONS).expect("compiles");
        let mut functions = 0;
        for (name, ours, real) in &vars {
            functions += usize::from(real.contains("fn("));
            assert_eq!(in_compiler(ours), read(real), "`{name}`: {ours} and {real}");
        }
        assert_eq!((vars.len(), functions), (68, 18));
        for (at, ours, real) in compare_calls(FUNCTIONS).expect("compiles") {
            assert_eq!(ours, real, "{}", &FUNCTIONS[at..at + 20]);
        }
    }

    /// `x.all[at](1)` is an index if `all` is a field, whatever `x` is. Elsewhere, there is a method
    /// with the same name that takes types.
    #[test]
    fn brackets_after_any_value() {
        const TYPES: &str = "struct Many {
    all: [fn(int) -> int]
    inner: [Many]

    fn me(&self) -> &Many { return self }
}
struct Keyed { all: [str: fn(int) -> int] }
struct Both {
    all: [fn(int) -> int]

    fn all[U](&self, _to: U) -> bool { return true }
}
struct Box[T] {
    val: T

    fn all[U](&self, _to: U) -> int { return 1 }

    fn make[U](_from: U) -> int { return 1 }
}
fn double(n: int) -> int { return n * 2 }
fn get_many() -> Many { return Many(all: [double], inner: []) }
fn try_many() -> Many fails str { return get_many() }
fn get_box() -> Box[bool] { return Box(val: true) }
fn run[T](h: &T) -> int {
    let index = 0
    return h.all[index](2)
}
fn find[T](h: &T) -> int {
    let index = str(\"a\")
    return h.all[&index](2)
}
fn nested[T](h: &T) -> int {
    let index = [0]
    let i = 0
    return h.all[index[i]](2)
}
";
        for (call, others) in [
            ("m.all[at](2)", 0),
            ("p.all[at](2)", 0),
            ("(*p).all[at](2)", 0),
            ("get_many().all[at](2)", 0),
            ("(at == 0 ? get_many() : get_many()).all[at](2)", 1),
            ("(try_many() else get_many()).all[at](2)", 0),
            ("m.inner[at].all[at](2)", 1),
            ("m.me().all[at](2)", 0),
            ("[get_many()][at].all[at](2)", 1),
            ("k.all[&key](at)", 0),
            ("run(p) + at", 0),
            ("find(&k) + at", 0),
            ("nested(p) + at", 0),
            // These hold types.
            ("get_box().all[bool](true) + at", 0),
            ("Box(val: 1).all[bool](true) + at", 0),
            ("(at == 0 ? get_box() : get_box()).all[bool](true)", 0),
            ("(at == 0 ? &both : &both).all[bool](true)", 0),
            ("Box[int].make[bool](true) + at", 0),
        ] {
            let src = format!(
                "{TYPES}fn main() {{\n    let at = 0\n    let m = get_many()\n    let p = &m\n    let key = str(\"a\")\n    let k = Keyed(all: [str(\"a\"): double])\n    let both = Both(all: [double])\n    let d = {call}\n    print(d, both.all.len(), p.all.len(), key, k.all.len())\n}}\n"
            );
            let vars = compare(&src).unwrap_or_else(|| panic!("{call} has to compile"));
            let (_, ty, real) = vars.iter().find(|v| v.0 == "d").expect("the variable");
            assert_eq!(in_compiler(ty), *real, "{call}");
            let program = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
            let analysis = Analysis::new(&program);
            // Not every function is called each time.
            let mut lints = analysis.lints.iter();
            let found = lints.find(|l| l.rule != "unused-function");
            assert_eq!(found, None, "{call}");
            let uses = |name: &str| {
                let found = analysis.symbols.iter().filter(|s| s.name == name);
                found.map(|s| s.uses.len()).collect::<Vec<_>>()
            };
            assert_eq!(uses("at"), [others + 1], "{call}");
            assert_eq!(uses("index"), [1, 1, 1], "{call}");
        }
        // A misspelled index isn't a type that is missing.
        let src = format!(
            "{TYPES}fn main() {{\n    let count = 0\n    print(get_many().all[cuont](2), count)\n}}\n"
        );
        let program = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
        let lints = Analysis::new(&program).lints;
        let found = lints.iter().find(|l| l.severity == Severity::Error);
        let help = found.and_then(|l| l.help.as_deref());
        assert_eq!(help, Some("did you mean `count`?"), "{found:?}");
    }

    #[test]
    fn the_help_for_a_forgotten_error_names_the_other_form() {
        const HANDLE: &str = "add `else err { ... }` to handle the ";
        for (body, want) in [
            ("let t = str.from_utf8(b)\n    print(t)", "`[u8]`, or borrow the list with `&` to get a `str?`"),
            ("print(str.from_utf8(b).len())", "`[u8]`, or borrow the list with `&` to get a `str?`"),
            ("print(open(b))", "`str`"),
        ] {
            let src = format!("fn open(b: [u8]) -> int fails str {{ fail str(\"no\") }}\nfn main() {{\n    let b = [97u8]\n    {body}\n}}\n");
            let program = parser::parse(&lexer::lex(&src).expect(body)).expect(body);
            let lints = Analysis::new(&program).lints;
            let found = lints.iter().find(|l| l.rule == "unhandled-error").expect(body);
            assert_eq!(found.help.as_deref(), Some(&*format!("{HANDLE}{want}")), "{body}");
        }
        let src = "fn text(b: [u8]) -> str fails [u8] {\n    let t = str.from_utf8(b)\n    return str(\"a\")\n}\n";
        let program = parser::parse(&lexer::lex(src).expect("lexes")).expect("parses");
        let lints = Analysis::new(&program).lints;
        let found = lints.iter().find(|l| l.rule == "unhandled-error").expect("the error");
        let want = format!("{HANDLE}`[u8]`, or put `try` before the call to pass it on");
        assert_eq!(found.help.as_deref(), Some(&*want));
    }

    #[test]
    fn wrong_calls_of_function_values() {
        const TYPES: &str = "struct R {\n    f: fn(int) -> int\n    o: (fn(int) -> int)?\n    n: int\n}\nfn double(n: int) -> int { return n * 2 }\n";
        let found = |body: &str| {
            let src = format!("{TYPES}fn main(r: &R, g: fn(int) -> int) {{ print(g(1), {body}) }}");
            let program = parser::parse(&lexer::lex(&src).expect(body)).expect(body);
            let lints = Analysis::new(&program).lints.into_iter();
            let errors = lints.filter(|l| l.severity == Severity::Error);
            errors.map(|l| (l.rule, l.message)).collect::<Vec<_>>()
        };
        for right in ["g(2)", "r.f(1)", "(r.o else double)(1)", "double(g(1))"] {
            assert_eq!(found(right), [], "{right}");
        }
        for (wrong, rule, message) in [
            (
                "g(1, 2)",
                "wrong-arguments",
                "this function takes 1 value, but this gives it 2",
            ),
            (
                "r.f()",
                "wrong-arguments",
                "this function takes 1 value, but this gives it 0",
            ),
            (
                "g(n: 1)",
                "wrong-arguments",
                "the arguments of a function value have no names",
            ),
            (
                "r.o(1)",
                "unhandled-none",
                "this could be `none`, so it can't be called yet",
            ),
            (
                "r(1)",
                "not-a-function",
                "`r` is a variable of type `&R` here, so it can't be called",
            ),
            (
                "g(1)(2)",
                "not-a-function",
                "this is a value of type `int`, so it can't be called",
            ),
        ] {
            assert_eq!(found(wrong), [(rule, message.to_string())], "{wrong}");
        }
    }

    /// A function that is only named is used, and so is a parameter that is only called.
    #[test]
    fn function_values_count_as_used() {
        let src = "struct S {\n    f: fn(int) -> int\n\n    fn new() -> S { return S(f: named) }\n}\nfn named(n: int) -> int { return n }\nfn not(n: int) -> int { return n }\nfn run(f: fn(int) -> int, g: fn(int) -> int) -> int { return f(1) }\nfn main() {\n    let make = S.new\n    print(run(make().f, named))\n}\n";
        let program = parser::parse(&lexer::lex(src).expect("tokens")).expect("parses");
        let lints = Analysis::new(&program).lints;
        let found: Vec<_> = lints.iter().map(|l| (l.rule, l.message.as_str())).collect();
        assert_eq!(
            found,
            [
                ("unused-function", "`not` is never called"),
                ("unused-parameter", "`g` is never used")
            ]
        );
    }

    /// A key made in a call, behind a `&`: its texts are `str` there, because the map has such keys.
    const BEHIND_A_POINTER: &str = r#"struct Pair[A, B] { a: A, b: B }

struct Counter[K] {
    count: [K: int]

    fn of(&self, key: &K) -> int { return self.count.get(*key).copy() else 0 }
}

fn look(pair: &Pair[str, u8], maybe: (&Pair[u8, i8])?) { print(pair.a, pair.b, maybe == none) }

fn main() {
    let names: Counter[Pair[str, int]] = Counter(count: [Pair(a: "even", b: 0): 1])
    print(names.of(&Pair(a: "odd", b: 0)), names.of(&Pair(a: "even", b: 0)))
    look(&Pair(a: "a", b: 1), &Pair(a: 1, b: 2))
    let known = Pair(a: "x", b: 1)
    let own: Counter[Pair[&str, int]] = Counter(count: [known.copy(): 2])
    print(own.of(&known), own.of(&Pair(a: "x", b: 1)))
    let mut ages: [Pair[str, u8]: int] = [Pair(a: "a", b: 1): 1]
    print(ages.contains(&Pair(a: "a", b: 1)), ages[&Pair(a: "a", b: 1)], ages.get(&Pair(a: "b", b: 1)) == none)
    print(ages.remove(&Pair(a: "a", b: 1)), ages.len())
}
"#;

    /// Generic calls in every place where the type of the result can be expected.
    pub(crate) const EXPECTED: &str = r#"struct Box[T] {
    val: T?

    fn new() -> Box[T] { return Box(val: none) }

    fn swap_in(&mut self from v, v: T) { self.val = v }

    fn with[U](&self, u: U) -> Pair[U, U] from u { return Pair(a: id(u), b: u) }
}

struct Pair[A, B] { a: A, b: B }

struct Row { small: u8, part: f32, box: Box[i16] }

enum Tree[K] {
    Empty
    Leaf(key: K)
    Node(left: Tree[K], right: Tree[K])
}

fn id[T](x: T) -> T { return x }

fn wrap[T](v: T?) -> Box[T] { return Box(val: v) }

fn never[T]() -> T { while true {} }

fn both[T](a: T, b: T) -> T { return a == b ? a : b }

fn small() -> u8 { return id(1) }

fn maybe(n: int) -> i32? {
    if n > 1 { return id(n as i32) }
    return none
}

fn risky(n: int) -> u16 fails i8 {
    if n > 1 { fail id(2) }
    return id(3)
}

fn risky_id[T](x: T) -> T fails &str { return x }

fn risky_all[T](x: T) -> [T] fails &str { return [x] }

fn maybe_all[T](x: T) -> [T]? { return [x] }

fn risky_new[T]() -> Box[T] fails &str { return Box.new() }

fn maybe_new[T]() -> Box[T]? fails &str { return Box.new() }

fn takes(a: u8, b: Box[i16], c: [f32]) -> usize { return c.len() + (a as usize) }

fn named(first: i8, second: u16) -> int { return (first as int) + (second as int) }

fn grow[T](xs: &mut [T] from x, x: T) { xs.push(id(x)) }

fn listed[T](x: T, ns: &[int]) -> [T] {
    print(ns)
    return [x]
}

fn passed() -> int fails &str {
    let a = risky_id(small()) else id(2)
    let b: int = try risky_id(3)
    let c: [u8] = risky_all(3) else { return b }
    let d: [f32] = try risky_all(0.5)
    let e: [i16] = maybe_all(4) else [id(1)]
    let f: int? = risky_id(5) else { return 1 }
    let g: Box[str] = risky_new() else err { fail err }
    let h: Box[i8] = (try maybe_new()) else wrap(1)
    let i: Box[u16]? = try risky_new()
    let j = [small(), try risky_id(1), risky_id(2) else 3]
    print(c, d, e, f, g.val, h.val, i.is_none(), j)
    return (a as int) + b
}

fn branches(n: int) {
    let a = if n > 1 { small() } else { id(2) }
    let b = when n {
        0 { return }
        1 { small() }
        _ { id(2) }
    }
    let c = when n {
        0 { none }
        1 { small() }
        _ { id(2) }
    }
    let d = when n {
        0 { small() }
        1 { none }
        _ { id(2) }
    }
    let e = if n > 1 { return } else { id(2) }
    let f = if n > 1 { none } else { id(2) }
    let g = if n > 1 { small() } else { if n > 2 { id(1) } else { id(2) } }
    if n > 1 { small() } else { id(2) }
    when n {
        1 { small() }
        _ { id(2) }
    }
    if n > 1 && id(true) { print(a, b, c else 0, d else 0, e, f else 0, g) }
}

fn main() {
    branches(5)
    let mut a: i16 = id(1)
    a = id(2)
    a += id(3)
    let b: f32 = -id(1.5)
    let mut text = str("")
    text.push(char.from(id(65)) else 'b')
    print(text.byte(id(0)), text.slice(id(0), id(1)))
    if text.is_empty() {
        text.push(never())
        text.push_str(never())
        print(text.contains(never()), text.replace(never(), never()))
        print(text.byte(never()), text.slice(never(), never()))
    }
    let c: u8 = id(1) + id(2) * 2
    let d = a + id(4)
    let e = [small(), id(5)]
    let f: [u8] = [id(1), id(2)]
    let g: [[i8]] = [[id(1)], []]
    let h: [u16; 2] = [id(1), id(2)]
    let i: [i8; 3] = [id(7); 3]
    let fixed: [int; 2] = [1, 2]
    let mut count = 1
    let counts: [&int] = listed(&mut count, &fixed)
    print(counts, fixed[id(0)..id(1)], fixed[..id(1)], h[h.len() - id(1)..id(h.len())])
    print(f.slice(id(0), id(1)), fixed.slice(id(0), id(1)), f[1..].get(id(0)))
    print(id(f[1..]), id(&fixed), listed(fixed[1..], fixed[..id(1)]))
    let j: [u8: i32] = [id(1): id(2)]
    let k = ["a": small(), "b": id(9)]
    let l: i16 = c > 1 ? id(1) : id(2)
    let m = c > 1 ? small() : id(2)
    let n: u8 = if c > 2 { id(1) } else { id(2) }
    let o: i8 = when c {
        1 { id(1) }
        _ { id(2) }
    }
    let p = maybe(1) else id(3)
    let q = risky(1) else id(4)
    let r = Row(small: id(1), part: id(2.5), box: wrap(3))
    let s = Row(part: id(2.5), box: Box(val: id(4)), small: id(1))
    let t: Pair[u8, Box[i8]] = Pair(a: id(1), b: wrap(id(2)))
    let u: Tree[u8] = Tree.Node(Tree.Leaf(id(1)), Tree.Node(Tree.Empty, Tree.Leaf(3)))
    let v = takes(id(1), Box.new(), [id(1.0)])
    let w = named(first: id(1), second: id(2))
    let mut x: [u8] = []
    x.push(id(1))
    grow(&mut x, id(2))
    let y = x[id(0)] == id(1)
    let z = j[id(1)] + id(2)
    let mut aa: Box[u16] = Box.new()
    aa.swap_in(id(3))
    aa.val = id(4)
    let ab = aa.with(id(5))
    let ac: Pair[i8, i8] = aa.with(id(5))
    let ad = both(id(1), c)
    let ae = both(id(1), id(2))
    let af: u8? = id(1)
    let ag: u8? = id(id(none))
    let ah = id(id(1)) as u8
    let ak = x.get(id(0)) else { return }
    let al: Box[&[u8]] = wrap(&x)
    for q in 0..id(3) { print(q) }
    for q in c..id(3) { print(q) }
    if small() < id(3) && id(4) > 3 { print(id(1), id(2.5)) }
    let am = passed() else 0
    let mut an: [u8] = []
    an.insert(id(0), id(1))
    an.append([id(2)])
    an.append(id([3]))
    an.truncate(id(2))
    let ao = an.remove(id(0)) else id(1)
    let ap = replace(&mut an[id(0)], id(4))
    let aq = replace(&mut an, [id(5)])
    let ar = replace(&mut aa.val, id(none))
    let mut at: usize = 0
    let au = k.next_key(id(&mut at)) else { return }
    if at > 5 { print(k.next_key(never()).is_none()) }
    print(ao, ap, aq.len(), ar.is_some(), au)
    print(a, b, c, d, e.len(), f.len(), g.len(), h[0], i[0], j.len(), k.len(), l, m, n, o, p, q)
    print(r.small, s.small, t.a, v, w, y, z, ab.a, ac.a, ad, ae, af else 0, ag else 0, ah, ak, am)
    print(al.val.is_some())
    when u {
        Empty { print(0) }
        Leaf(key) { print(key) }
        Node(left, right) { print(1) }
    }
}
"#;

    /// Generic code where the type depends on what `T` is, so hover can't show one.
    pub(crate) const OPEN: &str = r#"struct Row {
    v: u8
    k: u8
    flag: bool
    m: [u8: int]
    l: [int]
    shape: Shape

    fn get(&self) -> u8? { return 1 }

    fn put(&mut self, k: u8) { self.k = k }
}

enum Shape { Empty, Round(size: int), Flat(wide: u8, high: u8) }

enum Other { Empty, Full(size: int) }

struct Size { size: int }

fn id[T](x: T) -> T { return x }

fn values[T](x: &T) {
    print(x.m[id(0)], x.l[id(0)], x.v == id(1), x.v < id(1))
    let a = x.v + id(1)
    let b = true ? x.v : id(1)
    let c = [x.v, 1, id(1)]
    let d = [[x.v], [id(1)]]
    let e = ["a": x.v, "b": id(1)]
    let f = [x.k: 1, id(2): 2]
    let g = x.get() else id(1)
    let h = if true { x.v } else { id(1) }
    let i = when 1 {
        0 { return }
        1 { x.v }
        _ { id(1) }
    }
    for j in x.v..id(3) { print(j) }
    print(a, b, c.len(), d.len(), e.len(), f.len(), g, h, i)
}

fn changes[T](x: &mut T) {
    x.m[id(0)] = id(1)
    x.v = id(2)
    x.v += id(1)
    x.put(id(3))
    x.put(k: id(3))
}

fn flag[T](x: &T) -> bool { return x.flag && id(true) }

fn empty[T]() -> T { return T.Empty }

fn round[T]() -> T { return T.Round(size: 1) }

fn flat[T]() -> T { return T.Flat(wide: 1, high: id(2)) }

fn is_empty[T](x: &T) -> bool {
    return when x {
        Empty { true }
        _ { false }
    }
}

fn size[T](x: &T) -> int {
    return when x {
        Round(size) { *size }
        Flat(wide, high) { (*wide + *high) as int }
        Empty { 0 }
    }
}

fn shape[T](x: &T) -> bool {
    return when x.shape {
        Empty { true }
        _ { false }
    }
}

fn main() {
    let mut row = Row(v: 1, k: 2, flag: true, m: [0: 5], l: [1], shape: Shape.Empty)
    values(&row)
    changes(&mut row)
    print(flag(&row), shape(&row), Size(size: 1).size)
    let other: Other = empty()
    print(is_empty(&empty[Shape]()), is_empty(&other), size(&round[Shape]()), size(&flat[Shape]()))
}
"#;

    const TOUR: &str = "\
struct Node {
    v: int
    next: Node?
    names: [str]
    grid: [[int; 2]; 3]
    maybe: &str?
}

enum Tree {
    Leaf(v: int, name: str, view: &str)
    Pair(a: Tree, b: Tree)
}

fn node() -> Node {
    return Node(v: 1, next: none, names: [], grid: [[0; 2]; 3], maybe: none)
}

fn walk(n: &mut Node, all: &mut [Node], words: &[&str], t: &Tree) {
    let next = n.next else { return }
    let view = n.maybe else \"none\"
    for item in all { item.v += 1 }
    for word in words { print(word) }
    for row in &n.grid { print(row[0]) }
    for row in n.grid { print(row[1]) }
    for name in &n.names { print(name) }
    for name in n.names { print(name) }
    print(next.v, view)
    when t {
        Leaf(v, name, view) { print(v, name, view) }
        Pair(left, right) {
            walk_tree(left)
            walk_tree(right)
        }
    }
}

fn walk_tree(t: &Tree) { print(t == t) }

fn main() {
    let mut n = node()
    let mut nodes = [node(), node()]
    for each in &mut nodes { each.v = 2 }
    let first = nodes[0].next else { return }
    print(first.v)
    let whole: Node? = none
    let moved = whole else { return }
    let mut slots: [int?; 2] = [1, none]
    let slot = slots[0] else 0
    slots.swap(0, 1)
    let last = nodes.pop() else { return }
    let got = nodes.get(0) else { return }
    let ages = [\"a\": 1]
    let age = ages.get(\"a\") else { return }
    let part = \"abc\".slice(0, 1) else { return }
    let taken = n.next.take() else { return }
    print(moved.v, slot, last.v, got.v, age, part, taken.v)
    for i in 0..n.names.len() { print(i) }
}
";

    pub(crate) const GENERICS: &str = "\
struct Stack[T] {
    items: [T]
    last: T?

    fn new() -> Stack[T] { return Stack[T](items: [], last: none) }

    fn push(&mut self from item, item: T) { self.items.push(item) }

    fn top(&self) -> &T? { return self.items.get(0) }

    fn count(&self) -> int {
        let mut n = 0
        for item in &self.items {
            print(item)
            n += 1
        }
        return n
    }

    fn pair[U](self, other: U) -> Pair[Stack[T], U] from self, other {
        return Pair(a: self, b: other)
    }
}

struct Pair[A, B] {
    a: A
    b: B

    fn flip(self) -> Pair[B, A] {
        let first = self.a.copy()
        return Pair(a: self.b.copy(), b: first)
    }
}

enum Tree[K, V] {
    Empty
    Leaf(key: K, value: V)
    Node(left: Tree[K, V], right: Tree[K, V])

    fn size(&self) -> int {
        return when self {
            Empty { 0 }
            Leaf(key, value) {
                print(key, value)
                1
            }
            Node(left, right) { left.size() + right.size() }
        }
    }
}

fn first[T](xs: &[T]) -> &T? {
    let found = xs.get(0) else { return none }
    return found
}

fn same[T](x: T) -> T {
    let y = x
    return y
}

fn pick[T](a: T, _b: T) -> T from a { return a }

fn main() {
    let mut s = Stack[int].new()
    s.push(1)
    let top = s.top() else { return }
    let n = s.count()
    let xs = [\"a\", \"b\"]
    let f = first(&xs) else { return }
    let g = first[&str](&xs) else { return }
    let numbers = [1.5, 2.5]
    let h = first(&numbers) else { return }
    print(top, n, f, g, h)
    let leaf = Tree[int, &str].Leaf(key: 1, value: \"x\")
    let other = Tree.Leaf(2, \"y\")
    let both = Tree.Node(leaf, other)
    print(both.size())
    when &both {
        Empty {}
        Leaf(key, value) { print(key, value) }
        Node(left, right) { print(left.size(), right.size()) }
    }
    let p = Pair(a: 1, b: str(\"text\"))
    let q = p.flip()
    let a = q.a.copy()
    let b = q.b
    print(a, b)
    let made = Stack(items: [true], last: none)
    for item in made.items { print(item) }
    let flags = made.items.get(0) else { return }
    let last = made.last else true
    print(flags, last)
    let big = made.pair[f64](2.5)
    let stack = &big.a
    let one = same(1)
    let two = same(2u8)
    let three = same[[int]]([1])
    let four = pick(1, 2u8)
    print(four)
    let grid = [Pair(a: 1, b: 2), Pair(a: 3, b: 4)]
    for cell in &grid { print(cell.a, cell.b) }
    let cell = grid[0].a
    print(stack.count(), big.b, one, two, three.len(), cell)
}
";

    /// The advice and warnings for a program, without asking the checker.
    fn found(src: &str) -> Vec<(&'static str, String)> {
        let program = parser::parse(&lexer::lex(src).expect("lexes")).expect("parses");
        let lints = Analysis::new(&program).lints;
        let text = |l: Lint| src[l.span.start..l.span.end].to_string();
        lints.into_iter().map(|l| (l.rule, text(l))).collect()
    }

    #[test]
    fn brackets_can_hold_types_or_an_index() {
        // `map` is a field here, so `i` is a variable, even though a method is called `map` too.
        let src = "struct S { map: [int] }\nstruct G {\n    fn map[U](&self, u: U) -> U { return u }\n}\n\
            fn main(s: S, g: G) {\n    let i = 0\n    print(s.map[i], g.map[int](1))\n}";
        assert_eq!(found(src), []);
        // A variable hides a type or function with the same name.
        let src = "fn first[T](x: T) -> T { return x }\nfn main() {\n    print(first[int](1))\n    \
            let first = [1]\n    let i = 0\n    print(first[i])\n}";
        assert_eq!(found(src), []);
        let src = "struct P[T] { x: T }\nfn main() { let _p = P[Nope](x: 1) }";
        assert_eq!(found(src), [("unknown-type", "Nope".into())]);
    }

    #[test]
    fn type_parameters_only_work_where_they_belong() {
        let src = "struct S[T] { x: T }\nfn f(x: T) { print(x) }\nfn main(s: S[int]) { f(s.x) }";
        assert_eq!(found(src), [("unknown-type", "T".into())]);
        let src = "struct S[T] {\n    x: T\n\n    fn f[U](&self, u: U) -> T { return self.g(u) }\n\n    \
            fn g(&self, _u: U) -> T { return self.x }\n}\nfn main(s: S[int]) { s.f(1) }";
        assert_eq!(found(src)[0], ("unknown-type", "U".into()));
        let src = "struct S[T, Q] { x: T }\nfn f[value](x: value) -> value { return x }\n\
            fn main(s: S[int, int]) { f(s.x) }";
        let rules = found(src);
        assert_eq!(
            rules,
            [
                ("unused-type-parameter", "Q".into()),
                ("naming", "value".into())
            ]
        );
    }

    #[test]
    fn when_mut_assert_and_math_match_the_compiler() {
        let src = r#"
enum Shape {
    Circle(r: float)
    Rect(w: float, h: float)
    Named(label: str, n: int)
    Point
}

fn main() {
    let mut s = Shape.Circle(2.0)
    when &mut s {
        Circle(r) { *r *= 2.0 }
        Rect(w, h) {
            *w += 1.0
            *h *= 2.0
        }
        Named(label, n) {
            label.push_str("!")
            *n += 1
        }
        Point {}
    }
    let area = when &s {
        Circle(r) { 3.14 * r * r }
        Rect(w, h) { w * h }
        Named(label, n) { (label.len() as int + n) as float }
        Point { 0.0 }
    }
    assert(area > 0.0)
    assert(area > 0.0, f"area={area}")

    let fa = (-3.5).abs()
    let fs = 9.0.sqrt()
    let ff = 2.7.floor()
    let fc = 2.1.ceil()
    let fr = 2.5.round()
    let fmn = fa.min(fs)
    let fmx = ff.max(fc)
    let f32v: f32 = -4.0
    let f32a = f32v.abs().min(2.0)

    let ia = (-7).abs()
    let imn = ia.min(3)
    let imx = ia.max(10)
    let u8v: u8 = 200
    let u8w = u8v.wrapping_add(100)
    let u8c = u8v.checked_add(100)
    let u8s = u8v.saturating_add(100)
    let i8v: i8 = -100
    let i8c = i8v.checked_sub(50)
    let i8s = i8v.saturating_mul(2)
    print(fr, fmn, fmx, f32a, imn, imx, u8w, u8c == none, u8s, i8c == none, i8s)
}
"#;
        assert_eq!(found(src), []);
        let vars = compare(src).expect("has to compile");
        for (var, ty, real) in vars {
            let ours = in_compiler(&ty);
            assert!(is_same(&ours, &real), "{var}: {ours} and {real}");
        }
    }
}
