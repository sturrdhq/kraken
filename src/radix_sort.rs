//! Specialized O(n) 8-bit radix sort emitter for `std/collections::sort` on
//! primitive integer and IEEE-754 float lists.
//!
//! Only activates for monomorphizations of the standard library's
//! `collections::sort[T]` on eligible primitive types (`i8`, `u8`, `i16`, `u16`,
//! `i32`, `u32`, `i64`, `u64`, `isize`, `usize`, `f32`, `f64`). Lists shorter
//! than 256 elements (or float lists with fewer than 256 non-NaN elements) fall
//! through to the existing PDQSort body with zero scratch allocation.

use std::collections::HashSet;
use std::fmt::Write;

use crate::ir::{IrCallee, IrFunction, IrInst, IrModule};
use crate::types::{FloatType, IntType, Type, TypeRegistry};

/// Primitive list element types accelerated by radix sort.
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
        }
    }

    fn helper_name(self) -> &'static str {
        match self {
            Self::I8 => "kr_radix_sort_i8",
            Self::U8 => "kr_radix_sort_u8",
            Self::I16 => "kr_radix_sort_i16",
            Self::U16 => "kr_radix_sort_u16",
            Self::I32 => "kr_radix_sort_i32",
            Self::U32 => "kr_radix_sort_u32",
            Self::I64 => "kr_radix_sort_i64",
            Self::U64 => "kr_radix_sort_u64",
            Self::Isize => "kr_radix_sort_isize",
            Self::Usize => "kr_radix_sort_usize",
            Self::F32 => "kr_radix_sort_f32",
            Self::F64 => "kr_radix_sort_f64",
        }
    }
}

/// Returns `Some(kind)` iff `f` is a monomorphization of the standard library's
/// `collections::sort[T]` on an eligible primitive element type.
///
/// Bundled `std/collections::sort` is always recognized because `"std/*"` module
/// paths are reserved exclusively for the bundled standard library. Local
/// `collections::sort` (used when testing `stdlib/` directly) is only recognized
/// when its IR call graph and companion private helpers match `stdlib/collections/sort.kr`.
fn eligible_kind(
    module: &IrModule,
    registry: &TypeRegistry,
    f: &IrFunction,
) -> Option<RadixKind> {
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
    let elem_str = kind.type_str();
    let origin = registry.written_from.get(&f.name)?;

    if origin == "std/collections::sort" {
        let expected = format!("std/collections::sort[{elem_str}]");
        return (f.name == expected).then_some(kind);
    }

    if origin == "collections::sort" {
        let expected = format!("collections::sort[{elem_str}]");
        if f.name == expected
            && f.params[0].1 == "values"
            && matches_stdlib_collections_sort(module, f, elem_str)
        {
            return Some(kind);
        }
    }

    None
}

/// Verifies that a local `collections::sort[T]` function is the standard library's
/// `stdlib/collections/sort.kr` implementation rather than a user-defined module
/// that happens to be named `collections`.
fn matches_stdlib_collections_sort(module: &IrModule, f: &IrFunction, elem_str: &str) -> bool {
    let nan_to_end = format!("collections::nan_to_end[{elem_str}]");
    let sort_small = format!("collections::sort_small[{elem_str}]");
    let sort_part = format!("collections::sort_part[{elem_str}]");

    let mut seen_nan = false;
    let mut seen_small = false;
    let mut seen_part = false;

    for bb in &f.blocks {
        for inst in &bb.insts {
            match inst {
                IrInst::Call {
                    callee: IrCallee::Function(name),
                    ..
                } => {
                    if name == &nan_to_end {
                        seen_nan = true;
                    } else if name == &sort_small {
                        seen_small = true;
                    } else if name == &sort_part {
                        seen_part = true;
                    } else {
                        return false;
                    }
                }
                IrInst::Call { .. }
                | IrInst::Print { .. }
                | IrInst::ListChange { .. }
                | IrInst::ListPush { .. }
                | IrInst::ListPop { .. } => return false,
                _ => {}
            }
        }
    }

    if !(seen_nan && seen_small && seen_part) {
        return false;
    }

    let required_helpers = [
        nan_to_end,
        sort_small,
        sort_part,
        format!("collections::partition_right[{elem_str}]"),
        format!("collections::partition_left[{elem_str}]"),
        format!("collections::partial_insertion_sort[{elem_str}]"),
        format!("collections::heap_sort[{elem_str}]"),
        format!("collections::rnet28[{elem_str}]"),
    ];
    let fn_names: HashSet<&str> = module.functions.iter().map(|g| g.name.as_str()).collect();
    required_helpers
        .iter()
        .all(|name| fn_names.contains(name.as_str()))
}

/// Returns the early-return C statement to insert at the top of `f` if `f` is an
/// eligible `std/collections::sort` monomorphization.
pub fn dispatch_stmt(
    module: &IrModule,
    registry: &TypeRegistry,
    f: &IrFunction,
) -> Option<String> {
    let kind = eligible_kind(module, registry, f)?;
    let param_id = f.params[0].0;
    Some(format!(
        "    if ({}(v{param_id})) return;\n",
        kind.helper_name()
    ))
}

/// Emits static C11 radix sort helpers only for primitive types that actually
/// have an eligible `std/collections::sort` instantiation in `module`.
pub fn emit_helpers(out: &mut String, module: &IrModule, registry: &TypeRegistry) {
    let mut kinds = Vec::new();
    let mut seen = HashSet::new();
    for f in &module.functions {
        if let Some(kind) = eligible_kind(module, registry, f)
            && seen.insert(kind)
        {
            kinds.push(kind);
        }
    }
    if kinds.is_empty() {
        return;
    }

    out.push_str(
        "/* ============================================================================\n\
         \x20* Specialized O(n) 8-bit Radix Sort Helpers\n\
         \x20* ============================================================================ */\n\n",
    );

    let needs_u32_core = seen.contains(&RadixKind::U32) || seen.contains(&RadixKind::F32);
    let needs_u64_core = seen.contains(&RadixKind::U64) || seen.contains(&RadixKind::F64);
    if needs_u32_core {
        emit_raw_unsigned_core(out, "u32", "uint32_t", 4);
    }
    if needs_u64_core {
        emit_raw_unsigned_core(out, "u64", "uint64_t", 8);
    }

    for kind in kinds {
        match kind {
            RadixKind::I8 => emit_byte_sort(out, "i8", "int8_t", true),
            RadixKind::U8 => emit_byte_sort(out, "u8", "uint8_t", false),
            RadixKind::I16 => emit_short_sort(out, "i16", "int16_t", true),
            RadixKind::U16 => emit_short_sort(out, "u16", "uint16_t", false),
            RadixKind::I32 => emit_typed_int_radix(out, "i32", "int32_t", "uint32_t", 4, true),
            RadixKind::U32 => emit_raw_unsigned_entry(out, "u32", "uint32_t", "u32", 4),
            RadixKind::I64 => emit_typed_int_radix(out, "i64", "int64_t", "uint64_t", 8, true),
            RadixKind::U64 => emit_raw_unsigned_entry(out, "u64", "uint64_t", "u64", 8),
            RadixKind::Isize => emit_ptr_sized_int_radix(out, "isize", "ptrdiff_t", true),
            RadixKind::Usize => emit_ptr_sized_int_radix(out, "usize", "size_t", false),
            RadixKind::F32 => emit_float_sort(out, "f32", "float", "u32", "uint32_t", 4),
            RadixKind::F64 => emit_float_sort(out, "f64", "double", "u64", "uint64_t", 8),
        }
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
         \x20   if (_run == {len_var}) return true;\n\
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
         \x20           return true;\n\
         \x20       }}\n\
         \x20   }}"
    )
    .unwrap();
}

