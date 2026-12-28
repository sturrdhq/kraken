//! The whole numbers and letters that the arms of a `when` stand for, such as `7`, `'a'` or `'0'..='9'`.
//!
//! Each of them is an `Order` here: the smallest value of the type has the smallest one. So `-1` comes before `0`, and
//! the numbers of an `i128` and of a `u128` fit in the same type.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};

use crate::ast::{Literal, Pattern, fmt_pattern};
use crate::names::without_modules;
use crate::span::{Diagnostic, Span};
use crate::types::{ArmValue, ConstDef, IntType, Type, literal_value};

pub type Order = u128;

/// The first and the last number of an arm.
pub type Ends = (Order, Order);

/// Where 0 is in a type with negative numbers.
const ZERO: Order = 1 << 127;

/// The numbers between the letters that no `char` has.
pub const NO_LETTERS: Ends = (0xd800, 0xdfff);

/// The smallest and the largest value of a type, if it is one with whole numbers or letters.
pub fn all_of(ty: &Type) -> Option<Ends> {
    match ty {
        Type::Int(int) if int.is_signed() => Some((ZERO - int.max_neg_magnitude(), ZERO + int.max_unsigned())),
        Type::Int(int) => Some((0, int.max_unsigned())),
        Type::Char => Some((0, char::MAX as Order)),
        _ => None,
    }
}

/// The place of a literal among the values of `ty`. Nothing if it isn't one of them.
pub fn order_of(neg: bool, literal: &Literal, ty: &Type) -> Option<Order> {
    let (first, last) = all_of(ty)?;
    let order = match (literal, ty) {
        (Literal::Int { value, .. }, Type::Int(int)) => {
            let zero = if int.is_signed() { ZERO } else { 0 };
            if neg { zero.checked_sub(*value)? } else { zero.checked_add(*value)? }
        }
        (Literal::Char(letter), Type::Char | Type::Int(IntType::U8)) => *letter as Order,
        _ => return None,
    };
    (first <= order && order <= last).then_some(order)
}

/// The number for a `case` in C, or for `IrTerm::SwitchTag`. A large `u128` is negative here.
pub fn as_number(order: Order, ty: &Type) -> i128 {
    match ty {
        Type::Int(int) if int.is_signed() => order.wrapping_sub(ZERO) as i128,
        _ => order as i128,
    }
}

/// How a value of `ty` is written.
fn how_to_write(order: Order, ty: &Type) -> String {
    match ty {
        Type::Char => u32::try_from(order).ok().and_then(char::from_u32).map_or(String::new(), |letter| format!("{letter:?}")),
        Type::Int(int) if int.is_signed() => as_number(order, ty).to_string(),
        _ => order.to_string(),
    }
}

/// The value of one end of a range, or of an arm without a range.
pub fn one_of(pattern: &Pattern, ty: &Type, consts: &HashMap<String, ConstDef>) -> Option<Order> {
    match pattern {
        Pattern::Literal { neg, lit, .. } => order_of(*neg, lit, ty),
        _ => {
            let (neg, literal) = consts.get(pattern.constant()?)?.value.as_literal()?;
            order_of(neg, &literal, ty)
        }
    }
}

/// The values of `ty` that an arm stands for. Nothing if there are none, or if they aren't known.
pub fn ends_of(pattern: &Pattern, ty: &Type, consts: &HashMap<String, ConstDef>) -> Option<Ends> {
    let Pattern::Range { start, end, with_last, .. } = pattern else {
        let only = one_of(pattern, ty, consts)?;
        return Some((only, only));
    };
    let (start, end) = (one_of(start, ty, consts)?, one_of(end, ty, consts)?);
    let last = if *with_last { end } else { end.checked_sub(1)? };
    (start <= last).then_some((start, last))
}

/// The value of an arm. Nothing for a range without a value in it, and for the name of something else.
pub fn value_of(pattern: &Pattern, ty: &Type, consts: &HashMap<String, ConstDef>) -> Option<ArmValue> {
    if let Some(ends) = ends_of(pattern, ty, consts) {
        return Some(ArmValue::Numbers(ends, shown(pattern, consts)));
    }
    match pattern {
        Pattern::Literal { neg, lit, .. } => Some(ArmValue::Known(literal_value(*neg, lit), None)),
        _ => {
            let constant = consts.get(pattern.constant()?)?;
            let (neg, literal) = constant.value.as_literal()?;
            Some(ArmValue::Known(literal_value(neg, &literal), Some(without_modules(&constant.name))))
        }
    }
}

