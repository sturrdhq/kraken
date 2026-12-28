//! The sort of lists of numbers, `char` and texts for `std/collections::sort`. It takes the place of the whole body of `sort`
//! in `stdlib/collections/sort.kr`.
//!
//! - Numbers and `char`: `c_code/sort_numbers.h`. It needs no heap memory for fewer than 256 items, for `i128` and `u128`, and
//!   where it uses quicksort. Radix sort needs `min(n, 65536)` items more, so at most 512 KB.
//! - Texts: `c_code/sort_texts.h`. No heap memory.
//! - 256 or more items of 1 or 2 bytes are counted, which is written here. `i8`/`u8` need no heap memory, `i16`/`u16` up to
//!   128 KB for `n <= 65536` (two passes), and above that 256 KB, or 512 KB for more than `UINT32_MAX` items.

use std::collections::HashSet;
use std::fmt::Write;

use crate::ir::{IrFunction, IrModule};
use crate::types::{FloatType, IntType, Type, TypeRegistry};

/// The types of items that have a sort of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RadixKind {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    Isize,
    Usize,
    F32,
    F64,
    Char,
    I128,
    U128,
    Str,
    StrView,
}

impl RadixKind {
    fn from_type(ty: &Type) -> Option<Self> {
        match ty {
            Type::Int(IntType::I8) => Some(Self::I8),
            Type::Int(IntType::U8) => Some(Self::U8),
            Type::Int(IntType::I16) => Some(Self::I16),
            Type::Int(IntType::U16) => Some(Self::U16),
            Type::Int(IntType::I32) => Some(Self::I32),
            Type::Int(IntType::U32) => Some(Self::U32),
            Type::Int(IntType::I64) => Some(Self::I64),
            Type::Int(IntType::U64) => Some(Self::U64),
            Type::Int(IntType::Isize) => Some(Self::Isize),
            Type::Int(IntType::Usize) => Some(Self::Usize),
            Type::Float(FloatType::F32) => Some(Self::F32),
            Type::Float(FloatType::F64) => Some(Self::F64),
            Type::Char => Some(Self::Char),
            Type::Int(IntType::I128) => Some(Self::I128),
            Type::Int(IntType::U128) => Some(Self::U128),
            Type::Str => Some(Self::Str),
            Type::StrView => Some(Self::StrView),
            _ => None,
        }
    }

    fn type_str(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::U8 => "u8",
            Self::I16 => "i16",
            Self::U16 => "u16",
            Self::I32 => "i32",
            Self::U32 => "u32",
            Self::I64 => "i64",
            Self::U64 => "u64",
            Self::Isize => "isize",
            Self::Usize => "usize",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Char => "char",
            Self::I128 => "i128",
            Self::U128 => "u128",
            Self::Str => "str",
            Self::StrView => "&str",
        }
    }

    /// The C function that sorts such a list. It gets the address of the first item and their number.
    fn helper_name(self) -> String {
        match self {
            Self::Str => "kr_sort_texts_str".to_string(),
            Self::StrView => "kr_sort_texts_view".to_string(),
            _ => format!("kr_sort_{}", self.type_str()),
        }
    }
}

/// The kind of items if `f` is the `sort` of `std/collections` for a type that has a sort of its own. `std/` is only for the
/// library, so nobody else can have a function of that name.
fn eligible_kind(registry: &TypeRegistry, f: &IrFunction) -> Option<RadixKind> {
    if f.params.len() != 1 || f.return_type != Type::Void || f.error_type.is_some() {
        return None;
    }
    let Type::Ref {
        mutable: true,
        inner,
    } = &f.params[0].2
    else {
        return None;
    };
    let Type::List(elem) = inner.as_ref() else {
        return None;
    };
    let kind = RadixKind::from_type(elem)?;
    let is_std = registry.written_from.get(&f.name)? == "std/collections::sort";
    (is_std && f.name == format!("std/collections::sort[{}]", kind.type_str())).then_some(kind)
}

/// Returns the early-return C statement to insert at the top of `f` if `f` is an
/// eligible `std/collections::sort` monomorphization.
pub fn dispatch_stmt(registry: &TypeRegistry, f: &IrFunction) -> Option<String> {
    let kind = eligible_kind(registry, f)?;
    let param_id = f.params[0].0;
    let name = kind.helper_name();
    Some(format!("    {name}(v{param_id}->data, v{param_id}->len);\n    return;\n"))
}