/// 1-byte counting sort for `i8` and `u8` (zero scratch allocation, `memset` writeback).
fn emit_byte_sort(out: &mut String, suffix: &str, c_ty: &str, signed: bool) {
    writeln!(
        out,
        "KR_UNUSED static bool kr_radix_sort_{suffix}(KrList_{suffix}* l) {{\n\
         \x20   size_t n = l->len;\n\
         \x20   if (n < 256u) return false;\n\
         \x20   {c_ty}* data = l->data;"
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
    out.push_str("    return true;\n}\n\n");
}

/// 2-byte LSD radix sort for `i16` and `u16` with constant-byte skipping.
fn emit_short_sort(out: &mut String, suffix: &str, c_ty: &str, signed: bool) {
    let hi_xor = if signed { " ^ 0x80u" } else { "" };
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_scatter_{suffix}(\n\
         \x20   const {c_ty}* restrict src, {c_ty}* restrict dst, size_t n, const size_t hist[256], int byte_idx\n\
         ) {{\n\
         \x20   size_t non_empty = 0u, b0 = 0u, b1 = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       if (hist[b] != 0u) {{\n\
         \x20           if (non_empty == 0u) b0 = b;\n\
         \x20           else if (non_empty == 1u) b1 = b;\n\
         \x20           non_empty++;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   if (non_empty == 2u) {{\n\
         \x20       size_t o0 = 0u, o1 = hist[b0];\n\
         \x20       if (byte_idx == 0) {{\n\
         \x20           for (size_t i = 0u; i < n; i++) {{\n\
         \x20               {c_ty} v = src[i];\n\
         \x20               size_t is1 = (size_t)(((unsigned)(uint16_t)v & 0xFFu) == b1);\n\
         \x20               dst[is1 ? o1 : o0] = v;\n\
         \x20               o0 += 1u - is1; o1 += is1;\n\
         \x20           }}\n\
         \x20       }} else {{\n\
         \x20           for (size_t i = 0u; i < n; i++) {{\n\
         \x20               {c_ty} v = src[i];\n\
         \x20               size_t is1 = (size_t)((((unsigned)(uint16_t)v >> 8){hi_xor}) == b1);\n\
         \x20               dst[is1 ? o1 : o0] = v;\n\
         \x20               o0 += 1u - is1; o1 += is1;\n\
         \x20           }}\n\
         \x20       }}\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   size_t off[256];\n\
         \x20   size_t sum = 0u;\n\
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
         KR_UNUSED static bool kr_radix_sort_{suffix}(KrList_{suffix}* l) {{\n\
         \x20   size_t n = l->len;\n\
         \x20   if (n < 256u) return false;\n\
         \x20   {c_ty}* data = l->data;"
    )
    .unwrap();
    emit_sorted_precheck(out, c_ty, "n");
    writeln!(
        out,
        "    size_t a0[256], a1[256], b0[256], b1[256];\n\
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
         \x20   bool do0 = a0[first & 0xFFu] != n;\n\
         \x20   bool do1 = b0[(first >> 8){hi_xor}] != n;\n\
         \x20   if (!do0 && !do1) return true;\n\
         \x20   if (n > SIZE_MAX / sizeof({c_ty})) kr_panic(\"out of memory\");\n\
         \x20   size_t bytes = n * sizeof({c_ty});\n\
         \x20   {c_ty}* buf = ({c_ty}*)kr_xmalloc(bytes);\n\
         \x20   {c_ty}* cur = data;\n\
         \x20   {c_ty}* nxt = buf;\n\
         \x20   if (do0) {{\n\
         \x20       kr_radix_scatter_{suffix}(cur, nxt, n, a0, 0);\n\
         \x20       {c_ty}* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if (do1) {{\n\
         \x20       kr_radix_scatter_{suffix}(cur, nxt, n, b0, 1);\n\
         \x20       {c_ty}* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if (cur != data) memcpy(data, cur, bytes);\n\
         \x20   kr_free(buf, bytes);\n\
         \x20   return true;\n\
         }}\n"
    )
    .unwrap();
}

/// Emits pointer-sized (`isize`/`usize`) radix sort, selecting 8-byte on 64-bit targets
/// and 4-byte on 32-bit targets with zero shift-width warnings.
fn emit_ptr_sized_int_radix(out: &mut String, suffix: &str, c_ty: &str, signed: bool) {
    out.push_str("#if SIZE_MAX > 0xFFFFFFFFULL\n");
    emit_typed_int_radix(out, suffix, c_ty, "size_t", 8, signed);
    out.push_str("#else\n");
    emit_typed_int_radix(out, suffix, c_ty, "size_t", 4, signed);
    out.push_str("#endif\n\n");
}

/// Helper for extracting byte `b` (0..bytes) from unsigned key `u_expr`.
fn byte_expr(u_expr: &str, b: usize, top: usize, signed: bool) -> String {
    if b == 0 {
        format!("({u_expr} & 0xFFu)")
    } else if b == top {
        let shift = b * 8;
        if signed {
            format!("(({u_expr} >> {shift}) ^ 0x80u)")
        } else {
            format!("({u_expr} >> {shift})")
        }
    } else {
        let shift = b * 8;
        format!("(({u_expr} >> {shift}) & 0xFFu)")
    }
}

/// Emits cache-aware 8-bit MSD + L2-resident 8-bit LSD radix sort operating directly on
/// typed integer pointers (`i32`, `i64`, `isize`, `usize`).
fn emit_typed_int_radix(
    out: &mut String,
    suffix: &str,
    c_ty: &str,
    u_ty: &str,
    bytes: usize,
    signed: bool,
) {
    let top = bytes - 1;
    let top_shift = top * 8;
    let top_xor = if signed { " ^ 0x80u" } else { "" };

    // 1. Insertion sort for tiny leaf buckets (<= 32)
    writeln!(
        out,
        "KR_UNUSED static inline void kr_radix_ins_{suffix}({c_ty}* restrict a, size_t n) {{\n\
         \x20   for (size_t i = 1u; i < n; i++) {{\n\
         \x20       {c_ty} v = a[i];\n\
         \x20       size_t j = i;\n\
         \x20       while (j > 0u && a[j - 1u] > v) {{ a[j] = a[j - 1u]; j--; }}\n\
         \x20       a[j] = v;\n\
         \x20   }}\n\
         }}\n"
    )
    .unwrap();

    // 2. 2-way unrolled single-byte histogram + full diff mask
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_count_{suffix}(\n\
         \x20   const {c_ty}* restrict src, size_t n, size_t hist[256], {u_ty}* out_diff, int byte_idx\n\
         ) {{\n\
         \x20   size_t h0[256], h1[256];\n\
         \x20   memset(h0, 0, sizeof(h0));\n\
         \x20   memset(h1, 0, sizeof(h1));\n\
         \x20   {u_ty} first = ({u_ty})src[0];\n\
         \x20   {u_ty} diff = 0u;\n\
         \x20   size_t i = 0u, n2 = n & ~(size_t)1u;\n\
         \x20   if (byte_idx == {top}) {{\n\
         \x20       for (; i < n2; i += 2u) {{\n\
         \x20           {u_ty} u0 = ({u_ty})src[i], u1 = ({u_ty})src[i + 1u];\n\
         \x20           diff |= (u0 ^ first) | (u1 ^ first);\n\
         \x20           h0[(u0 >> {top_shift}){top_xor}]++;\n\
         \x20           h1[(u1 >> {top_shift}){top_xor}]++;\n\
         \x20       }}\n\
         \x20       if (i < n) {{\n\
         \x20           {u_ty} u0 = ({u_ty})src[i];\n\
         \x20           diff |= u0 ^ first;\n\
         \x20           h0[(u0 >> {top_shift}){top_xor}]++;\n\
         \x20       }}\n\
         \x20   }} else if (byte_idx == 0) {{\n\
         \x20       for (; i < n2; i += 2u) {{\n\
         \x20           {u_ty} u0 = ({u_ty})src[i], u1 = ({u_ty})src[i + 1u];\n\
         \x20           diff |= (u0 ^ first) | (u1 ^ first);\n\
         \x20           h0[u0 & 0xFFu]++;\n\
         \x20           h1[u1 & 0xFFu]++;\n\
         \x20       }}\n\
         \x20       if (i < n) {{\n\
         \x20           {u_ty} u0 = ({u_ty})src[i];\n\
         \x20           diff |= u0 ^ first;\n\
         \x20           h0[u0 & 0xFFu]++;\n\
         \x20       }}\n\
         \x20   }} else {{\n\
         \x20       unsigned shift = (unsigned)byte_idx * 8u;\n\
         \x20       for (; i < n2; i += 2u) {{\n\
         \x20           {u_ty} u0 = ({u_ty})src[i], u1 = ({u_ty})src[i + 1u];\n\
         \x20           diff |= (u0 ^ first) | (u1 ^ first);\n\
         \x20           h0[(u0 >> shift) & 0xFFu]++;\n\
         \x20           h1[(u1 >> shift) & 0xFFu]++;\n\
         \x20       }}\n\
         \x20       if (i < n) {{\n\
         \x20           {u_ty} u0 = ({u_ty})src[i];\n\
         \x20           diff |= u0 ^ first;\n\
         \x20           h0[(u0 >> shift) & 0xFFu]++;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   for (size_t b = 0u; b < 256u; b++) hist[b] = h0[b] + h1[b];\n\
         \x20   *out_diff = diff;\n\
         }}\n"
    )
    .unwrap();

    // 3. Large-array scatter with 2-bucket branchless register fast path
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_scatter_sz_{suffix}(\n\
         \x20   const {c_ty}* restrict src, {c_ty}* restrict dst, size_t n, const size_t hist[256], int byte_idx\n\
         ) {{\n\
         \x20   size_t non_empty = 0u, b0 = 0u, b1 = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       if (hist[b] != 0u) {{\n\
         \x20           if (non_empty == 0u) b0 = b;\n\
         \x20           else if (non_empty == 1u) b1 = b;\n\
         \x20           non_empty++;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   if (non_empty == 2u) {{\n\
         \x20       size_t o0 = 0u, o1 = hist[b0];\n\
         \x20       unsigned shift = (unsigned)byte_idx * 8u;\n\
         \x20       unsigned xmask = {};\n\
         \x20       for (size_t i = 0u; i < n; i++) {{\n\
         \x20           {c_ty} v = src[i];\n\
         \x20           size_t d = (size_t)((((({u_ty})v >> shift) & 0xFFu) ^ xmask));\n\
         \x20           size_t is1 = (size_t)(d == b1);\n\
         \x20           dst[is1 ? o1 : o0] = v;\n\
         \x20           o0 += 1u - is1;\n\
         \x20           o1 += is1;\n\
         \x20       }}\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   size_t off[256];\n\
         \x20   size_t sum = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{ off[b] = sum; sum += hist[b]; }}\n\
         \x20   switch (byte_idx) {{",
        if signed {
            format!("(byte_idx == {top}) ? 0x80u : 0u")
        } else {
            "0u".to_string()
        }
    )
    .unwrap();
    for b in 0..bytes {
        let be0 = byte_expr(&format!("({u_ty})v0"), b, top, signed);
        let be1 = byte_expr(&format!("({u_ty})v1"), b, top, signed);
        let be2 = byte_expr(&format!("({u_ty})v2"), b, top, signed);
        let be3 = byte_expr(&format!("({u_ty})v3"), b, top, signed);
        let bes = byte_expr(&format!("({u_ty})v"), b, top, signed);
        writeln!(
            out,
            "        case {b}: {{\n\
             \x20           size_t i = 0u, n4 = n & ~(size_t)3u;\n\
             \x20           for (; i < n4; i += 4u) {{\n\
             \x20               {c_ty} v0 = src[i], v1 = src[i + 1u], v2 = src[i + 2u], v3 = src[i + 3u];\n\
             \x20               size_t k0 = (size_t){be0}, k1 = (size_t){be1}, k2 = (size_t){be2}, k3 = (size_t){be3};\n\
             \x20               dst[off[k0]++] = v0; dst[off[k1]++] = v1; dst[off[k2]++] = v2; dst[off[k3]++] = v3;\n\
             \x20           }}\n\
             \x20           for (; i < n; i++) {{ {c_ty} v = src[i]; dst[off[{bes}]++] = v; }}\n\
             \x20           break;\n\
             \x20       }}"
        )
        .unwrap();
    }
    out.push_str("    }\n}\n\n");

    // 4. L2-hot u32-offset scatter for sub-buckets <= 65536
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_scatter_u32_{suffix}(\n\
         \x20   const {c_ty}* restrict src, {c_ty}* restrict dst, size_t n, const uint32_t hist[256], int byte_idx\n\
         ) {{\n\
         \x20   uint32_t off[256];\n\
         \x20   uint32_t sum = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{ off[b] = sum; sum += hist[b]; }}\n\
         \x20   switch (byte_idx) {{"
    )
    .unwrap();
    for b in 0..bytes {
        let be0 = byte_expr(&format!("({u_ty})v0"), b, top, signed);
        let be1 = byte_expr(&format!("({u_ty})v1"), b, top, signed);
        let be2 = byte_expr(&format!("({u_ty})v2"), b, top, signed);
        let be3 = byte_expr(&format!("({u_ty})v3"), b, top, signed);
        let bes = byte_expr(&format!("({u_ty})v"), b, top, signed);
        writeln!(
            out,
            "        case {b}: {{\n\
             \x20           size_t i = 0u, n4 = n & ~(size_t)3u;\n\
             \x20           for (; i < n4; i += 4u) {{\n\
             \x20               {c_ty} v0 = src[i], v1 = src[i + 1u], v2 = src[i + 2u], v3 = src[i + 3u];\n\
             \x20               size_t k0 = (size_t){be0}, k1 = (size_t){be1}, k2 = (size_t){be2}, k3 = (size_t){be3};\n\
             \x20               dst[off[k0]++] = v0; dst[off[k1]++] = v1; dst[off[k2]++] = v2; dst[off[k3]++] = v3;\n\
             \x20           }}\n\
             \x20           for (; i < n; i++) {{ {c_ty} v = src[i]; dst[off[{bes}]++] = v; }}\n\
             \x20           break;\n\
             \x20       }}"
        )
        .unwrap();
    }
    out.push_str("    }\n}\n\n");

    // 5. L2-resident 8-bit LSD for n <= 65536
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_lsd_u32_{suffix}(\n\
         \x20   {c_ty}* src, {c_ty}* tmp, {c_ty}* out, size_t n, int max_byte\n\
         ) {{\n\
         \x20   if (n <= 32u) {{\n\
         \x20       if (src != out) memcpy(out, src, n * sizeof({c_ty}));\n\
         \x20       kr_radix_ins_{suffix}(out, n);\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   uint32_t hist[{bytes}][256];\n\
         \x20   memset(hist, 0, (size_t)(max_byte + 1) * 256u * sizeof(uint32_t));\n\
         \x20   switch (max_byte) {{"
    )
    .unwrap();
    for mb in 0..bytes {
        writeln!(
            out,
            "        case {mb}:\n\
             \x20           for (size_t i = 0u; i < n; i++) {{\n\
             \x20               {u_ty} u = ({u_ty})src[i];"
        )
        .unwrap();
        for b in 0..=mb {
            let be = byte_expr("u", b, top, signed);
            writeln!(out, "                hist[{b}][{be}]++;").unwrap();
        }
        out.push_str("            }\n            break;\n");
    }
    writeln!(
        out,
        "    }}\n\
         \x20   {u_ty} first = ({u_ty})src[0];\n\
         \x20   {c_ty}* cur = src;\n\
         \x20   {c_ty}* nxt = tmp;\n\
         \x20   for (int b = 0; b <= max_byte; b++) {{\n\
         \x20       size_t fb = (size_t)((first >> ((unsigned)b * 8u)) & 0xFFu);{}\n\
         \x20       if ((size_t)hist[b][fb] == n) continue;\n\
         \x20       kr_radix_scatter_u32_{suffix}(cur, nxt, n, hist[b], b);\n\
         \x20       {c_ty}* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if (cur != out) memcpy(out, cur, n * sizeof({c_ty}));\n\
         }}\n",
        if signed {
            format!("\n        if (b == {top}) fb ^= 0x80u;")
        } else {
            String::new()
        }
    )
    .unwrap();

    // 6. Recursive cache-aware MSD into L2-hot LSD
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_msd_{suffix}(\n\
         \x20   {c_ty}* src, {c_ty}* tmp, {c_ty}* out, size_t n, int max_byte\n\
         ) {{\n\
         \x20   if (n <= 65536u) {{\n\
         \x20       kr_radix_lsd_u32_{suffix}(src, tmp, out, n, max_byte);\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   {u_ty} first = ({u_ty})src[0];\n\
         \x20   {u_ty} sdiff = 0u;\n\
         \x20   size_t step = n >> 6;\n\
         \x20   if (step == 0u) step = 1u;\n\
         \x20   for (size_t i = step; i < n; i += step) sdiff |= ({u_ty})src[i] ^ first;\n\
         \x20   sdiff |= ({u_ty})src[n - 1u] ^ first;\n\
         \x20   int guess = max_byte;\n\
         \x20   while (guess > 0 && ((sdiff >> ((unsigned)guess * 8u)) & 0xFFu) == 0u) guess--;\n\
         \x20   size_t hist[256];\n\
         \x20   {u_ty} diff = 0u;\n\
         \x20   kr_radix_count_{suffix}(src, n, hist, &diff, guess);\n\
         \x20   int top = max_byte;\n\
         \x20   while (top >= 0 && ((diff >> ((unsigned)top * 8u)) & 0xFFu) == 0u) top--;\n\
         \x20   if (top < 0) {{\n\
         \x20       if (src != out) memcpy(out, src, n * sizeof({c_ty}));\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   if (top != guess) {{\n\
         \x20       guess = top;\n\
         \x20       kr_radix_count_{suffix}(src, n, hist, &diff, guess);\n\
         \x20   }}\n\
         \x20   kr_radix_scatter_sz_{suffix}(src, tmp, n, hist, guess);\n\
         \x20   int next_b = guess - 1;\n\
         \x20   while (next_b >= 0 && ((diff >> ((unsigned)next_b * 8u)) & 0xFFu) == 0u) next_b--;\n\
         \x20   if (next_b < 0) {{\n\
         \x20       if (tmp != out) memcpy(out, tmp, n * sizeof({c_ty}));\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   size_t start = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       size_t cnt = hist[b];\n\
         \x20       if (cnt == 0u) continue;\n\
         \x20       if (cnt == 1u) {{\n\
         \x20           if (tmp != out) out[start] = tmp[start];\n\
         \x20       }} else {{\n\
         \x20           kr_radix_msd_{suffix}(tmp + start, src + start, out + start, cnt, next_b);\n\
         \x20       }}\n\
         \x20       start += cnt;\n\
         \x20   }}\n\
         }}\n"
    )
    .unwrap();

    // 7. Entry point
    writeln!(
        out,
        "KR_UNUSED static bool kr_radix_sort_{suffix}(KrList_{suffix}* l) {{\n\
         \x20   size_t n = l->len;\n\
         \x20   if (n < 256u) return false;\n\
         \x20   {c_ty}* data = l->data;"
    )
    .unwrap();
    emit_sorted_precheck(out, c_ty, "n");
    writeln!(
        out,
        "    if (n > SIZE_MAX / sizeof({c_ty})) kr_panic(\"out of memory\");\n\
         \x20   size_t bytes = n * sizeof({c_ty});\n\
         \x20   {c_ty}* buf = ({c_ty}*)kr_xmalloc(bytes);\n\
         \x20   kr_radix_msd_{suffix}(data, buf, data, n, {top});\n\
         \x20   kr_free(buf, bytes);\n\
         \x20   return true;\n\
         }}\n"
    )
    .unwrap();
}

/// Emits a strict-aliasing-safe unsigned 32-bit or 64-bit radix core operating over
/// `unsigned char*` buffers via `memcpy`, shared by `u32`/`f32` and `u64`/`f64`.
fn emit_raw_unsigned_core(out: &mut String, core_suf: &str, u_ty: &str, bytes: usize) {
    let top = bytes - 1;
    let top_shift = top * 8;

    writeln!(
        out,
        "KR_UNUSED static inline {u_ty} kr_radix_load_{core_suf}(const unsigned char* p, size_t idx) {{\n\
         \x20   {u_ty} v;\n\
         \x20   memcpy(&v, p + idx * sizeof({u_ty}), sizeof({u_ty}));\n\
         \x20   return v;\n\
         }}\n\
         KR_UNUSED static inline void kr_radix_store_{core_suf}(unsigned char* p, size_t idx, {u_ty} v) {{\n\
         \x20   memcpy(p + idx * sizeof({u_ty}), &v, sizeof({u_ty}));\n\
         }}\n\
         KR_UNUSED static inline void kr_radix_ins_raw_{core_suf}(unsigned char* a, size_t n) {{\n\
         \x20   for (size_t i = 1u; i < n; i++) {{\n\
         \x20       {u_ty} v = kr_radix_load_{core_suf}(a, i);\n\
         \x20       size_t j = i;\n\
         \x20       while (j > 0u) {{\n\
         \x20           {u_ty} prev = kr_radix_load_{core_suf}(a, j - 1u);\n\
         \x20           if (prev <= v) break;\n\
         \x20           kr_radix_store_{core_suf}(a, j, prev);\n\
         \x20           j--;\n\
         \x20       }}\n\
         \x20       kr_radix_store_{core_suf}(a, j, v);\n\
         \x20   }}\n\
         }}\n"
    )
    .unwrap();

    writeln!(
        out,
        "KR_UNUSED static void kr_radix_count_raw_{core_suf}(\n\
         \x20   const unsigned char* restrict src, size_t n, size_t hist[256], {u_ty}* out_diff, int byte_idx\n\
         ) {{\n\
         \x20   size_t h0[256], h1[256];\n\
         \x20   memset(h0, 0, sizeof(h0));\n\
         \x20   memset(h1, 0, sizeof(h1));\n\
         \x20   {u_ty} first = kr_radix_load_{core_suf}(src, 0u);\n\
         \x20   {u_ty} diff = 0u;\n\
         \x20   size_t i = 0u, n2 = n & ~(size_t)1u;\n\
         \x20   if (byte_idx == {top}) {{\n\
         \x20       for (; i < n2; i += 2u) {{\n\
         \x20           {u_ty} u0 = kr_radix_load_{core_suf}(src, i), u1 = kr_radix_load_{core_suf}(src, i + 1u);\n\
         \x20           diff |= (u0 ^ first) | (u1 ^ first);\n\
         \x20           h0[u0 >> {top_shift}]++;\n\
         \x20           h1[u1 >> {top_shift}]++;\n\
         \x20       }}\n\
         \x20       if (i < n) {{\n\
         \x20           {u_ty} u0 = kr_radix_load_{core_suf}(src, i);\n\
         \x20           diff |= u0 ^ first;\n\
         \x20           h0[u0 >> {top_shift}]++;\n\
         \x20       }}\n\
         \x20   }} else if (byte_idx == 0) {{\n\
         \x20       for (; i < n2; i += 2u) {{\n\
         \x20           {u_ty} u0 = kr_radix_load_{core_suf}(src, i), u1 = kr_radix_load_{core_suf}(src, i + 1u);\n\
         \x20           diff |= (u0 ^ first) | (u1 ^ first);\n\
         \x20           h0[u0 & 0xFFu]++;\n\
         \x20           h1[u1 & 0xFFu]++;\n\
         \x20       }}\n\
         \x20       if (i < n) {{\n\
         \x20           {u_ty} u0 = kr_radix_load_{core_suf}(src, i);\n\
         \x20           diff |= u0 ^ first;\n\
         \x20           h0[u0 & 0xFFu]++;\n\
         \x20       }}\n\
         \x20   }} else {{\n\
         \x20       unsigned shift = (unsigned)byte_idx * 8u;\n\
         \x20       for (; i < n2; i += 2u) {{\n\
         \x20           {u_ty} u0 = kr_radix_load_{core_suf}(src, i), u1 = kr_radix_load_{core_suf}(src, i + 1u);\n\
         \x20           diff |= (u0 ^ first) | (u1 ^ first);\n\
         \x20           h0[(u0 >> shift) & 0xFFu]++;\n\
         \x20           h1[(u1 >> shift) & 0xFFu]++;\n\
         \x20       }}\n\
         \x20       if (i < n) {{\n\
         \x20           {u_ty} u0 = kr_radix_load_{core_suf}(src, i);\n\
         \x20           diff |= u0 ^ first;\n\
         \x20           h0[(u0 >> shift) & 0xFFu]++;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   for (size_t b = 0u; b < 256u; b++) hist[b] = h0[b] + h1[b];\n\
         \x20   *out_diff = diff;\n\
         }}\n"
    )
    .unwrap();

    writeln!(
        out,
        "KR_UNUSED static void kr_radix_scatter_sz_raw_{core_suf}(\n\
         \x20   const unsigned char* restrict src, unsigned char* restrict dst, size_t n, const size_t hist[256], int byte_idx\n\
         ) {{\n\
         \x20   size_t non_empty = 0u, b0 = 0u, b1 = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       if (hist[b] != 0u) {{\n\
         \x20           if (non_empty == 0u) b0 = b;\n\
         \x20           else if (non_empty == 1u) b1 = b;\n\
         \x20           non_empty++;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   if (non_empty == 2u) {{\n\
         \x20       size_t o0 = 0u, o1 = hist[b0];\n\
         \x20       unsigned shift = (unsigned)byte_idx * 8u;\n\
         \x20       for (size_t i = 0u; i < n; i++) {{\n\
         \x20           {u_ty} v = kr_radix_load_{core_suf}(src, i);\n\
         \x20           size_t is1 = (size_t)(((v >> shift) & 0xFFu) == b1);\n\
         \x20           kr_radix_store_{core_suf}(dst, is1 ? o1 : o0, v);\n\
         \x20           o0 += 1u - is1;\n\
         \x20           o1 += is1;\n\
         \x20       }}\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   size_t off[256];\n\
         \x20   size_t sum = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{ off[b] = sum; sum += hist[b]; }}\n\
         \x20   switch (byte_idx) {{"
    )
    .unwrap();
    for b in 0..bytes {
        let be0 = byte_expr("v0", b, top, false);
        let be1 = byte_expr("v1", b, top, false);
        let be2 = byte_expr("v2", b, top, false);
        let be3 = byte_expr("v3", b, top, false);
        let bes = byte_expr("v", b, top, false);
        writeln!(
            out,
            "        case {b}: {{\n\
             \x20           size_t i = 0u, n4 = n & ~(size_t)3u;\n\
             \x20           for (; i < n4; i += 4u) {{\n\
             \x20               {u_ty} v0 = kr_radix_load_{core_suf}(src, i), v1 = kr_radix_load_{core_suf}(src, i + 1u),\n\
             \x20                      v2 = kr_radix_load_{core_suf}(src, i + 2u), v3 = kr_radix_load_{core_suf}(src, i + 3u);\n\
             \x20               size_t k0 = (size_t){be0}, k1 = (size_t){be1}, k2 = (size_t){be2}, k3 = (size_t){be3};\n\
             \x20               kr_radix_store_{core_suf}(dst, off[k0]++, v0);\n\
             \x20               kr_radix_store_{core_suf}(dst, off[k1]++, v1);\n\
             \x20               kr_radix_store_{core_suf}(dst, off[k2]++, v2);\n\
             \x20               kr_radix_store_{core_suf}(dst, off[k3]++, v3);\n\
             \x20           }}\n\
             \x20           for (; i < n; i++) {{ {u_ty} v = kr_radix_load_{core_suf}(src, i); kr_radix_store_{core_suf}(dst, off[{bes}]++, v); }}\n\
             \x20           break;\n\
             \x20       }}"
        )
        .unwrap();
    }
    out.push_str("    }\n}\n\n");

    writeln!(
        out,
        "KR_UNUSED static void kr_radix_scatter_u32_raw_{core_suf}(\n\
         \x20   const unsigned char* restrict src, unsigned char* restrict dst, size_t n, const uint32_t hist[256], int byte_idx\n\
         ) {{\n\
         \x20   uint32_t off[256];\n\
         \x20   uint32_t sum = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{ off[b] = sum; sum += hist[b]; }}\n\
         \x20   switch (byte_idx) {{"
    )
    .unwrap();
    for b in 0..bytes {
        let be0 = byte_expr("v0", b, top, false);
        let be1 = byte_expr("v1", b, top, false);
        let be2 = byte_expr("v2", b, top, false);
        let be3 = byte_expr("v3", b, top, false);
        let bes = byte_expr("v", b, top, false);
        writeln!(
            out,
            "        case {b}: {{\n\
             \x20           size_t i = 0u, n4 = n & ~(size_t)3u;\n\
             \x20           for (; i < n4; i += 4u) {{\n\
             \x20               {u_ty} v0 = kr_radix_load_{core_suf}(src, i), v1 = kr_radix_load_{core_suf}(src, i + 1u),\n\
             \x20                      v2 = kr_radix_load_{core_suf}(src, i + 2u), v3 = kr_radix_load_{core_suf}(src, i + 3u);\n\
             \x20               size_t k0 = (size_t){be0}, k1 = (size_t){be1}, k2 = (size_t){be2}, k3 = (size_t){be3};\n\
             \x20               kr_radix_store_{core_suf}(dst, off[k0]++, v0);\n\
             \x20               kr_radix_store_{core_suf}(dst, off[k1]++, v1);\n\
             \x20               kr_radix_store_{core_suf}(dst, off[k2]++, v2);\n\
             \x20               kr_radix_store_{core_suf}(dst, off[k3]++, v3);\n\
             \x20           }}\n\
             \x20           for (; i < n; i++) {{ {u_ty} v = kr_radix_load_{core_suf}(src, i); kr_radix_store_{core_suf}(dst, off[{bes}]++, v); }}\n\
             \x20           break;\n\
             \x20       }}"
        )
        .unwrap();
    }
    out.push_str("    }\n}\n\n");

    writeln!(
        out,
        "KR_UNUSED static void kr_radix_lsd_u32_raw_{core_suf}(\n\
         \x20   unsigned char* src, unsigned char* tmp, unsigned char* out, size_t n, int max_byte\n\
         ) {{\n\
         \x20   if (n <= 32u) {{\n\
         \x20       if (src != out) memcpy(out, src, n * sizeof({u_ty}));\n\
         \x20       kr_radix_ins_raw_{core_suf}(out, n);\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   uint32_t hist[{bytes}][256];\n\
         \x20   memset(hist, 0, (size_t)(max_byte + 1) * 256u * sizeof(uint32_t));\n\
         \x20   switch (max_byte) {{"
    )
    .unwrap();
    for mb in 0..bytes {
        writeln!(
            out,
            "        case {mb}:\n\
             \x20           for (size_t i = 0u; i < n; i++) {{\n\
             \x20               {u_ty} u = kr_radix_load_{core_suf}(src, i);"
        )
        .unwrap();
        for b in 0..=mb {
            let be = byte_expr("u", b, top, false);
            writeln!(out, "                hist[{b}][{be}]++;").unwrap();
        }
        out.push_str("            }\n            break;\n");
    }
    writeln!(
        out,
        "    }}\n\
         \x20   {u_ty} first = kr_radix_load_{core_suf}(src, 0u);\n\
         \x20   unsigned char* cur = src;\n\
         \x20   unsigned char* nxt = tmp;\n\
         \x20   for (int b = 0; b <= max_byte; b++) {{\n\
         \x20       size_t fb = (size_t)((first >> ((unsigned)b * 8u)) & 0xFFu);\n\
         \x20       if ((size_t)hist[b][fb] == n) continue;\n\
         \x20       kr_radix_scatter_u32_raw_{core_suf}(cur, nxt, n, hist[b], b);\n\
         \x20       unsigned char* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if (cur != out) memcpy(out, cur, n * sizeof({u_ty}));\n\
         }}\n"
    )
    .unwrap();

    writeln!(
        out,
        "KR_UNUSED static void kr_radix_msd_raw_{core_suf}(\n\
         \x20   unsigned char* src, unsigned char* tmp, unsigned char* out, size_t n, int max_byte\n\
         ) {{\n\
         \x20   if (n <= 65536u) {{\n\
         \x20       kr_radix_lsd_u32_raw_{core_suf}(src, tmp, out, n, max_byte);\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   {u_ty} first = kr_radix_load_{core_suf}(src, 0u);\n\
         \x20   {u_ty} sdiff = 0u;\n\
         \x20   size_t step = n >> 6;\n\
         \x20   if (step == 0u) step = 1u;\n\
         \x20   for (size_t i = step; i < n; i += step) sdiff |= kr_radix_load_{core_suf}(src, i) ^ first;\n\
         \x20   sdiff |= kr_radix_load_{core_suf}(src, n - 1u) ^ first;\n\
         \x20   int guess = max_byte;\n\
         \x20   while (guess > 0 && ((sdiff >> ((unsigned)guess * 8u)) & 0xFFu) == 0u) guess--;\n\
         \x20   size_t hist[256];\n\
         \x20   {u_ty} diff = 0u;\n\
         \x20   kr_radix_count_raw_{core_suf}(src, n, hist, &diff, guess);\n\
         \x20   int top = max_byte;\n\
         \x20   while (top >= 0 && ((diff >> ((unsigned)top * 8u)) & 0xFFu) == 0u) top--;\n\
         \x20   if (top < 0) {{\n\
         \x20       if (src != out) memcpy(out, src, n * sizeof({u_ty}));\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   if (top != guess) {{\n\
         \x20       guess = top;\n\
         \x20       kr_radix_count_raw_{core_suf}(src, n, hist, &diff, guess);\n\
         \x20   }}\n\
         \x20   kr_radix_scatter_sz_raw_{core_suf}(src, tmp, n, hist, guess);\n\
         \x20   int next_b = guess - 1;\n\
         \x20   while (next_b >= 0 && ((diff >> ((unsigned)next_b * 8u)) & 0xFFu) == 0u) next_b--;\n\
         \x20   if (next_b < 0) {{\n\
         \x20       if (tmp != out) memcpy(out, tmp, n * sizeof({u_ty}));\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   size_t start = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       size_t cnt = hist[b];\n\
         \x20       if (cnt == 0u) continue;\n\
         \x20       size_t off_bytes = start * sizeof({u_ty});\n\
         \x20       if (cnt == 1u) {{\n\
         \x20           if (tmp != out) kr_radix_store_{core_suf}(out, start, kr_radix_load_{core_suf}(tmp, start));\n\
         \x20       }} else {{\n\
         \x20           kr_radix_msd_raw_{core_suf}(tmp + off_bytes, src + off_bytes, out + off_bytes, cnt, next_b);\n\
         \x20       }}\n\
         \x20       start += cnt;\n\
         \x20   }}\n\
         }}\n"
    )
    .unwrap();
}

/// Entry point for `u32` and `u64`, delegating to the shared unsigned raw-byte radix core.
fn emit_raw_unsigned_entry(
    out: &mut String,
    suffix: &str,
    u_ty: &str,
    core_suf: &str,
    bytes: usize,
) {
    let top = bytes - 1;
    writeln!(
        out,
        "KR_UNUSED static bool kr_radix_sort_{suffix}(KrList_{suffix}* l) {{\n\
         \x20   size_t n = l->len;\n\
         \x20   if (n < 256u) return false;\n\
         \x20   {u_ty}* data = l->data;"
    )
    .unwrap();
    emit_sorted_precheck(out, u_ty, "n");
    writeln!(
        out,
        "    if (n > SIZE_MAX / sizeof({u_ty})) kr_panic(\"out of memory\");\n\
         \x20   size_t bytes = n * sizeof({u_ty});\n\
         \x20   unsigned char* buf = (unsigned char*)kr_xmalloc(bytes);\n\
         \x20   kr_radix_msd_raw_{core_suf}((unsigned char*)data, buf, (unsigned char*)data, n, {top});\n\
         \x20   kr_free(buf, bytes);\n\
         \x20   return true;\n\
         }}\n"
    )
    .unwrap();
}

/// Entry point for IEEE-754 `f32` and `f64`:
/// 1. Partitions all NaNs to `[end..n)` while preserving their bit patterns.
/// 2. Falls through to PDQSort if `end < 256` (or returns immediately if `end <= 1`).
/// 3. Pre-checks already-sorted / reverse-sorted on `[0..end)`.
/// 4. Bijectively maps non-NaN IEEE-754 bits to order-preserving unsigned keys via
///    Michael Herf's transform (strict-aliasing-safe via `memcpy`), sorts via the
///    shared unsigned radix core, and restores exact IEEE-754 bit patterns.
fn emit_float_sort(
    out: &mut String,
    suffix: &str,
    c_ty: &str,
    core_suf: &str,
    u_ty: &str,
    bytes: usize,
) {
    let top = bytes - 1;
    let top_shift = top * 8;
    let sign_shift = bytes * 8 - 1;
    let one_lit = if bytes == 8 { "1ULL" } else { "1u" };
    let zero_lit = if bytes == 8 { "0ULL" } else { "0u" };

    writeln!(
        out,
        "_Static_assert(sizeof({c_ty}) == sizeof({u_ty}), \"IEEE-754 float size mismatch\");\n\
         KR_UNUSED static inline {u_ty} kr_radix_{suffix}_to_ord({u_ty} u) {{\n\
         \x20   {u_ty} mask = ({zero_lit} - (u >> {sign_shift})) | ({one_lit} << {sign_shift});\n\
         \x20   return u ^ mask;\n\
         }}\n\
         KR_UNUSED static inline {u_ty} kr_radix_ord_to_{suffix}({u_ty} u) {{\n\
         \x20   {u_ty} mask = ((u >> {sign_shift}) - {one_lit}) | ({one_lit} << {sign_shift});\n\
         \x20   return u ^ mask;\n\
         }}\n\
         KR_UNUSED static bool kr_radix_sort_{suffix}(KrList_{suffix}* l) {{\n\
         \x20   size_t n = l->len;\n\
         \x20   if (n < 256u) return false;\n\
         \x20   {c_ty}* data = l->data;\n\
         \x20   size_t i = 0u;\n\
         \x20   while (i < n && !isnan(data[i])) i++;\n\
         \x20   size_t end = n;\n\
         \x20   while (i < end) {{\n\
         \x20       if (isnan(data[i])) {{\n\
         \x20           end--;\n\
         \x20           {c_ty} _t = data[i];\n\
         \x20           data[i] = data[end];\n\
         \x20           data[end] = _t;\n\
         \x20       }} else {{\n\
         \x20           i++;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   if (end <= 1u) return true;\n\
         \x20   if (end < 256u) return false;"
    )
    .unwrap();
    emit_sorted_precheck(out, c_ty, "end");
    writeln!(
        out,
        "    if (end > SIZE_MAX / sizeof({u_ty})) kr_panic(\"out of memory\");\n\
         \x20   size_t bytes = end * sizeof({u_ty});\n\
         \x20   unsigned char* buf = (unsigned char*)kr_xmalloc(bytes);\n\
         \x20   unsigned char* raw = (unsigned char*)data;\n\
         \x20   if (end > 65536u) {{\n\
         \x20       size_t h0[256], h1[256];\n\
         \x20       memset(h0, 0, sizeof(h0));\n\
         \x20       memset(h1, 0, sizeof(h1));\n\
         \x20       {u_ty} first_raw;\n\
         \x20       memcpy(&first_raw, &data[0], sizeof(first_raw));\n\
         \x20       {u_ty} first = kr_radix_{suffix}_to_ord(first_raw);\n\
         \x20       {u_ty} diff = 0u;\n\
         \x20       size_t k = 0u, end2 = end & ~(size_t)1u;\n\
         \x20       for (; k < end2; k += 2u) {{\n\
         \x20           {u_ty} r0, r1;\n\
         \x20           memcpy(&r0, &data[k], sizeof(r0));\n\
         \x20           memcpy(&r1, &data[k + 1u], sizeof(r1));\n\
         \x20           {u_ty} o0 = kr_radix_{suffix}_to_ord(r0);\n\
         \x20           {u_ty} o1 = kr_radix_{suffix}_to_ord(r1);\n\
         \x20           kr_radix_store_{core_suf}(buf, k, o0);\n\
         \x20           kr_radix_store_{core_suf}(buf, k + 1u, o1);\n\
         \x20           diff |= (o0 ^ first) | (o1 ^ first);\n\
         \x20           h0[o0 >> {top_shift}]++;\n\
         \x20           h1[o1 >> {top_shift}]++;\n\
         \x20       }}\n\
         \x20       if (k < end) {{\n\
         \x20           {u_ty} r0;\n\
         \x20           memcpy(&r0, &data[k], sizeof(r0));\n\
         \x20           {u_ty} o0 = kr_radix_{suffix}_to_ord(r0);\n\
         \x20           kr_radix_store_{core_suf}(buf, k, o0);\n\
         \x20           diff |= o0 ^ first;\n\
         \x20           h0[o0 >> {top_shift}]++;\n\
         \x20       }}\n\
         \x20       int top = {top};\n\
         \x20       while (top >= 0 && ((diff >> ((unsigned)top * 8u)) & 0xFFu) == 0u) top--;\n\
         \x20       if (top == {top}) {{\n\
         \x20           size_t hist[256];\n\
         \x20           for (size_t b = 0u; b < 256u; b++) hist[b] = h0[b] + h1[b];\n\
         \x20           kr_radix_scatter_sz_raw_{core_suf}(buf, raw, end, hist, {top});\n\
         \x20           int next_b = {top} - 1;\n\
         \x20           while (next_b >= 0 && ((diff >> ((unsigned)next_b * 8u)) & 0xFFu) == 0u) next_b--;\n\
         \x20           if (next_b < 0) {{\n\
         \x20               for (size_t j = 0u; j < end; j++) {{\n\
         \x20                   {u_ty} orig = kr_radix_ord_to_{suffix}(kr_radix_load_{core_suf}(raw, j));\n\
         \x20                   {c_ty} d;\n\
         \x20                   memcpy(&d, &orig, sizeof(d));\n\
         \x20                   data[j] = d;\n\
         \x20               }}\n\
         \x20               kr_free(buf, bytes);\n\
         \x20               return true;\n\
         \x20           }}\n\
         \x20           size_t start = 0u;\n\
         \x20           for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20               size_t cnt = hist[b];\n\
         \x20               if (cnt == 0u) continue;\n\
         \x20               size_t off_bytes = start * sizeof({u_ty});\n\
         \x20               if (cnt == 1u) {{\n\
         \x20                   kr_radix_store_{core_suf}(buf, start, kr_radix_load_{core_suf}(raw, start));\n\
         \x20               }} else {{\n\
         \x20                   kr_radix_msd_raw_{core_suf}(raw + off_bytes, buf + off_bytes, buf + off_bytes, cnt, next_b);\n\
         \x20               }}\n\
         \x20               start += cnt;\n\
         \x20           }}\n\
         \x20       }} else if (top >= 0) {{\n\
         \x20           kr_radix_msd_raw_{core_suf}(buf, raw, buf, end, top);\n\
         \x20       }}\n\
         \x20   }} else {{\n\
         \x20       for (size_t k = 0u; k < end; k++) {{\n\
         \x20           {u_ty} r0;\n\
         \x20           memcpy(&r0, &data[k], sizeof(r0));\n\
         \x20           kr_radix_store_{core_suf}(buf, k, kr_radix_{suffix}_to_ord(r0));\n\
         \x20       }}\n\
         \x20       kr_radix_lsd_u32_raw_{core_suf}(buf, raw, buf, end, {top});\n\
         \x20   }}\n\
         \x20   for (size_t k = 0u; k < end; k++) {{\n\
         \x20       {u_ty} orig = kr_radix_ord_to_{suffix}(kr_radix_load_{core_suf}(buf, k));\n\
         \x20       {c_ty} d;\n\
         \x20       memcpy(&d, &orig, sizeof(d));\n\
         \x20       data[k] = d;\n\
         \x20   }}\n\
         \x20   kr_free(buf, bytes);\n\
         \x20   return true;\n\
         }}\n"
    )
    .unwrap();
}