/// How an arm is written in a message.
pub fn shown(pattern: &Pattern, consts: &HashMap<String, ConstDef>) -> String {
    match pattern {
        Pattern::Range { start, end, with_last, .. } => {
            let dots = if *with_last { "..=" } else { ".." };
            format!("{}{dots}{}", shown(start, consts), shown(end, consts))
        }
        Pattern::Literal { neg, lit, .. } => literal_value(*neg, lit),
        _ => match pattern.constant().and_then(|name| consts.get(name)) {
            Some(constant) => without_modules(&constant.name),
            None => fmt_pattern(pattern),
        },
    }
}

/// The arms of a `when` so far, unless it is about an enum.
#[derive(Default)]
pub struct Seen {
    /// The first arm with each value, without the whole numbers and letters.
    first: HashMap<String, Span>,
    /// The arms with whole numbers or letters.
    numbers: Vec<(Ends, Span)>,
    covered: Covered,
}

impl Seen {
    /// Adds an arm of a `when` over a `ty`. Gives an error if it never runs, because the arms before it have all of its
    /// values.
    pub fn add(&mut self, value: &ArmValue, ty: &Type, span: Span) -> Option<Diagnostic> {
        let (ends, written) = match value {
            ArmValue::InC(_) => return None,
            ArmValue::Known(value, name) => {
                return match self.first.entry(value.clone()) {
                    Entry::Occupied(first) => Some(duplicate_arm(value, name.as_deref(), span, *first.get())),
                    Entry::Vacant(first) => {
                        first.insert(span);
                        None
                    }
                };
            }
            ArmValue::Numbers(ends, written) => (*ends, written),
        };
        let is_new = !self.covered.add(ends, span).is_empty();
        let found = (!is_new).then(|| {
            let same = self.numbers.iter().find(|(other, _)| *other == ends && ends.0 == ends.1);
            let Some((_, first)) = same else { return covered_arm(written, span, &self.covered.arms_in(ends)) };
            let value = how_to_write(ends.0, ty);
            duplicate_arm(&value, Some(&**written).filter(|name| *name != value), span, *first)
        });
        self.numbers.push((ends, span));
        found
    }

    pub fn has_none(&self) -> bool {
        self.first.contains_key("none")
    }

    /// Whether every value of `ty` is in one of the arms, if they are about whole numbers or letters.
    pub fn has_all_of(&self, ty: &Type) -> bool {
        self.covered.is_all(ty)
    }

    /// The values of `ty` that no arm has, if there are only a few of them: `101` and `200..=255`.
    pub fn few_missing(&self, ty: &Type, is_none_missing: bool) -> Option<Vec<String>> {
        let missing: Vec<Ends> = self.covered.missing(ty);
        let is_few = missing.len() < 4 && missing.iter().all(|(first, last)| last - first < 256);
        let one = |&(first, last): &Ends| match first == last {
            true => how_to_write(first, ty),
            false => format!("{}..={}", how_to_write(first, ty), how_to_write(last, ty)),
        };
        let none = is_none_missing.then(|| "none".to_string());
        (is_few && !self.numbers.is_empty()).then(|| missing.iter().map(one).chain(none).collect())
    }
}

/// The error for a second arm with the same value. `name` is there if it is written in another way.
fn duplicate_arm(value: &str, name: Option<&str>, span: Span, first: Span) -> Diagnostic {
    let message = match name {
        Some(name) => format!("duplicate `when` arm: `{name}` is `{value}`, and so is an earlier arm"),
        None => format!("duplicate `when` arm for `{value}`"),
    };
    Diagnostic::error(message, span).with_code("duplicate").with_label(first, "first arm here")
}

/// The error for an arm whose numbers are all in the arms at `earlier`.
fn covered_arm(written: &str, span: Span, earlier: &[Span]) -> Diagnostic {
    let (arms, this) = match earlier {
        [_] => ("an earlier arm already covers", "this arm"),
        _ => ("earlier arms already cover", "one of them"),
    };
    let found = Diagnostic::error(format!("{arms} `{written}`, so this one never runs"), span).with_code("duplicate");
    earlier.iter().take(3).fold(found, |found, arm| found.with_label(*arm, this))
}

/// What the arms so far stand for.
#[derive(Default)]
pub struct Covered {
    /// The first number of each part, with its last one and the place of its arm. No two of them have a number in common.
    parts: BTreeMap<Order, (Order, Span)>,
}

impl Covered {
    /// Adds an arm, and gives the parts of it that no earlier arm has.
    pub fn add(&mut self, (first, last): Ends, arm: Span) -> Vec<Ends> {
        let mut new = Vec::new();
        let mut at = Some(first);
        for (&start, &(end, _)) in self.around((first, last)) {
            if let Some(at) = at
                && at < start
            {
                new.push((at, start - 1));
            }
            at = end.checked_add(1);
        }
        if let Some(at) = at
            && at <= last
        {
            new.push((at, last));
        }
        self.parts.extend(new.iter().map(|&(start, end)| (start, (end, arm))));
        new
    }