/// Emits the C functions that the `std/collections::sort` functions in `module` need, and no others.
pub fn emit_helpers(out: &mut String, module: &IrModule, registry: &TypeRegistry) {
    let mut kinds = Vec::new();
    let mut seen = HashSet::new();
    for f in &module.functions {
        if let Some(kind) = eligible_kind(registry, f)
            && seen.insert(kind)
        {
            kinds.push(kind);
        }
    }
    let mut key_sizes = HashSet::new();
    for kind in kinds {
        match kind {
            RadixKind::Str => emit_texts(out, "KrStr", "str"),
            RadixKind::StrView => emit_texts(out, "KrStrView", "view"),
            _ => emit_numbers(out, kind, &mut key_sizes),
        }
    }
}

fn emit_texts(out: &mut String, item: &str, end: &str) {
    // Without the comment for the readers of the template.
    let code = include_str!("c_code/sort_texts.h").split_once("*/\n").expect("a comment").1;
    writeln!(out, "typedef {item} ITEM_{end};\n{}", code.replace("_X", &format!("_{end}"))).unwrap();
}

/// The parts of `sort_numbers.h`, see there.
struct NumbersC {
    keys: &'static str,
    long_lists: &'static str,
    every_type: &'static str,
    up_to_64_bits: &'static str,
    of_4_or_8_bytes: &'static str,
    of_128_bits: &'static str,
}

fn numbers_c() -> NumbersC {
    let mut parts = include_str!("c_code/sort_numbers.h")
        .split("/* ==== ")
        .map(|part| part.split_once("*/\n").expect("a comment").1);
    let mut next = || parts.next().expect("six parts");
    NumbersC {
        keys: next(),
        long_lists: next(),
        every_type: next(),
        up_to_64_bits: next(),
        of_4_or_8_bytes: next(),
        of_128_bits: next(),
    }
}

/// `kr_sort_{type}` for a list of numbers or `char`. `key_sizes` says for which sizes the sort of keys is there already.
fn emit_numbers(out: &mut String, kind: RadixKind, key_sizes: &mut HashSet<u32>) {
    let c = numbers_c();
    let name = kind.type_str();
    let bits: u32 = match kind {
        RadixKind::Isize | RadixKind::Usize => 64,
        RadixKind::Char => 32,
        _ => name[1..].parse().expect("a size"),
    };
    // Keys may lie in a list of floats, so C has to know that they can be there.
    let key_bits = bits.max(32);
    let key = if bits == 128 { "kr_u128".to_string() } else { format!("kr_key{key_bits}") };
    if key_sizes.insert(key_bits) {
        if bits < 128 {
            writeln!(out, "typedef uint{key_bits}_t __attribute__((__may_alias__)) {key};").unwrap();
        }
        let code = if bits == 128 { c.keys.to_string() } else { format!("{}{}", c.keys, c.long_lists) };
        out.push_str(&code.replace("KEY_K", &key).replace("_K", &format!("_{key_bits}")));
    }
    let item = match kind {
        RadixKind::Isize => "ptrdiff_t".to_string(),
        RadixKind::Usize => "size_t".to_string(),
        RadixKind::Char => "uint32_t".to_string(),
        RadixKind::F32 => "float".to_string(),
        RadixKind::F64 => "double".to_string(),
        RadixKind::I128 => "kr_i128".to_string(),
        RadixKind::U128 => "kr_u128".to_string(),
        _ if name.starts_with('i') => format!("int{bits}_t"),
        _ => format!("uint{bits}_t"),
    };
    let sign = format!("(({key})1 << {})", key_bits - 1);
    let is_signed = name.starts_with('i');
    let is_float = name.starts_with('f');
    // An unsigned number is its own key. The sign bit of a signed one is turned around, and a negative float all of its bits.
    let (to_key, of_key) = if is_float {
        (
            format!("{key} u; memcpy(&u, &x, sizeof(u)); return u ^ ((0 - (u >> {})) | {sign});", key_bits - 1),
            format!("{key} u = key ^ (((key >> {}) - 1) | {sign}); {item} x; memcpy(&x, &u, sizeof(x)); return x;", key_bits - 1),
        )
    } else if is_signed {
        (format!("return ({key})x ^ {sign};"), format!("return ({item})(key ^ {sign});"))
    } else {
        ("return x;".to_string(), format!("return ({item})key;"))
    };
    let mut code = c.every_type.to_string();
    if bits == 128 {
        code += c.of_128_bits;
    } else {
        writeln!(
            out,
            "KR_INLINE {key} kr_key_of_{name}({item} x) {{ {to_key} }}\n\
             KR_INLINE {item} kr_of_key_{name}({key} key) {{ {of_key} }}"
        )
        .unwrap();
        code += c.up_to_64_bits;
        if bits >= 32 {
            let is_nan = if is_float { "return isnan(x);" } else { "(void)x; return false;" };
            writeln!(out, "KR_INLINE bool kr_is_nan_{name}({item} x) {{ {is_nan} }}").unwrap();
            code += c.of_4_or_8_bytes;
        }
    }
    let code = code
        .replace("FLIP_X", if is_signed { &sign } else { "0" })
        .replace("ITEM_X", &item)
        .replace("_KEY_X", &format!("_{key_bits}"))
        .replace("KEY_X", &key)
        .replace("_X", &format!("_{name}"));
    out.push_str(&code);
    match kind {
        RadixKind::I8 | RadixKind::U8 => emit_byte_sort(out, name, &item, is_signed),
        RadixKind::I16 | RadixKind::U16 => emit_short_sort(out, name, &item, is_signed),
        _ => {}
    }
}

