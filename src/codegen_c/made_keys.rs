//! Keys of maps that are made of others: structs, enums, optionals and fixed arrays.
//!
//! The functions of a map get a pointer to such a key. Its hash is made of 64-bit words. Small fields share a word, and
//! the gaps between fields never go into one, because nobody knows what is in there. One word is hashed like a number. For
//! more, each word is multiplied by its own random number of 128 bits and the results are added up, which processors do
//! for several words at once. A text is one word, its own hash. Like for a number, the chance that two keys which were
//! chosen without knowing these numbers get the same hash is about 1 in 2 to the power of 63.
//!
//! A type with an `impl Hashable` that has a `key` is another matter: both functions call that, and take what it gives in
//! place of the value. It can crash, and then the map has to stay as it was.

use super::*;
use crate::types::behind_reads;

/// With more words than this, SipHash makes the hash out of all of them.
const MOST_WORDS: usize = 16;

/// With more fields than this, a part that is made of others gets its own function. An enum has the fields of all of its
/// variants in the code, and without a limit, three enums inside each other with 40 variants each were 11 MB of C.
const MOST_FIELDS: usize = 64;

/// C code that fills the words of a key. `bits` is how many are in use.
#[derive(Default)]
struct Words {
    code: String,
    bits: usize,
    /// Fields that have a function of their own for their hash.
    calls: Vec<Type>,
    texts: usize,
    fields: usize,
}

impl Words {
    fn count(&self) -> usize {
        self.bits.div_ceil(64)
    }

    fn is_too_long(&self) -> bool {
        self.count() > MOST_WORDS || self.fields > MOST_FIELDS
    }

    /// Adds a number with `width` bits: 8, 16, 32 or 64. It never lies in two words.
    fn add(&mut self, width: usize, value: &str) {
        self.bits = self.bits.next_multiple_of(width);
        let (word, shift) = (self.bits / 64, self.bits % 64);
        writeln!(self.code, "    w[{word}] |= (uint64_t){value} << {shift};").unwrap();
        self.bits += width;
        self.fields += 1;
    }
}