    /// The places of the arms that have a number in common with this one, in the order of their numbers.
    pub fn arms_in(&self, ends: Ends) -> Vec<Span> {
        let mut arms: Vec<Span> = Vec::new();
        for (_, (_, arm)) in self.around(ends) {
            if !arms.contains(arm) {
                arms.push(*arm);
            }
        }
        arms
    }

    /// Whether every value of `ty` is in one of the arms.
    pub fn is_all(&self, ty: &Type) -> bool {
        all_of(ty).is_some() && self.missing(ty).is_empty()
    }

    /// The first values of `ty` that are in none of the arms, in up to four parts.
    fn missing(&self, ty: &Type) -> Vec<Ends> {
        let Some((first, last)) = all_of(ty) else { return Vec::new() };
        let mut missing = Vec::new();
        let mut at = Some(first);
        for (&start, &(end, _)) in &self.parts {
            missing.extend(at.filter(|at| *at < start).map(|at| (at, start - 1)));
            at = end.checked_add(1);
            if missing.len() == 4 {
                return missing;
            }
        }
        missing.extend(at.filter(|at| *at <= last).map(|at| (at, last)));
        if *ty == Type::Char {
            let is_letter = |order: Order| !(NO_LETTERS.0..=NO_LETTERS.1).contains(&order);
            for (first, last) in &mut missing {
                *first = if is_letter(*first) { *first } else { NO_LETTERS.1 + 1 };
                *last = if is_letter(*last) { *last } else { NO_LETTERS.0 - 1 };
            }
            missing.retain(|(first, last)| first <= last);
        }
        missing
    }

    fn around(&self, (first, last): Ends) -> impl Iterator<Item = (&Order, &(Order, Span))> {
        let before = self.parts.range(..=first).next_back().filter(|(_, (end, _))| *end >= first);
        let from = before.map_or(first, |(&start, _)| start);
        self.parts.range(from..=last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arm(number: usize) -> Span {
        Span::new(number, number + 1)
    }

    #[test]
    fn parts_that_no_earlier_arm_has() {
        let mut covered = Covered::default();
        assert_eq!(covered.add((3, 5), arm(1)), [(3, 5)]);
        assert_eq!(covered.add((4, 4), arm(2)), []);
        assert_eq!(covered.add((0, 9), arm(3)), [(0, 2), (6, 9)]);
        assert_eq!(covered.add((2, 7), arm(4)), []);
        assert_eq!(covered.add((9, 12), arm(5)), [(10, 12)]);
        assert_eq!(covered.arms_in((2, 6)), [arm(3), arm(1)]);
        assert_eq!(covered.arms_in((13, 20)), []);
        assert_eq!(covered.add((Order::MAX - 1, Order::MAX), arm(6)), [(Order::MAX - 1, Order::MAX)]);
        assert_eq!(covered.add((13, Order::MAX), arm(7)), [(13, Order::MAX - 2)]);
        assert!(covered.is_all(&Type::Int(IntType::U128)));
    }

    #[test]
    fn all_values_of_a_type() {
        for int in [IntType::U8, IntType::I8, IntType::I64, IntType::I128, IntType::U128] {
            let ty = Type::Int(int);
            let (first, last) = all_of(&ty).unwrap();
            let mut covered = Covered::default();
            covered.add((first, first + 9), arm(1));
            covered.add((first + 11, last), arm(2));
            assert_eq!(covered.missing(&ty), [(first + 10, first + 10)], "{int:?}");
            covered.add((first + 10, first + 10), arm(3));
            assert!(covered.is_all(&ty), "{int:?}");
        }
        let mut letters = Covered::default();
        letters.add((0, 0xd7ff), arm(1));
        assert_eq!(letters.missing(&Type::Char), [(0xe000, char::MAX as Order)]);
        letters.add((0xe000, char::MAX as Order), arm(2));
        assert!(letters.is_all(&Type::Char));
    }

    #[test]
    fn numbers_for_c() {
        let int = |value, neg, ty| {
            let ty = Type::Int(ty);
            order_of(neg, &Literal::Int { value, suffix: None }, &ty).map(|order| as_number(order, &ty))
        };
        assert_eq!(int(1, true, IntType::I8), Some(-1));
        assert_eq!(int(128, true, IntType::I8), Some(-128));
        assert_eq!(int(128, false, IntType::I8), None);
        assert_eq!(int(1 << 127, true, IntType::I128), Some(i128::MIN));
        assert_eq!(int(255, false, IntType::U8), Some(255));
        assert_eq!(int(1, true, IntType::U8), None);
        assert_eq!(int(u128::MAX, false, IntType::U128), Some(-1));
    }
}