/// Emits the O(n) 4x-unrolled pre-check that returns immediately on already-sorted /
/// all-equal slices and reverses in-place on reverse-sorted slices (including equal prefixes).
fn emit_sorted_precheck(out: &mut String, c_ty: &str, len_var: &str) {
    writeln!(
        out,
        "    size_t _run = 1u;\n\
         \x20   {{\n\
         \x20       {c_ty} _prev = data[0];\n\
         \x20       while (_run + 3u < {len_var}) {{\n\
         \x20           {c_ty} _a = data[_run], _b = data[_run + 1u], _c = data[_run + 2u], _d = data[_run + 3u];\n\
         \x20           if (!((_prev <= _a) & (_a <= _b) & (_b <= _c) & (_c <= _d))) break;\n\
         \x20           _prev = _d;\n\
         \x20           _run += 4u;\n\
         \x20       }}\n\
         \x20       while (_run < {len_var} && _prev <= data[_run]) {{ _prev = data[_run]; _run++; }}\n\
         \x20   }}\n\
         \x20   if (_run == {len_var}) return;\n\
         \x20   if (_run == 1u || data[0] == data[_run - 1u]) {{\n\
         \x20       size_t _r = _run;\n\
         \x20       {c_ty} _rp = data[_r - 1u];\n\
         \x20       while (_r + 3u < {len_var}) {{\n\
         \x20           {c_ty} _a = data[_r], _b = data[_r + 1u], _c = data[_r + 2u], _d = data[_r + 3u];\n\
         \x20           if (!((_rp >= _a) & (_a >= _b) & (_b >= _c) & (_c >= _d))) break;\n\
         \x20           _rp = _d;\n\
         \x20           _r += 4u;\n\
         \x20       }}\n\
         \x20       while (_r < {len_var} && _rp >= data[_r]) {{ _rp = data[_r]; _r++; }}\n\
         \x20       if (_r == {len_var}) {{\n\
         \x20           for (size_t _lo = 0u, _hi = {len_var} - 1u; _lo < _hi; _lo++, _hi--) {{\n\
         \x20               {c_ty} _tmp = data[_lo];\n\
         \x20               data[_lo] = data[_hi];\n\
         \x20               data[_hi] = _tmp;\n\
         \x20           }}\n\
         \x20           return;\n\
         \x20       }}\n\
         \x20   }}"
    )
    .unwrap();
}