impl CGenerator<'_> {
    /// How the functions of a map get a key for a search, in C.
    pub(super) fn lookup_type(&self, k: &Type) -> String {
        match k {
            // Nothing has to be copied to look for a `str`.
            Type::Str => "KrStrView".to_string(),
            k if k.is_made_of_keys() => format!("{} const*", self.c_type(k)),
            k => self.c_type(k),
        }
    }

    /// The key in the local `id`, for a function that searches.
    pub(super) fn lookup_key(&self, id: LocalId, k: &Type) -> String {
        if k.is_made_of_keys() && self.local_type(id) == k { format!("&v{id}") } else { self.val_expr(id) }
    }

    /// C code that is true if the keys at `a` and `b` are the same.
    fn same_part(&self, ty: &Type, a: &str, b: &str) -> String {
        if ty.is_made_of_keys() {
            format!("kr_same_{}(&{a}, &{b})", self.mangle(ty))
        } else {
            self.emit_eq_expr(ty, a, b)
        }
    }

    /// Whether looking for a key of type `k` can crash in the middle, and something has to be freed then. Without tasks, a
    /// crash ends the program.
    fn can_crash_on(&self, k: &Type) -> bool {
        self.crashes.is_some() && !self.registry.by_key(k).is_empty()
    }

    /// C code for a function that gets a new key at `key` and its value in `val`: it closes both if a `key` crashes, until the
    /// second code runs.
    pub(super) fn emit_lost_entry(&mut self, k: &Type, v: &Type, key: &str) -> (String, String) {
        let drops = [self.emit_drop_call(k, "lost->key"), self.emit_drop_call(v, "lost->val")];
        if !self.can_crash_on(k) || drops.iter().all(Option::is_none) {
            return (String::new(), String::new());
        }
        let MapNames { prefix, key: key_ct, val, .. } = self.map_names(k, v);
        if self.lost_entries.insert((k.clone(), v.clone())) {
            let drops: Vec<String> = drops.into_iter().flatten().collect();
            writeln!(
                self.out,
                "typedef struct {{ {key_ct}* key; {val}* val; }} {prefix}_Lost;\n\
                 KR_UNUSED static inline void {prefix}_lost({prefix}_Lost* lost) {{ if (lost->key != NULL) {{ {}; }} }}",
                drops.join("; ")
            )
            .unwrap();
        }
        let guard = format!("    __attribute__((cleanup({prefix}_lost))) {prefix}_Lost lost = {{ {key}, &val }};\n");
        (guard, "    lost.key = NULL;\n".to_string())
    }

    /// C code for the function that makes a map larger: it frees the new table if a `key` crashes, until the second code runs.
    /// The map has all of its entries until then.
    pub(super) fn emit_new_table_guard(&mut self, k: &Type) -> (String, String) {
        if !self.can_crash_on(k) {
            return (String::new(), String::new());
        }
        if !std::mem::replace(&mut self.has_new_tables, true) {
            writeln!(
                self.out,
                "typedef struct {{ void* entries; size_t cap; size_t entry; }} KrMapNewTable;\n\
                 KR_UNUSED static void kr_map_lost_table(KrMapNewTable* lost) {{\n\
                 \x20   if (lost->entries != NULL) kr_map_free(lost->entries, lost->cap, lost->entry);\n\
                 }}"
            )
            .unwrap();
        }
        let guard = "    __attribute__((cleanup(kr_map_lost_table))) KrMapNewTable lost = { entries, cap, entry };\n";
        (guard.to_string(), "            lost.entries = NULL;\n".to_string())
    }

    /// The functions for the hash of a key of type `k`, and to compare two of them.
    pub(super) fn emit_made_key(&mut self, k: &Type) {
        if k.is_made_of_keys() {
            self.emit_same(k);
            self.emit_key_hash(k);
        }
    }

    /// The full name of the `key` that says what counts in a key of type `ty`, and what it gives. None if all of it counts.
    fn own_key(&self, ty: &Type) -> Option<(String, Type)> {
        let (Type::Struct(name) | Type::Enum(name)) = ty else { return None };
        self.registry.own_key(name, &[])
    }

    /// C code that calls the `key` in `own` for the value behind each pointer in `calls`, and keeps what it gives in the
    /// variable of this name until the function ends, also after a crash.
    fn ask_key(&mut self, ty: &Type, own: &(String, Type), calls: &[(&str, &str)]) -> String {
        let (function, gives) = own;
        let (m, ct) = (self.mangle(ty), self.c_type(gives));
        let mut guard = String::new();
        if let Some(drop) = self.emit_drop_call(gives, "given") {
            guard = format!("__attribute__((cleanup(kr_key_end_{m}))) ");
            if self.ended_keys.insert(ty.clone()) {
                writeln!(self.out, "KR_UNUSED static inline void kr_key_end_{m}({ct}* given) {{ {drop}; }}").unwrap();
            }
        }
        let is_there = self.module.functions.iter().any(|f| f.name == *function);
        let ask = |(name, from): &(&str, &str)| match is_there {
            true => format!("    {guard}{ct} {name} = {}({from});\n", c_fn_name(function)),
            // The program has the type of this map, but never looks for a key in one.
            false => format!("    (void){from};\n    kr_fatal(\"`{function}` is missing\");\n    {guard}{ct} {name};\n    memset(&{name}, 0, sizeof({name}));\n"),
        };
        calls.iter().map(ask).collect()
    }

    /// What a `key` gave in the variable `name`, without the pointers in front of it.
    fn given_key<'t>(gives: &'t Type, name: &str) -> (&'t Type, String) {
        let inner = behind_reads(gives);
        let mut place = name.to_string();
        let mut ty = gives;
        while ty != inner
            && let Type::Ref { inner, .. } = ty
        {
            place = format!("(*{place})");
            ty = inner;
        }
        (inner, place)
    }

    fn emit_same(&mut self, ty: &Type) {
        if !ty.is_made_of_keys() || !self.same_keys.insert(ty.clone()) {
            return;
        }
        let (m, ct) = (self.mangle(ty), self.c_type(ty));
        if let Some(own) = self.own_key(ty) {
            let ((inner, x), (_, y)) = (Self::given_key(&own.1, "x"), Self::given_key(&own.1, "y"));
            self.emit_same(inner);
            let ask = self.ask_key(ty, &own, &[("x", "a"), ("y", "b")]);
            let same = self.same_part(inner, &x, &y);
            writeln!(self.out, "KR_UNUSED static inline bool kr_same_{m}({ct} const* a, {ct} const* b) {{\n{ask}    return {same};\n}}").unwrap();
            return;
        }
        let body = match ty {
            Type::Struct(name) => {
                let fields = self.structs_by_name.get(name).map(|s| s.fields.clone()).unwrap_or_default();
                fields.iter().for_each(|(_, ty)| self.emit_same(ty));
                let mut parts: Vec<(bool, String)> = Vec::new();
                for (field, ty) in &fields {
                    let (a, b) = (format!("a->f_{field}"), format!("b->f_{field}"));
                    let same = match self.is_c_bool(name, field) {
                        true => format!("({a} != 0) == ({b} != 0)"),
                        false => self.same_part(ty, &a, &b),
                    };
                    parts.push((!is_plain(ty), same));
                }
                // Numbers first: that is less work than a text.
                parts.sort_by_key(|(is_long, _)| *is_long);
                let parts: Vec<String> = parts.into_iter().map(|(_, same)| same).collect();
                if parts.is_empty() {
                    "    (void)a; (void)b;\n    return true;\n".to_string()
                } else {
                    format!("    return {};\n", parts.join("\n        && "))
                }
            }
            Type::Enum(name) => {
                let variants = self.enums_by_name.get(name).map(|e| e.variants.clone()).unwrap_or_default();
                variants.iter().flat_map(|v| &v.fields).for_each(|(_, ty)| self.emit_same(ty));
                let (a, b) = (self.tag(name, "(*a)"), self.tag(name, "(*b)"));
                let mut body = format!("    int32_t tag = {a};\n    if (tag != {b}) return false;\n    switch (tag) {{\n");
                for (case, variant) in variants.iter().enumerate().filter(|(_, variant)| !variant.fields.is_empty()) {
                    let at = |of: &str, i: usize| format!("{of}->u.c{case}.f{i}");
                    let fields = variant.fields.iter().enumerate();
                    let parts: Vec<String> = fields.map(|(i, (_, ty))| self.same_part(ty, &at("a", i), &at("b", i))).collect();
                    writeln!(body, "        case {case}: return {};", parts.join(" && ")).unwrap();
                }
                body + "        default: return true;\n    }\n"
            }
            Type::Optional(inner) => {
                self.emit_same(inner);
                let (a, b) = (self.holds(ty, "(*a)"), self.holds(ty, "(*b)"));
                let same = self.same_part(inner, "a->val", "b->val");
                format!("    bool has = {a};\n    return has == {b} && (!has || {same});\n")
            }
            Type::Array(_, 0) => "    (void)a; (void)b;\n    return true;\n".to_string(),
            Type::Array(item, _) if is_plain(item) => "    return memcmp(a->data, b->data, sizeof(a->data)) == 0;\n".to_string(),
            Type::Array(item, len) => {
                self.emit_same(item);
                let same = self.same_part(item, "a->data[i]", "b->data[i]");
                format!("    for (size_t i = 0; i < {len}u; i++) if (!({same})) return false;\n    return true;\n")
            }
            _ => unreachable!(),
        };
        writeln!(self.out, "KR_UNUSED static inline bool kr_same_{m}({ct} const* a, {ct} const* b) {{\n{body}}}").unwrap();
    }

    /// Writes the function for the hash of the key at `k`.
    fn emit_key_hash(&mut self, ty: &Type) {
        if !self.hashed_keys.insert(ty.clone()) {
            return;
        }
        if let Some(own) = self.own_key(ty) {
            let (inner, x) = Self::given_key(&own.1, "x");
            let hash = match inner.is_made_of_keys() {
                true => {
                    self.emit_key_hash(inner);
                    format!("kr_key_hash_{}(&{x}, salt)", self.mangle(inner))
                }
                false => self.emit_hash_expr(inner, &x, "salt"),
            };
            let ask = self.ask_key(ty, &own, &[("x", "k")]);
            let (m, ct) = (self.mangle(ty), self.c_type(ty));
            writeln!(self.out, "KR_UNUSED static inline uint64_t kr_key_hash_{m}({ct} const* k, uint64_t salt) {{\n{ask}    return {hash};\n}}").unwrap();
            return;
        }
        let mut words = Words::default();
        self.add_words(ty, "(*k)", true, &mut words);
        if words.is_too_long() {
            words = Words::default();
            if !matches!(ty, Type::Array(..)) {
                self.add_words(ty, "(*k)", false, &mut words);
            }
        }
        std::mem::take(&mut words.calls).iter().for_each(|ty| self.emit_key_hash(ty));
        let count = words.count();
        let body = match ty {
            Type::Array(item, len) if words.bits == 0 && *len > 0 && is_plain(item) => {
                "    return kr_hash_key_bytes((uint8_t const*)k->data, sizeof(k->data), salt);\n".to_string()
            }
            Type::Array(item, len) if words.bits == 0 && *len > 0 => {
                // Each part goes into the hash of all of them until now.
                if item.is_made_of_keys() {
                    self.emit_key_hash(item);
                }
                let part = match &**item {
                    Type::Str | Type::StrView => self.emit_hash_expr(item, "k->data[i]", "salt"),
                    item => format!("kr_key_hash_{}(&k->data[i], salt)", self.mangle(item)),
                };
                format!(
                    "    uint64_t w[2] = {{ 0, 0 }};\n\
                     \x20   for (size_t i = 0; i < {len}u; i++) {{\n\
                     \x20       w[1] = {part};\n\
                     \x20       w[0] = kr_hash_key_bytes((uint8_t const*)w, sizeof(w), salt);\n\
                     \x20   }}\n\
                     \x20   return w[0];\n"
                )
            }
            _ if count == 0 => "    (void)k;\n    return kr_hash_u64(0, salt);\n".to_string(),
            _ => {
                let end = match count {
                    // The hash of the text is the one of the key.
                    1 if words.texts == 1 => "    return w[0];\n".to_string(),
                    1 => "    return kr_hash_u64(w[0], salt);\n".to_string(),
                    2..=MOST_WORDS => {
                        self.emit_word_keys();
                        let parts: Vec<String> = (0..count).map(|i| format!("kr_word_keys[{i}] * w[{i}]")).collect();
                        format!(
                            "    w[0] ^= salt;\n\
                             \x20   uint64_t x = (uint64_t)(({}) >> 64) + kr_hash_keys.int_add;\n\
                             \x20   x ^= x >> 32;\n\
                             \x20   return x * kr_hash_keys.int_mix;\n",
                            parts.join(" + ")
                        )
                    }
                    _ => "    return kr_hash_key_bytes((uint8_t const*)w, sizeof(w), salt);\n".to_string(),
                };
                format!("    uint64_t w[{count}] = {{ 0 }};\n{}{end}", words.code)
            }
        };
        let (m, ct) = (self.mangle(ty), self.c_type(ty));
        writeln!(self.out, "KR_UNUSED static inline uint64_t kr_key_hash_{m}({ct} const* k, uint64_t salt) {{\n{body}}}").unwrap();
    }

    /// The random numbers for keys with several words. All functions that need them are in the same C file.
    fn emit_word_keys(&mut self) {
        if std::mem::replace(&mut self.has_word_keys, true) {
            return;
        }
        writeln!(
            self.out,
            "static kr_u128 kr_word_keys[{MOST_WORDS}];\n\
             __attribute__((constructor)) static void kr_word_keys_init(void) {{\n\
             \x20   kr_random_bytes((uint8_t*)kr_word_keys, sizeof(kr_word_keys));\n\
             }}"
        )
        .unwrap();
    }

    /// Adds the value in `place` to the words. Without `all`, the parts of a larger field don't come one by one, but as one
    /// word, the hash of the field.
    fn add_words(&self, ty: &Type, place: &str, all: bool, to: &mut Words) {
        match ty {
            _ if to.is_too_long() && all => {}
            Type::Int(IntType::I128 | IntType::U128) => {
                to.add(64, place);
                to.add(64, &format!("((kr_u128){place} >> 64)"));
            }
            Type::Int(_) | Type::Bool | Type::Char => {
                let bits = self.layout_of(ty).size * 8;
                to.add(bits, &format!("(uint{bits}_t){place}"));
            }
            Type::Str | Type::StrView => {
                to.add(64, &self.emit_hash_expr(ty, place, "salt"));
                to.texts += 1;
            }
            Type::Struct(name) => {
                let Some(s) = self.structs_by_name.get(name) else { return };
                // The order in memory, so that the processor can read several small fields at once.
                for (_, (field, ty)) in self.order_in_memory(&s.fields, None) {
                    let place = format!("{place}.f_{field}");
                    let place = if self.is_c_bool(name, field) { format!("({place} != 0)") } else { place };
                    self.add_part(ty, &place, all, to);
                }
            }
            Type::Enum(name) => {
                let Some(e) = self.enums_by_name.get(name) else { return };
                let bits = if e.variants.len() <= 256 { 8 } else { 32 };
                let tag = self.tag(name, place);
                to.add(bits, &format!("(uint{bits}_t)({tag})"));
                if e.variants.iter().all(|variant| variant.fields.is_empty()) {
                    return;
                }
                // Each case uses the same bits for its fields.
                let (start, mut end) = (to.bits, to.bits);
                writeln!(to.code, "    switch ({tag}) {{").unwrap();
                for (case, variant) in e.variants.iter().enumerate().filter(|(_, variant)| !variant.fields.is_empty()) {
                    writeln!(to.code, "    case {case}:").unwrap();
                    to.bits = start;
                    for (i, (_, ty)) in self.order_in_memory(&variant.fields, Some(name)) {
                        self.add_part(ty, &format!("{place}.u.c{case}.f{i}"), all, to);
                    }
                    end = end.max(to.bits);
                    to.code.push_str("    break;\n");
                }
                to.code.push_str("    default: break;\n    }\n");
                to.bits = end;
            }
            Type::Optional(inner) => {
                writeln!(to.code, "    if ({}) {{", self.holds(ty, place)).unwrap();
                self.add_part(inner, &format!("{place}.val"), all, to);
                to.add(8, "1u");
                to.code.push_str("    }\n");
            }
            Type::Array(item, len) if is_plain(item) && len * self.layout_of(item).size >= 8 => {
                let size = len * self.layout_of(item).size;
                to.bits = to.bits.next_multiple_of(64);
                if size > MOST_WORDS * 8 {
                    to.bits += (MOST_WORDS + 1) * 64;
                    return;
                }
                for at in (0..size).step_by(8) {
                    let (word, bytes) = (to.bits / 64, (size - at).min(8));
                    writeln!(to.code, "    memcpy(&w[{word}], (uint8_t const*){place}.data + {at}, {bytes});").unwrap();
                    to.bits += 64;
                }
            }
            Type::Array(item, len) => {
                for i in 0..*len {
                    self.add_part(item, &format!("{place}.data[{i}]"), all, to);
                    if to.is_too_long() {
                        return;
                    }
                }
            }
            _ => unreachable!("no key: {ty}"),
        }
    }

    fn add_part(&self, ty: &Type, place: &str, all: bool, to: &mut Words) {
        if !ty.is_made_of_keys() || all && self.own_key(ty).is_none() {
            return self.add_words(ty, place, all, to);
        }
        to.add(64, &format!("kr_key_hash_{}(&{place}, salt)", self.mangle(ty)));
        to.calls.push(ty.clone());
    }
}
