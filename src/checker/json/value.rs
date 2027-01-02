//! A value of any type as a `Json`: the bodies of `take_value`, `copy_value` and `name_of` in `std/json`, which `short_json`
//! needs.
//!
//! For `User`, `take_value` takes the fields out of the user, one after the other, and `copy_value` reads them. Which fields
//! and variants there are, and what they are called, comes from the same place as for `json.stringify`. So both give the same.

use super::super::short_json::Given;
use super::*;

fn json() -> Type {
    Type::Enum(JSON.to_string())
}

/// A name and a value in an object.
fn a_member() -> Type {
    Type::Struct("std/json::Member".to_string())
}

impl Code<'_> {
    /// An expression that makes a `Json` of the value at `place`. If that is its `own`, the value goes away with it. `depth`
    /// is how many levels further inside it is.
    fn value(&mut self, ty: &Type, place: &str, is_own: bool, depth: usize) -> String {
        if let Type::Struct(name) | Type::Enum(name) = ty
            && let Some(Own::By(half, Shape::Value(of))) = own(self.registry, name, Way::Write)
            && !contains_itself(self.registry, name)
        {
            let own = self.own(half);
            return self.value(&of, &format!("{place}.{own}()"), true, depth);
        }
        match ty {
            Type::Ref { inner, .. } => self.value(inner, &format!("(*{place})"), false, depth),
            Type::Str if is_own => format!("text_of({place})"),
            Type::Str | Type::StrView => format!("text_of({place}.copy())"),
            Type::Enum(_) if is_json(ty) && is_own => place.to_string(),
            Type::Enum(_) if is_json(ty) => format!("{place}.copy()"),
            _ => match Given::of(ty) {
                Some(given) => given.text(place),
                None => {
                    let of = self.ty(ty);
                    let (function, sign) = if is_own { ("take_value", "") } else { ("copy_value", "&") };
                    format!("{function}[{of}]({sign}{place}, level + {depth})")
                }
            },
        }
    }

    /// An expression with the text that the key at `place` is as a name.
    pub(super) fn name(&mut self, key: &Type, place: &str, is_own: bool) -> String {
        match key {
            Type::Ref { inner, .. } => self.name(inner, &format!("(*{place})"), false),
            Type::Str if is_own => place.to_string(),
            Type::Str | Type::StrView => format!("{place}.copy()"),
            Type::Struct(name) | Type::Enum(name) => match own(self.registry, name, Way::Write) {
                Some(Own::By(half, Shape::Value(text))) => {
                    let own = self.own(half);
                    self.name(&text, &format!("{place}.{own}()"), true)
                }
                _ => self.name_of_variant(name, place),
            },
            _ => format!("f\"{{{place}}}\""),
        }
    }

    /// The name in JSON of the variant at `place`, for an enum that is only names.
    fn name_of_variant(&mut self, name: &str, place: &str) -> String {
        let arms = variants(self.registry, name).iter().map(|one| format!("{ARM}{} {{ {} }}", one.declared, literal(one.name))).collect::<Vec<_>>();
        format!("when {place} {{ {} }}", arms.join(" "))
    }

    /// The whole body. `value` is a `ty`, or a pointer to one if it isn't its `own`.
    pub(super) fn value_whole(&mut self, ty: &Type, is_own: bool) {
        if let Type::Struct(name) | Type::Enum(name) = ty
            && !is_json(ty)
        {
            if contains_itself(self.registry, name) {
                self.line(&format!("if level > {MOST_LEVELS} {{ too_deep() }}"));
            }
            if let Some(Own::By(half, shape)) = own(self.registry, name, Way::Write) {
                let own = self.own(half);
                return self.value_own(&own, &shape);
            }
        }
        // All of a value has to be there when it closes. And in a debug build, taking a large enum apart needs so much of the
        // stack that there is no room for thousands of them inside each other.
        if is_own
            && let Type::Struct(name) | Type::Enum(name) = ty
            && (self.registry.closes_itself(name) || is_split(&variants(self.registry, name)) && contains_itself(self.registry, name))
        {
            let of = self.ty(ty);
            return self.line(&format!("return copy_value[{of}](&value, level)"));
        }
        match ty {
            Type::Struct(name) => self.value_struct(name, is_own),
            Type::Enum(name) if !is_json(ty) => self.value_enum(name, is_own),
            Type::List(inner) if is_own && matches!(&**inner, Type::Enum(_)) && is_json(inner) => self.line("return array_of(value)"),
            Type::List(inner) if is_own && !self.registry.is_auto_copy(inner) => {
                // `pop` takes the last one.
                self.line("let mut rest = value\nrest.reverse()");
                self.list_of(&json(), "rest.len()");
                self.line("while true {\nlet item = rest.pop() else { break }");
                let item = self.value(inner, "item", true, 1);
                self.line(&format!("all.push({item})\n}}\nreturn array_of(all)"));
            }
            Type::List(inner) | Type::Array(inner, _) => {
                self.list_of(&json(), "value.len()");
                self.line(if is_own { "for item in &value {" } else { "for item in value {" });
                let item = self.value(inner, "(*item)", false, 1);
                self.line(&format!("all.push({item})\n}}\nreturn array_of(all)"));
            }
            Type::Map(key, inner) => {
                self.list_of(&a_member(), "value.len()");
                self.line(if is_own { "for key, item in &value {" } else { "for key, item in value {" });
                let name = self.name(key, "(*key)", false);
                let item = self.value(inner, "(*item)", false, 1);
                self.line(&format!("all.push(member_of({name}, {item}))\n}}\nreturn object_of(all)"));
            }
            Type::Optional(inner) => {
                self.line("if let found = value {");
                let found = self.value(inner, if is_own { "found" } else { "(*found)" }, is_own, 0);
                self.line(&format!("return {found}\n}}\nreturn null_of()"));
            }
            _ => {
                let value = self.value(ty, if is_own { "value" } else { "(*value)" }, is_own, 0);
                self.line(&format!("return {value}"));
            }
        }
    }

    /// Starts the list `all` with room for `count` values of the type `ty`.
    fn list_of(&mut self, ty: &Type, count: &str) {
        let of = self.ty(ty);
        self.line(&format!("let mut all: [{of}] = []"));
        if count != "0" {
            self.line(&format!("all.reserve({count})"));
        }
    }

    /// A type with its own `encode`.
    fn value_own(&mut self, own: &str, shape: &Shape) {
        match shape {
            Shape::Value(ty) => {
                let value = self.value(ty, &format!("value.{own}()"), true, 0);
                self.line(&format!("return {value}"));
            }
            Shape::Items(ty) => {
                self.line(&format!("let given = value.{own}()"));
                self.list_of(&json(), "0");
                self.line("for item in given.values {");
                let item = self.value(ty, "item", true, 1);
                self.line(&format!("all.push({item})\n}}\nreturn array_of(all)"));
            }
            Shape::Members { key, value, each } => {
                self.line(&format!("let given = value.{own}()"));
                self.list_of(&a_member(), "0");
                let is_map = *each == EachMember::Two;
                self.line(if is_map { "for key, item in given.values {" } else { "for item in given.values {" });
                let (name, place) = if is_map { ("key", "item") } else { ("item.key", "item.value") };
                let is_own = *each != EachMember::Struct { is_pointer: true };
                let name = self.name(key, name, is_own);
                let value = self.value(value, place, is_own, 1);
                self.line(&format!("all.push(member_of({name}, {value}))\n}}\nreturn object_of(all)"));
            }
        }
    }

    fn value_struct(&mut self, name: &str, is_own: bool) {
        let mut fields = members(self.registry, name);
        fields.retain(|member| !member.is_omitted);
        if fields.iter().all(|member| member.leave_out == LeaveOut::Never) {
            let all: Vec<String> = fields.iter().map(|member| self.member(member.name, member.ty, &format!("value.{}", member.field), is_own)).collect();
            return self.line(&format!("return object_of([{}])", all.join(", ")));
        }
        self.list_of(&a_member(), &fields.len().to_string());
        for member in &fields {
            let place = format!("value.{}", member.field);
            if member.leave_out == LeaveOut::Never {
                let one = self.member(member.name, member.ty, &place, is_own);
                self.line(&format!("all.push({one})"));
            } else {
                self.value_if(member, place, is_own);
            }
        }
        self.line("return object_of(all)");
    }

    fn member(&mut self, name: &str, ty: &Type, place: &str, is_own: bool) -> String {
        let value = self.value(ty, place, is_own, 1);
        format!("member_of({}, {value})", literal(name))
    }

    /// Adds the field at `place` if it isn't left out.
    fn value_if(&mut self, member: &Member, mut place: String, mut is_own: bool) {
        let mut ty = member.ty;
        let mut open = 0;
        if is_own {
            // Only a variable gives away what is in an optional.
            let name = self.new_name();
            self.line(&format!("let {name} = {place}"));
            place = name;
        }
        loop {
            match ty {
                Type::Ref { inner, .. } => (place, ty, is_own) = (format!("(*{place})"), &**inner, false),
                Type::Optional(inner) => {
                    let name = self.new_name();
                    self.line(&format!("if let {name} = {}{place} {{", if is_own { "" } else { "&" }));
                    (place, ty) = (if is_own { name } else { format!("(*{name})") }, &**inner);
                    open += 1;
                }
                _ => break,
            }
        }
        if member.leave_out == LeaveOut::IfEmpty && can_be_empty(self.registry, ty, member.module) {
            let is_empty = if is_json(ty) { format!("is_blank(&{place})") } else { format!("{place}.is_empty()") };
            self.line(&format!("if !{is_empty} {{"));
            open += 1;
        }
        let one = self.member(member.name, ty, &place, is_own);
        self.line(&format!("all.push({one})"));
        self.line(&"}\n".repeat(open));
    }

    fn value_enum(&mut self, name: &str, is_own: bool) {
        if is_only_names(self.registry, name) {
            let name = self.name_of_variant(name, "value");
            return self.line(&format!("return text_of({name})"));
        }
        self.line("when value {");
        for variant in &variants(self.registry, name) {
            let names: Vec<String> = variant.places.iter().map(|&(member, i)| place(member, i)).collect();
            let values = if names.is_empty() { String::new() } else { format!("({})", names.join(", ")) };
            let at = |i: usize, j: usize| if is_own { place(i, j) } else { format!("(*{})", place(i, j)) };
            let mut all = vec![format!("member_of({}, text_of({}))", literal(TYPE), literal(variant.name))];
            for (i, member) in variant.members.iter().enumerate() {
                if !member.is_list() {
                    all.push(self.member(member.name, member.ty, &at(i, 0), is_own));
                    continue;
                }
                let items: Vec<String> = member.types().enumerate().map(|(j, ty)| self.value(ty, &at(i, j), is_own, 2)).collect();
                all.push(format!("member_of({}, array_of([{}]))", literal(member.name), items.join(", ")));
            }
            self.line(&format!("{ARM}{}{values} {{ return object_of([{}]) }}", variant.declared, all.join(", ")));
        }
        self.line("}");
    }
}