/// 1-byte counting sort for `i8` and `u8` (zero heap scratch, `memset` writeback).
fn emit_byte_sort(out: &mut String, suffix: &str, c_ty: &str, signed: bool) {
    writeln!(
        out,
        "KR_UNUSED static void kr_sort_{suffix}({c_ty}* data, size_t n) {{\n\
         \x20   if (n < 256u) {{\n\
         \x20       kr_sort_short_{suffix}(data, n);\n\
         \x20       return;\n\
         \x20   }}"
    )
    .unwrap();
    emit_sorted_precheck(out, c_ty, "n");
    out.push_str(
        "    size_t h0[256];\n\
         \x20   size_t h1[256];\n\
         \x20   memset(h0, 0, sizeof(h0));\n\
         \x20   memset(h1, 0, sizeof(h1));\n\
         \x20   size_t i = 0u;\n\
         \x20   size_t n2 = n & ~(size_t)1u;\n\
         \x20   for (; i < n2; i += 2u) {\n\
         \x20       h0[(uint8_t)data[i]]++;\n\
         \x20       h1[(uint8_t)data[i + 1u]]++;\n\
         \x20   }\n\
         \x20   if (i < n) h0[(uint8_t)data[i]]++;\n\
         \x20   size_t pos = 0u;\n",
    );
    if signed {
        out.push_str(
            "    for (unsigned v = 128u; v < 256u; v++) {\n\
             \x20       size_t c = h0[v] + h1[v];\n\
             \x20       if (c != 0u) { memset(data + pos, (int)v, c); pos += c; }\n\
             \x20   }\n\
             \x20   for (unsigned v = 0u; v < 128u; v++) {\n\
             \x20       size_t c = h0[v] + h1[v];\n\
             \x20       if (c != 0u) { memset(data + pos, (int)v, c); pos += c; }\n\
             \x20   }\n",
        );
    } else {
        out.push_str(
            "    for (unsigned v = 0u; v < 256u; v++) {\n\
             \x20       size_t c = h0[v] + h1[v];\n\
             \x20       if (c != 0u) { memset(data + pos, (int)v, c); pos += c; }\n\
             \x20   }\n",
        );
    }
    out.push_str("    return;\n}\n\n");
}

/// Emits writeback loops for 16-bit single-pass counting sort.
fn emit_short_count_writeback(out: &mut String, c_ty: &str, cnt_ty: &str, signed: bool) {
    if signed {
        writeln!(
            out,
            "        size_t pos = 0u;\n\
             \x20       for (uint32_t k = 32768u; k < 65536u; k++) {{\n\
             \x20           {cnt_ty} c = cnt[k];\n\
             \x20           if (c == 0u) continue;\n\
             \x20           {c_ty} val = ({c_ty})(uint16_t)k;\n\
             \x20           for ({cnt_ty} j = 0u; j < c; j++) data[pos + (size_t)j] = val;\n\
             \x20           pos += (size_t)c;\n\
             \x20       }}\n\
             \x20       for (uint32_t k = 0u; k < 32768u; k++) {{\n\
             \x20           {cnt_ty} c = cnt[k];\n\
             \x20           if (c == 0u) continue;\n\
             \x20           {c_ty} val = ({c_ty})(uint16_t)k;\n\
             \x20           for ({cnt_ty} j = 0u; j < c; j++) data[pos + (size_t)j] = val;\n\
             \x20           pos += (size_t)c;\n\
             \x20       }}"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "        size_t pos = 0u;\n\
             \x20       for (uint32_t k = 0u; k < 65536u; k++) {{\n\
             \x20           {cnt_ty} c = cnt[k];\n\
             \x20           if (c == 0u) continue;\n\
             \x20           {c_ty} val = ({c_ty})k;\n\
             \x20           for ({cnt_ty} j = 0u; j < c; j++) data[pos + (size_t)j] = val;\n\
             \x20           pos += (size_t)c;\n\
             \x20       }}"
        )
        .unwrap();
    }
}

/// Bounded-memory sort for `i16` and `u16`:
/// - `n <= 65536`: 2-pass 8-bit LSD (`<= 128 KB` scratch) with constant-byte skipping.
/// - `n > 65536`: single-pass 16-bit counting sort (`256 KB` for `n <= UINT32_MAX`,
///   `512 KB` for larger inputs).
fn emit_short_sort(out: &mut String, suffix: &str, c_ty: &str, signed: bool) {
    let hi_xor = if signed { " ^ 0x80u" } else { "" };
    writeln!(
        out,
        "KR_UNUSED static void kr_sort_scatter_{suffix}(\n\
         \x20   const {c_ty}* restrict src, {c_ty}* restrict dst, size_t n, const uint32_t hist[256], int byte_idx\n\
         ) {{\n\
         \x20   uint32_t off[256];\n\
         \x20   uint32_t sum = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{ off[b] = sum; sum += hist[b]; }}\n\
         \x20   if (byte_idx == 0) {{\n\
         \x20       for (size_t i = 0u; i < n; i++) {{\n\
         \x20           {c_ty} v = src[i];\n\
         \x20           dst[off[(unsigned)(uint16_t)v & 0xFFu]++] = v;\n\
         \x20       }}\n\
         \x20   }} else {{\n\
         \x20       for (size_t i = 0u; i < n; i++) {{\n\
         \x20           {c_ty} v = src[i];\n\
         \x20           dst[off[((unsigned)(uint16_t)v >> 8){hi_xor}]++] = v;\n\
         \x20       }}\n\
         \x20   }}\n\
         }}\n\n\
         KR_UNUSED static void kr_sort_{suffix}({c_ty}* data, size_t n) {{\n\
         \x20   if (n < 256u) {{\n\
         \x20       kr_sort_short_{suffix}(data, n);\n\
         \x20       return;\n\
         \x20   }}"
    )
    .unwrap();
    emit_sorted_precheck(out, c_ty, "n");
    out.push_str(
        "    if (n > 65536u) {\n\
         #if SIZE_MAX > 0xFFFFFFFFULL\n\
         \x20       if (n > (size_t)UINT32_MAX) {\n\
         \x20           size_t cbytes = 65536u * sizeof(size_t);\n\
         \x20           size_t* cnt = (size_t*)kr_xmalloc(cbytes);\n\
         \x20           memset(cnt, 0, cbytes);\n\
         \x20           for (size_t i = 0u; i < n; i++) cnt[(uint16_t)data[i]]++;\n",
    );
    emit_short_count_writeback(out, c_ty, "size_t", signed);
    out.push_str(
        "            kr_free(cnt, cbytes);\n\
         \x20           return;\n\
         \x20       }\n\
         #endif\n\
         \x20       size_t cbytes = 65536u * sizeof(uint32_t);\n\
         \x20       uint32_t* cnt = (uint32_t*)kr_xmalloc(cbytes);\n\
         \x20       memset(cnt, 0, cbytes);\n\
         \x20       for (size_t i = 0u; i < n; i++) cnt[(uint16_t)data[i]]++;\n",
    );
    emit_short_count_writeback(out, c_ty, "uint32_t", signed);
    writeln!(
        out,
        "        kr_free(cnt, cbytes);\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   uint32_t a0[256], a1[256], b0[256], b1[256];\n\
         \x20   memset(a0, 0, sizeof(a0));\n\
         \x20   memset(a1, 0, sizeof(a1));\n\
         \x20   memset(b0, 0, sizeof(b0));\n\
         \x20   memset(b1, 0, sizeof(b1));\n\
         \x20   size_t i = 0u, n2 = n & ~(size_t)1u;\n\
         \x20   for (; i < n2; i += 2u) {{\n\
         \x20       unsigned u0 = (unsigned)(uint16_t)data[i];\n\
         \x20       unsigned u1 = (unsigned)(uint16_t)data[i + 1u];\n\
         \x20       a0[u0 & 0xFFu]++;\n\
         \x20       a1[u1 & 0xFFu]++;\n\
         \x20       b0[(u0 >> 8){hi_xor}]++;\n\
         \x20       b1[(u1 >> 8){hi_xor}]++;\n\
         \x20   }}\n\
         \x20   if (i < n) {{\n\
         \x20       unsigned u0 = (unsigned)(uint16_t)data[i];\n\
         \x20       a0[u0 & 0xFFu]++;\n\
         \x20       b0[(u0 >> 8){hi_xor}]++;\n\
         \x20   }}\n\
         \x20   for (size_t k = 0u; k < 256u; k++) {{ a0[k] += a1[k]; b0[k] += b1[k]; }}\n\
         \x20   unsigned first = (unsigned)(uint16_t)data[0];\n\
         \x20   bool do0 = (size_t)a0[first & 0xFFu] != n;\n\
         \x20   bool do1 = (size_t)b0[(first >> 8){hi_xor}] != n;\n\
         \x20   if (!do0 && !do1) return;\n\
         \x20   size_t bytes = n * sizeof({c_ty});\n\
         \x20   {c_ty}* buf = ({c_ty}*)kr_xmalloc(bytes);\n\
         \x20   {c_ty}* cur = data;\n\
         \x20   {c_ty}* nxt = buf;\n\
         \x20   if (do0) {{\n\
         \x20       kr_sort_scatter_{suffix}(cur, nxt, n, a0, 0);\n\
         \x20       {c_ty}* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if (do1) {{\n\
         \x20       kr_sort_scatter_{suffix}(cur, nxt, n, b0, 1);\n\
         \x20       {c_ty}* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if (cur != data) memcpy(data, cur, bytes);\n\
         \x20   kr_free(buf, bytes);\n\
         \x20   return;\n\
         }}\n"
    )
    .unwrap();
}
