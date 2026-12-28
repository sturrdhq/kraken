//! Specialized O(n) bounded-memory radix sort emitter for `std/collections::sort`
//! on primitive integer and IEEE-754 float lists, and a sort for lists of texts
//! (`c_code/sort_texts.h`), which takes the place of the whole body.
//!
//! Only activates for monomorphizations of the standard library's
//! `collections::sort[T]` on eligible primitive types (`i8`, `u8`, `i16`, `u16`,
//! `i32`, `u32`, `i64`, `u64`, `isize`, `usize`, `f32`, `f64`). Lists shorter
//! than 256 elements (or float lists with fewer than 256 non-NaN elements) fall
//! through to the existing PDQSort body with zero scratch allocation.
//!
//! Peak heap scratch memory is strictly O(1)-bounded at `<= 512 KB`:
//! - `i8`/`u8`: 0 bytes heap scratch (stack counting sort + `memset` fill).
//! - `i16`/`u16`: `<= 128 KB` 2-pass LSD for `n <= 65536`; single-pass 16-bit
//!   counting sort (`256 KB` for `n <= UINT32_MAX`, `512 KB` above) for larger inputs.
//! - `i32`/`u32`/`i64`/`u64`/`isize`/`usize`/`f32`/`f64`: single bounded scratch
//!   buffer of `min(n, 65536) * sizeof(T)` (`<= 256 KB` for 4-byte types,
//!   `<= 512 KB` for 8-byte types), using bit-aligned in-place block-buffered MSD
//!   (IPS2Ra) with dominant-value 3-way and 2-bucket branchless fast paths above
//!   `65536`, and L2-resident multi-width LSD below `65536`. Floats transform
//!   in-place via `memcpy` without any O(n) buffer.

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
            Self::Str => "str",
            Self::StrView => "&str",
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
            Self::Str => "kr_sort_texts_str",
            Self::StrView => "kr_sort_texts_view",
        }
    }

    fn is_text(self) -> bool {
        matches!(self, Self::Str | Self::StrView)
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
                | IrInst::Reserve { .. }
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
    let name = kind.helper_name();
    Some(if kind.is_text() {
        format!("    {name}(v{param_id}->data, v{param_id}->len);\n    return;\n")
    } else {
        format!("    if ({name}(v{param_id})) return;\n")
    })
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
    for (kind, item, end) in [(RadixKind::Str, "KrStr", "str"), (RadixKind::StrView, "KrStrView", "view")] {
        if seen.contains(&kind) {
            // Without the comment for the readers of the template.
            let code = include_str!("c_code/sort_texts.h").split_once("*/\n").expect("a comment").1;
            let code = code.replace("_X", &format!("_{end}"));
            writeln!(out, "typedef {item} ITEM_{end};\n{code}").unwrap();
        }
    }
    kinds.retain(|kind| !kind.is_text());
    if kinds.is_empty() {
        return;
    }

    out.push_str(
        "/* ============================================================================\n\
         \x20* Specialized O(n) Bounded-Memory Radix Sort Helpers\n\
         \x20* ============================================================================ */\n\n\
         #ifndef KR_RADIX_PREFETCH\n\
         #if defined(__GNUC__) || defined(__clang__)\n\
         #define KR_RADIX_PREFETCH(p) __builtin_prefetch((p), 1, 0)\n\
         #else\n\
         #define KR_RADIX_PREFETCH(p) ((void)(p))\n\
         #endif\n\
         #endif\n\n",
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
            RadixKind::Str | RadixKind::StrView => {}
        }
    }
}

/// Emits a portable highest-set-bit helper (`-1` when `x == 0`, else `0 .. bytes*8 - 1`).
fn emit_hibit_helper(out: &mut String, fn_name: &str, u_ty: &str, bytes: usize) {
    let clz_expr = if bytes == 8 {
        "(int)(sizeof(unsigned long long) * 8u - 1u) - __builtin_clzll((unsigned long long)x)"
    } else {
        "(int)(sizeof(unsigned int) * 8u - 1u) - __builtin_clz((unsigned int)x)"
    };
    writeln!(
        out,
        "KR_UNUSED static inline int {fn_name}({u_ty} x) {{\n\
         \x20   if (x == 0u) return -1;\n\
         #if defined(__GNUC__) || defined(__clang__)\n\
         \x20   return {clz_expr};\n\
         #else\n\
         \x20   int b = 0;\n\
         \x20   while (x >>= 1u) b++;\n\
         \x20   return b;\n\
         #endif\n\
         }}\n"
    )
    .unwrap();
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

/// 1-byte counting sort for `i8` and `u8` (zero heap scratch, `memset` writeback).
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
        "KR_UNUSED static void kr_radix_scatter_{suffix}(\n\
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
         KR_UNUSED static bool kr_radix_sort_{suffix}(KrList_{suffix}* l) {{\n\
         \x20   size_t n = l->len;\n\
         \x20   if (n < 256u) return false;\n\
         \x20   {c_ty}* data = l->data;"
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
         \x20           return true;\n\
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
         \x20       return true;\n\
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
         \x20   if (!do0 && !do1) return true;\n\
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

/// Emits a specialized unsigned-chunk scatter helper for typed integer slices.
fn emit_typed_chunk_scatter(
    out: &mut String,
    fn_name: &str,
    c_ty: &str,
    u_ty: &str,
    nbits: usize,
    shift: usize,
) {
    let nbins = 1usize << nbits;
    let mask = nbins - 1;
    let extract = |var: &str| {
        if shift == 0 {
            format!("(({u_ty}){var} & {mask:#X}u)")
        } else {
            format!("((({u_ty}){var} >> {shift}) & {mask:#X}u)")
        }
    };
    let e0 = extract("v0");
    let e1 = extract("v1");
    let e2 = extract("v2");
    let e3 = extract("v3");
    let es = extract("v");
    writeln!(
        out,
        "KR_UNUSED static void {fn_name}(\n\
         \x20   const {c_ty}* restrict src, {c_ty}* restrict dst, size_t n, const uint32_t hist[{nbins}]\n\
         ) {{\n\
         \x20   uint32_t off[{nbins}];\n\
         \x20   uint32_t sum = 0u;\n\
         \x20   for (size_t b = 0u; b < {nbins}u; b++) {{ off[b] = sum; sum += hist[b]; }}\n\
         \x20   size_t i = 0u, n4 = n & ~(size_t)3u;\n\
         \x20   for (; i < n4; i += 4u) {{\n\
         \x20       {c_ty} v0 = src[i], v1 = src[i + 1u], v2 = src[i + 2u], v3 = src[i + 3u];\n\
         \x20       size_t k0 = (size_t){e0}, k1 = (size_t){e1}, k2 = (size_t){e2}, k3 = (size_t){e3};\n\
         \x20       dst[off[k0]++] = v0; dst[off[k1]++] = v1; dst[off[k2]++] = v2; dst[off[k3]++] = v3;\n\
         \x20   }}\n\
         \x20   for (; i < n; i++) {{ {c_ty} v = src[i]; dst[off[(size_t){es}]++] = v; }}\n\
         }}\n"
    )
    .unwrap();
}

/// Emits hybrid bit-aligned in-place IPS2Ra MSD + bounded L2-resident multi-width LSD
/// radix sort operating directly on typed integer pointers (`i32`, `i64`, `isize`, `usize`).
fn emit_typed_int_radix(
    out: &mut String,
    suffix: &str,
    c_ty: &str,
    u_ty: &str,
    bytes: usize,
    signed: bool,
) {
    let top = bytes - 1;
    let bitwidth = bytes * 8;
    let top_shift = top * 8;
    let sign_shift = bitwidth - 1;
    let top_xor = if signed { " ^ 0x80u" } else { "" };
    let ips_b: usize = if bytes == 8 { 64 } else { 128 };
    let ips_bshift: usize = if bytes == 8 { 6 } else { 7 };

    emit_hibit_helper(out, &format!("kr_radix_hibit_{suffix}"), u_ty, bytes);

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

    // 2. Branchless BlockQuicksort 2-way partitions (< pivot and <= pivot)
    for (pname, left_bad, right_bad, left_ok, right_ok) in [
        ("lt", ">=", "<", "<", ">="),
        ("le", ">", "<=", "<=", ">"),
    ] {
        writeln!(
            out,
            "KR_UNUSED static size_t kr_radix_part_{pname}_{suffix}({c_ty}* data, size_t n, {c_ty} pivot) {{\n\
             \x20   uint8_t off_l[64], off_r[64];\n\
             \x20   size_t l = 0u, r = n;\n\
             \x20   size_t start_l = 0u, num_l = 0u, start_r = 0u, num_r = 0u;\n\
             \x20   while (r - l >= 128u) {{\n\
             \x20       if (num_l == 0u) {{\n\
             \x20           start_l = 0u;\n\
             \x20           for (uint8_t i = 0u; i < 64u; i++) {{\n\
             \x20               off_l[num_l] = i;\n\
             \x20               num_l += (size_t)(data[l + i] {left_bad} pivot);\n\
             \x20           }}\n\
             \x20       }}\n\
             \x20       if (num_r == 0u) {{\n\
             \x20           start_r = 0u;\n\
             \x20           size_t base = r - 64u;\n\
             \x20           for (uint8_t i = 0u; i < 64u; i++) {{\n\
             \x20               off_r[num_r] = i;\n\
             \x20               num_r += (size_t)(data[base + i] {right_bad} pivot);\n\
             \x20           }}\n\
             \x20       }}\n\
             \x20       size_t num = num_l < num_r ? num_l : num_r;\n\
             \x20       size_t base_r = r - 64u;\n\
             \x20       for (size_t k = 0u; k < num; k++) {{\n\
             \x20           size_t il = l + off_l[start_l + k];\n\
             \x20           size_t ir = base_r + off_r[start_r + k];\n\
             \x20           {c_ty} t = data[il]; data[il] = data[ir]; data[ir] = t;\n\
             \x20       }}\n\
             \x20       num_l -= num; start_l += num;\n\
             \x20       num_r -= num; start_r += num;\n\
             \x20       if (num_l == 0u) l += 64u;\n\
             \x20       if (num_r == 0u) r -= 64u;\n\
             \x20   }}\n\
             \x20   size_t i = l, j = r;\n\
             \x20   for (;;) {{\n\
             \x20       while (i < j && data[i] {left_ok} pivot) i++;\n\
             \x20       while (i < j && data[j - 1u] {right_ok} pivot) j--;\n\
             \x20       if (i >= j) break;\n\
             \x20       j--;\n\
             \x20       {c_ty} t = data[i]; data[i] = data[j]; data[j] = t;\n\
             \x20       i++;\n\
             \x20   }}\n\
             \x20   return i;\n\
             }}\n"
        )
        .unwrap();
    }

    // 3. L2-hot u32-offset 8-bit scatter for sub-buckets <= 65536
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
             \x20           for (; i < n; i++) {{ {c_ty} v = src[i]; dst[off[(size_t){bes}]++] = v; }}\n\
             \x20           break;\n\
             \x20       }}"
        )
        .unwrap();
    }
    out.push_str("    }\n}\n\n");

    // 4. Wide-radix L2-resident LSD fast paths (even pass count -> zero final copy!)
    // 24-bit 2-pass (12 + 12) for both 4-byte and 8-byte types (when 16 < max_bits <= 24, n >= 4096)
    emit_typed_chunk_scatter(out, &format!("kr_radix_sc12_0_{suffix}"), c_ty, u_ty, 12, 0);
    emit_typed_chunk_scatter(out, &format!("kr_radix_sc12_1_{suffix}"), c_ty, u_ty, 12, 12);
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_lsd24_{suffix}({c_ty}* data, {c_ty}* tmp, size_t n) {{\n\
         \x20   uint32_t h0[4096], h1[4096];\n\
         \x20   memset(h0, 0, sizeof(h0));\n\
         \x20   memset(h1, 0, sizeof(h1));\n\
         \x20   for (size_t i = 0u; i < n; i++) {{\n\
         \x20       {u_ty} u = ({u_ty})data[i];\n\
         \x20       h0[u & 0xFFFu]++;\n\
         \x20       h1[(u >> 12) & 0xFFFu]++;\n\
         \x20   }}\n\
         \x20   {u_ty} f = ({u_ty})data[0];\n\
         \x20   {c_ty}* cur = data;\n\
         \x20   {c_ty}* nxt = tmp;\n\
         \x20   if ((size_t)h0[f & 0xFFFu] != n) {{\n\
         \x20       kr_radix_sc12_0_{suffix}(cur, nxt, n, h0);\n\
         \x20       {c_ty}* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if ((size_t)h1[(f >> 12) & 0xFFFu] != n) {{\n\
         \x20       kr_radix_sc12_1_{suffix}(cur, nxt, n, h1);\n\
         \x20       {c_ty}* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if (cur != data) memcpy(data, cur, n * sizeof({c_ty}));\n\
         }}\n"
    )
    .unwrap();

    // 40-bit 4-pass (10 + 10 + 10 + 10) and 56-bit 6-pass (10 + 10 + 9 + 9 + 9 + 9) for 8-byte types
    if bytes == 8 {
        for (idx, (nbits, shift)) in [
            (10usize, 0usize),
            (10, 10),
            (9, 20),
            (9, 29),
            (9, 38),
            (9, 47),
        ]
        .iter()
        .enumerate()
        {
            emit_typed_chunk_scatter(
                out,
                &format!("kr_radix_sc56_{idx}_{suffix}"),
                c_ty,
                u_ty,
                *nbits,
                *shift,
            );
        }
        emit_typed_chunk_scatter(out, &format!("kr_radix_sc40_2_{suffix}"), c_ty, u_ty, 10, 20);
        emit_typed_chunk_scatter(out, &format!("kr_radix_sc40_3_{suffix}"), c_ty, u_ty, 10, 30);
        writeln!(
            out,
            "KR_UNUSED static void kr_radix_lsd40_{suffix}({c_ty}* data, {c_ty}* tmp, size_t n) {{\n\
             \x20   uint32_t h0[1024], h1[1024], h2[1024], h3[1024];\n\
             \x20   memset(h0, 0, sizeof(h0)); memset(h1, 0, sizeof(h1));\n\
             \x20   memset(h2, 0, sizeof(h2)); memset(h3, 0, sizeof(h3));\n\
             \x20   for (size_t i = 0u; i < n; i++) {{\n\
             \x20       {u_ty} u = ({u_ty})data[i];\n\
             \x20       h0[u & 0x3FFu]++;\n\
             \x20       h1[(u >> 10) & 0x3FFu]++;\n\
             \x20       h2[(u >> 20) & 0x3FFu]++;\n\
             \x20       h3[(u >> 30) & 0x3FFu]++;\n\
             \x20   }}\n\
             \x20   {u_ty} f = ({u_ty})data[0];\n\
             \x20   {c_ty}* cur = data;\n\
             \x20   {c_ty}* nxt = tmp;\n\
             \x20   if ((size_t)h0[f & 0x3FFu] != n) {{ kr_radix_sc56_0_{suffix}(cur, nxt, n, h0); {c_ty}* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h1[(f >> 10) & 0x3FFu] != n) {{ kr_radix_sc56_1_{suffix}(cur, nxt, n, h1); {c_ty}* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h2[(f >> 20) & 0x3FFu] != n) {{ kr_radix_sc40_2_{suffix}(cur, nxt, n, h2); {c_ty}* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h3[(f >> 30) & 0x3FFu] != n) {{ kr_radix_sc40_3_{suffix}(cur, nxt, n, h3); {c_ty}* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if (cur != data) memcpy(data, cur, n * sizeof({c_ty}));\n\
             }}\n\n\
             KR_UNUSED static void kr_radix_lsd56_{suffix}({c_ty}* data, {c_ty}* tmp, size_t n) {{\n\
             \x20   uint32_t h0[1024], h1[1024], h2[512], h3[512], h4[512], h5[512];\n\
             \x20   memset(h0, 0, sizeof(h0)); memset(h1, 0, sizeof(h1)); memset(h2, 0, sizeof(h2));\n\
             \x20   memset(h3, 0, sizeof(h3)); memset(h4, 0, sizeof(h4)); memset(h5, 0, sizeof(h5));\n\
             \x20   for (size_t i = 0u; i < n; i++) {{\n\
             \x20       {u_ty} u = ({u_ty})data[i];\n\
             \x20       h0[u & 0x3FFu]++;\n\
             \x20       h1[(u >> 10) & 0x3FFu]++;\n\
             \x20       h2[(u >> 20) & 0x1FFu]++;\n\
             \x20       h3[(u >> 29) & 0x1FFu]++;\n\
             \x20       h4[(u >> 38) & 0x1FFu]++;\n\
             \x20       h5[(u >> 47) & 0x1FFu]++;\n\
             \x20   }}\n\
             \x20   {u_ty} f = ({u_ty})data[0];\n\
             \x20   {c_ty}* cur = data;\n\
             \x20   {c_ty}* nxt = tmp;\n\
             \x20   if ((size_t)h0[f & 0x3FFu] != n) {{ kr_radix_sc56_0_{suffix}(cur, nxt, n, h0); {c_ty}* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h1[(f >> 10) & 0x3FFu] != n) {{ kr_radix_sc56_1_{suffix}(cur, nxt, n, h1); {c_ty}* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h2[(f >> 20) & 0x1FFu] != n) {{ kr_radix_sc56_2_{suffix}(cur, nxt, n, h2); {c_ty}* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h3[(f >> 29) & 0x1FFu] != n) {{ kr_radix_sc56_3_{suffix}(cur, nxt, n, h3); {c_ty}* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h4[(f >> 38) & 0x1FFu] != n) {{ kr_radix_sc56_4_{suffix}(cur, nxt, n, h4); {c_ty}* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h5[(f >> 47) & 0x1FFu] != n) {{ kr_radix_sc56_5_{suffix}(cur, nxt, n, h5); {c_ty}* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if (cur != data) memcpy(data, cur, n * sizeof({c_ty}));\n\
             }}\n"
        )
        .unwrap();
    }

    // 5. General L2-resident LSD dispatcher for n <= 65536
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_lsd_u32_{suffix}(\n\
         \x20   {c_ty}* data, {c_ty}* tmp, size_t n, int max_bits\n\
         ) {{\n\
         \x20   if (max_bits <= 0) return;\n\
         \x20   if (n <= 32u) {{\n\
         \x20       kr_radix_ins_{suffix}(data, n);\n\
         \x20       return;\n\
         \x20   }}"
    )
    .unwrap();
    if bytes == 8 {
        writeln!(
            out,
            "    if (max_bits <= 56 && max_bits > 48 && n >= 4096u) {{ kr_radix_lsd56_{suffix}(data, tmp, n); return; }}\n\
             \x20   if (max_bits <= 40 && max_bits > 32 && n >= 4096u) {{ kr_radix_lsd40_{suffix}(data, tmp, n); return; }}"
        )
        .unwrap();
    }
    writeln!(
        out,
        "    if (max_bits <= 10) {{\n\
         \x20       size_t nbins = (size_t)1u << (unsigned)max_bits;\n\
         \x20       if (n >= (nbins >> 1)) {{\n\
         \x20           {u_ty} mask = ({u_ty})(nbins - 1u);\n\
         \x20           {u_ty} prefix = ({u_ty})data[0] & ~mask;\n\
         \x20           uint32_t cnt[1024];\n\
         \x20           memset(cnt, 0, nbins * sizeof(uint32_t));\n\
         \x20           for (size_t i = 0u; i < n; i++) cnt[({u_ty})data[i] & mask]++;\n\
         \x20           size_t pos = 0u;\n\
         \x20           for (size_t k = 0u; k < nbins; k++) {{\n\
         \x20               uint32_t c = cnt[k];\n\
         \x20               if (c == 0u) continue;\n\
         \x20               {c_ty} val = ({c_ty})(prefix | ({u_ty})k);\n\
         \x20               for (uint32_t j = 0u; j < c; j++) data[pos + (size_t)j] = val;\n\
         \x20               pos += (size_t)c;\n\
         \x20           }}\n\
         \x20           return;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   if (max_bits <= 24 && max_bits > 16 && n >= 4096u) {{ kr_radix_lsd24_{suffix}(data, tmp, n); return; }}\n\
         \x20   int max_byte = (max_bits - 1) >> 3;\n\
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
             \x20               {u_ty} u = ({u_ty})data[i];"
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
         \x20   {u_ty} first = ({u_ty})data[0];\n\
         \x20   {c_ty}* cur = data;\n\
         \x20   {c_ty}* nxt = tmp;\n\
         \x20   for (int b = 0; b <= max_byte; b++) {{\n\
         \x20       size_t fb = (size_t)((first >> ((unsigned)b * 8u)) & 0xFFu);{}\n\
         \x20       if ((size_t)hist[b][fb] == n) continue;\n\
         \x20       kr_radix_scatter_u32_{suffix}(cur, nxt, n, hist[b], b);\n\
         \x20       {c_ty}* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if (cur != data) memcpy(data, cur, n * sizeof({c_ty}));\n\
         }}\n",
        if signed {
            format!("\n        if (b == {top}) fb ^= 0x80u;")
        } else {
            String::new()
        }
    )
    .unwrap();

    // 6. Bit-aligned in-place IPS2Ra block-buffered MSD partitioning
    let xmask_expr = if signed {
        format!("(shift == {top_shift}u) ? 0x80u : 0u")
    } else {
        "0u".to_string()
    };
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_ips2ra_{suffix}(\n\
         \x20   {c_ty}* restrict data, size_t n, unsigned shift, {c_ty}* restrict staging,\n\
         \x20   size_t count[256], {u_ty}* out_diff\n\
         ) {{\n\
         \x20   enum {{ B = {ips_b}u, BS = {ips_bshift}u }};\n\
         \x20   uint32_t buf_len[256];\n\
         \x20   memset(buf_len, 0, sizeof(buf_len));\n\
         \x20   memset(count, 0, 256u * sizeof(size_t));\n\
         \x20   {u_ty} first = ({u_ty})data[0];\n\
         \x20   {u_ty} diff = 0u;\n\
         \x20   size_t write_pos = 0u;\n\
         \x20   if (shift == {top_shift}u) {{\n\
         \x20       for (size_t i = 0u; i < n; i++) {{\n\
         \x20           {c_ty} v = data[i];\n\
         \x20           {u_ty} u = ({u_ty})v;\n\
         \x20           diff |= u ^ first;\n\
         \x20           size_t b = (size_t)((u >> {top_shift}){top_xor});\n\
         \x20           uint32_t len = buf_len[b];\n\
         \x20           staging[(b << BS) + len] = v;\n\
         \x20           len++;\n\
         \x20           if (KR_UNLIKELY(len == B)) {{\n\
         \x20               memcpy(data + write_pos, staging + (b << BS), B * sizeof({c_ty}));\n\
         \x20               write_pos += B;\n\
         \x20               count[b] += B;\n\
         \x20               len = 0u;\n\
         \x20           }}\n\
         \x20           buf_len[b] = len;\n\
         \x20       }}\n\
         \x20   }} else if (shift == 0u) {{\n\
         \x20       for (size_t i = 0u; i < n; i++) {{\n\
         \x20           {c_ty} v = data[i];\n\
         \x20           {u_ty} u = ({u_ty})v;\n\
         \x20           diff |= u ^ first;\n\
         \x20           size_t b = (size_t)(u & 0xFFu);\n\
         \x20           uint32_t len = buf_len[b];\n\
         \x20           staging[(b << BS) + len] = v;\n\
         \x20           len++;\n\
         \x20           if (KR_UNLIKELY(len == B)) {{\n\
         \x20               memcpy(data + write_pos, staging + (b << BS), B * sizeof({c_ty}));\n\
         \x20               write_pos += B;\n\
         \x20               count[b] += B;\n\
         \x20               len = 0u;\n\
         \x20           }}\n\
         \x20           buf_len[b] = len;\n\
         \x20       }}\n\
         \x20   }} else {{\n\
         \x20       for (size_t i = 0u; i < n; i++) {{\n\
         \x20           {c_ty} v = data[i];\n\
         \x20           {u_ty} u = ({u_ty})v;\n\
         \x20           diff |= u ^ first;\n\
         \x20           size_t b = (size_t)((u >> shift) & 0xFFu);\n\
         \x20           uint32_t len = buf_len[b];\n\
         \x20           staging[(b << BS) + len] = v;\n\
         \x20           len++;\n\
         \x20           if (KR_UNLIKELY(len == B)) {{\n\
         \x20               memcpy(data + write_pos, staging + (b << BS), B * sizeof({c_ty}));\n\
         \x20               write_pos += B;\n\
         \x20               count[b] += B;\n\
         \x20               len = 0u;\n\
         \x20           }}\n\
         \x20           buf_len[b] = len;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   *out_diff = diff;\n\
         \x20   unsigned xmask = {xmask_expr};\n\
         \x20   if (((diff >> shift) & 0xFFu) == 0u) {{\n\
         \x20       size_t b_only = (size_t)(((first >> shift) & 0xFFu) ^ xmask);\n\
         \x20       uint32_t bl = buf_len[b_only];\n\
         \x20       count[b_only] += (size_t)bl;\n\
         \x20       if (bl > 0u) {{\n\
         \x20           memcpy(data + write_pos, staging + (b_only << BS), (size_t)bl * sizeof({c_ty}));\n\
         \x20       }}\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   size_t b_start[256], blk_begin[256], write_blk[256], read_blk[256];\n\
         \x20   size_t num_full_blocks = write_pos >> BS;\n\
         \x20   size_t sum = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       count[b] += (size_t)buf_len[b];\n\
         \x20       b_start[b] = sum;\n\
         \x20       sum += count[b];\n\
         \x20       size_t bb = b_start[b] >> BS;\n\
         \x20       size_t be = sum >> BS;\n\
         \x20       blk_begin[b] = bb;\n\
         \x20       write_blk[b] = bb;\n\
         \x20       if (bb >= num_full_blocks) read_blk[b] = bb;\n\
         \x20       else if (be < num_full_blocks) read_blk[b] = be;\n\
         \x20       else read_blk[b] = num_full_blocks;\n\
         \x20   }}\n\
         \x20   {c_ty} blk_a[B], blk_b[B];\n\
         \x20   {c_ty}* cur_blk = blk_a;\n\
         \x20   {c_ty}* nxt_blk = blk_b;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       while (write_blk[b] < read_blk[b]) {{\n\
         \x20           size_t src_slot = --read_blk[b];\n\
         \x20           size_t d = (size_t)((((({u_ty})data[src_slot << BS] >> shift) & 0xFFu) ^ xmask));\n\
         \x20           if (d == b && src_slot == write_blk[b]) {{\n\
         \x20               write_blk[b]++;\n\
         \x20               continue;\n\
         \x20           }}\n\
         \x20           KR_RADIX_PREFETCH(data + (write_blk[d] << BS));\n\
         \x20           memcpy(cur_blk, data + (src_slot << BS), B * sizeof({c_ty}));\n\
         \x20           for (;;) {{\n\
         \x20               size_t dst_slot = write_blk[d]++;\n\
         \x20               if (dst_slot < read_blk[d]) {{\n\
         \x20                   size_t next_d = (size_t)((((({u_ty})data[dst_slot << BS] >> shift) & 0xFFu) ^ xmask));\n\
         \x20                   KR_RADIX_PREFETCH(data + (write_blk[next_d] << BS));\n\
         \x20                   memcpy(nxt_blk, data + (dst_slot << BS), B * sizeof({c_ty}));\n\
         \x20                   memcpy(data + (dst_slot << BS), cur_blk, B * sizeof({c_ty}));\n\
         \x20                   {c_ty}* sw = cur_blk; cur_blk = nxt_blk; nxt_blk = sw;\n\
         \x20                   d = next_d;\n\
         \x20               }} else {{\n\
         \x20                   memcpy(data + (dst_slot << BS), cur_blk, B * sizeof({c_ty}));\n\
         \x20                   read_blk[d] = write_blk[d];\n\
         \x20                   break;\n\
         \x20               }}\n\
         \x20           }}\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   for (size_t b = 256u; b > 0u; ) {{\n\
         \x20       b--;\n\
         \x20       size_t fb = count[b] >> BS;\n\
         \x20       if (fb > 0u) {{\n\
         \x20           size_t lb = blk_begin[b] << BS;\n\
         \x20           size_t rb = (blk_begin[b] + fb) << BS;\n\
         \x20           size_t ov = b_start[b] - lb;\n\
         \x20           if (ov > 0u) memcpy(data + rb, data + lb, ov * sizeof({c_ty}));\n\
         \x20       }}\n\
         \x20       uint32_t bl = buf_len[b];\n\
         \x20       if (bl > 0u) {{\n\
         \x20           memcpy(data + (b_start[b] + count[b] - (size_t)bl), staging + (b << BS), (size_t)bl * sizeof({c_ty}));\n\
         \x20       }}\n\
         \x20   }}\n\
         }}\n"
    )
    .unwrap();

    // 7. Recursive bit-aligned in-place MSD coordinator with bounded budgets + L2 LSD leaves
    let sign_mask_expr = if signed {
        format!("(({u_ty})1u << {sign_shift})")
    } else {
        format!("(({u_ty})0u)")
    };
    let gxmask_expr = if signed {
        format!("(shift == {top_shift}u) ? 0x80u : 0u")
    } else {
        "0u".to_string()
    };
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_msd_{suffix}(\n\
         \x20   {c_ty}* data, size_t n, int max_bits, {c_ty}* scratch, int eq_budget, int part_budget\n\
         ) {{\n\
         \x20   if (n <= 65536u) {{\n\
         \x20       kr_radix_lsd_u32_{suffix}(data, scratch, n, max_bits);\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   if (eq_budget > 0) {{\n\
         \x20       {c_ty} samp[16];\n\
         \x20       size_t st = n >> 4;\n\
         \x20       for (size_t k = 0u; k < 16u; k++) samp[k] = data[k * st];\n\
         \x20       {c_ty} cand = samp[0];\n\
         \x20       int bal = 0;\n\
         \x20       for (size_t k = 0u; k < 16u; k++) {{\n\
         \x20           if (bal == 0) {{ cand = samp[k]; bal = 1; }}\n\
         \x20           else if (samp[k] == cand) bal++;\n\
         \x20           else bal--;\n\
         \x20       }}\n\
         \x20       int freq = 0;\n\
         \x20       for (size_t k = 0u; k < 16u; k++) if (samp[k] == cand) freq++;\n\
         \x20       if (freq >= 5) {{\n\
         \x20           size_t lt = kr_radix_part_lt_{suffix}(data, n, cand);\n\
         \x20           size_t le = lt + kr_radix_part_le_{suffix}(data + lt, n - lt, cand);\n\
         \x20           int next_eq = ((le - lt) >= (n >> 3)) ? eq_budget : (eq_budget - 1);\n\
         \x20           if (lt > 1u) kr_radix_msd_{suffix}(data, lt, max_bits, scratch, next_eq, part_budget);\n\
         \x20           if (n - le > 1u) kr_radix_msd_{suffix}(data + le, n - le, max_bits, scratch, next_eq, part_budget);\n\
         \x20           return;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   {u_ty} first = ({u_ty})data[0];\n\
         \x20   {u_ty} sdiff = 0u;\n\
         \x20   size_t step = n >> 6;\n\
         \x20   if (step == 0u) step = 1u;\n\
         \x20   for (size_t i = step; i < n; i += step) sdiff |= ({u_ty})data[i] ^ first;\n\
         \x20   sdiff |= ({u_ty})data[n - 1u] ^ first;\n\
         \x20   int hi = kr_radix_hibit_{suffix}(sdiff);\n\
         \x20   unsigned shift = (hi >= 7) ? (unsigned)(hi - 7) : 0u;\n\
         \x20   if (part_budget > 0 && hi >= 0) {{\n\
         \x20       {u_ty} sign_mask = {sign_mask_expr};\n\
         \x20       {u_ty} first_ord = first ^ sign_mask;\n\
         \x20       {u_ty} bit = ((({u_ty})1u) << (unsigned)hi);\n\
         \x20       unsigned gxmask = {gxmask_expr};\n\
         \x20       size_t b0 = (size_t)(((first >> shift) & 0xFFu) ^ gxmask);\n\
         \x20       size_t b1 = b0, dist = 1u, c0 = 0u, c1 = 0u;\n\
         \x20       for (size_t i = 0u; i < n; i += step) {{\n\
         \x20           {u_ty} u = ({u_ty})data[i];\n\
         \x20           if ((u ^ sign_mask) & bit) c1++; else c0++;\n\
         \x20           size_t bx = (size_t)(((u >> shift) & 0xFFu) ^ gxmask);\n\
         \x20           if (bx != b0 && bx != b1) {{\n\
         \x20               if (dist == 1u) {{ b1 = bx; dist = 2u; }}\n\
         \x20               else {{ dist = 3u; break; }}\n\
         \x20           }}\n\
         \x20       }}\n\
         \x20       if (dist == 2u) {{\n\
         \x20           {u_ty} u = ({u_ty})data[n - 1u];\n\
         \x20           if ((u ^ sign_mask) & bit) c1++; else c0++;\n\
         \x20           size_t bx = (size_t)(((u >> shift) & 0xFFu) ^ gxmask);\n\
         \x20           if (bx != b0 && bx != b1) dist = 3u;\n\
         \x20       }}\n\
         \x20       if (dist == 2u && c0 >= 4u && c1 >= 4u) {{\n\
         \x20           {u_ty} prefix = 0u;\n\
         \x20           if (hi < {sign_shift}) {{\n\
         \x20               {u_ty} low_mask = ((({u_ty})1u) << (unsigned)(hi + 1)) - ({u_ty})1u;\n\
         \x20               prefix = first_ord & ~low_mask;\n\
         \x20           }}\n\
         \x20           {c_ty} pivot = ({c_ty})((prefix | bit) ^ sign_mask);\n\
         \x20           size_t split = kr_radix_part_lt_{suffix}(data, n, pivot);\n\
         \x20           if (split > 0u && split < n) {{\n\
         \x20               if (split > 1u) kr_radix_msd_{suffix}(data, split, max_bits, scratch, eq_budget, part_budget - 1);\n\
         \x20               if (n - split > 1u) kr_radix_msd_{suffix}(data + split, n - split, max_bits, scratch, eq_budget, part_budget - 1);\n\
         \x20               return;\n\
         \x20           }}\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   size_t count[256];\n\
         \x20   {u_ty} diff = 0u;\n\
         \x20   kr_radix_ips2ra_{suffix}(data, n, shift, scratch, count, &diff);\n\
         \x20   int true_hi = kr_radix_hibit_{suffix}(diff);\n\
         \x20   if (true_hi < 0) return;\n\
         \x20   if ((unsigned)true_hi > shift + 7u) {{\n\
         \x20       shift = (true_hi >= 7) ? (unsigned)(true_hi - 7) : 0u;\n\
         \x20       kr_radix_ips2ra_{suffix}(data, n, shift, scratch, count, &diff);\n\
         \x20   }}\n\
         \x20   int next_bits = (int)shift;\n\
         \x20   while (next_bits > 0 && ((diff >> (unsigned)(next_bits - 1)) & ({u_ty})1u) == 0u) next_bits--;\n\
         \x20   if (next_bits <= 0) return;\n\
         \x20   size_t start = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       size_t cnt = count[b];\n\
         \x20       if (cnt > 1u) {{\n\
         \x20           kr_radix_msd_{suffix}(data + start, cnt, next_bits, scratch, eq_budget, part_budget);\n\
         \x20       }}\n\
         \x20       start += cnt;\n\
         \x20   }}\n\
         }}\n"
    )
    .unwrap();

    // 8. Entry point (strictly <= 512 KB bounded scratch!)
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
        "    size_t scratch_elems = n < 65536u ? n : 65536u;\n\
         \x20   size_t scratch_bytes = scratch_elems * sizeof({c_ty});\n\
         \x20   {c_ty}* scratch = ({c_ty}*)kr_xmalloc(scratch_bytes);\n\
         \x20   kr_radix_msd_{suffix}(data, n, {bitwidth}, scratch, 4, 8);\n\
         \x20   kr_free(scratch, scratch_bytes);\n\
         \x20   return true;\n\
         }}\n"
    )
    .unwrap();
}

/// Emits a specialized unsigned-chunk scatter helper for raw `unsigned char*` buffers.
fn emit_raw_chunk_scatter(
    out: &mut String,
    fn_name: &str,
    core_suf: &str,
    u_ty: &str,
    nbits: usize,
    shift: usize,
) {
    let nbins = 1usize << nbits;
    let mask = nbins - 1;
    let extract = |var: &str| {
        if shift == 0 {
            format!("({var} & {mask:#X}u)")
        } else {
            format!("(({var} >> {shift}) & {mask:#X}u)")
        }
    };
    let e0 = extract("v0");
    let e1 = extract("v1");
    let e2 = extract("v2");
    let e3 = extract("v3");
    let es = extract("v");
    writeln!(
        out,
        "KR_UNUSED static void {fn_name}(\n\
         \x20   const unsigned char* restrict src, unsigned char* restrict dst, size_t n, const uint32_t hist[{nbins}]\n\
         ) {{\n\
         \x20   uint32_t off[{nbins}];\n\
         \x20   uint32_t sum = 0u;\n\
         \x20   for (size_t b = 0u; b < {nbins}u; b++) {{ off[b] = sum; sum += hist[b]; }}\n\
         \x20   size_t i = 0u, n4 = n & ~(size_t)3u;\n\
         \x20   for (; i < n4; i += 4u) {{\n\
         \x20       {u_ty} v0 = kr_radix_load_{core_suf}(src, i), v1 = kr_radix_load_{core_suf}(src, i + 1u),\n\
         \x20              v2 = kr_radix_load_{core_suf}(src, i + 2u), v3 = kr_radix_load_{core_suf}(src, i + 3u);\n\
         \x20       size_t k0 = (size_t){e0}, k1 = (size_t){e1}, k2 = (size_t){e2}, k3 = (size_t){e3};\n\
         \x20       kr_radix_store_{core_suf}(dst, off[k0]++, v0);\n\
         \x20       kr_radix_store_{core_suf}(dst, off[k1]++, v1);\n\
         \x20       kr_radix_store_{core_suf}(dst, off[k2]++, v2);\n\
         \x20       kr_radix_store_{core_suf}(dst, off[k3]++, v3);\n\
         \x20   }}\n\
         \x20   for (; i < n; i++) {{\n\
         \x20       {u_ty} v = kr_radix_load_{core_suf}(src, i);\n\
         \x20       kr_radix_store_{core_suf}(dst, off[(size_t){es}]++, v);\n\
         \x20   }}\n\
         }}\n"
    )
    .unwrap();
}

/// Emits a strict-aliasing-safe unsigned 32-bit or 64-bit bounded-memory radix core
/// operating over `unsigned char*` buffers via `memcpy`, shared by `u32`/`f32` and `u64`/`f64`.
fn emit_raw_unsigned_core(out: &mut String, core_suf: &str, u_ty: &str, bytes: usize) {
    let top = bytes - 1;
    let bitwidth = bytes * 8;
    let top_shift = top * 8;
    let sign_shift = bitwidth - 1;
    let ips_b: usize = if bytes == 8 { 64 } else { 128 };
    let ips_bshift: usize = if bytes == 8 { 6 } else { 7 };

    emit_hibit_helper(out, &format!("kr_radix_hibit_raw_{core_suf}"), u_ty, bytes);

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

    // Branchless BlockQuicksort partitions on raw unsigned buffers
    for (pname, left_bad, right_bad, left_ok, right_ok) in [
        ("lt", ">=", "<", "<", ">="),
        ("le", ">", "<=", "<=", ">"),
    ] {
        writeln!(
            out,
            "KR_UNUSED static size_t kr_radix_part_{pname}_raw_{core_suf}(unsigned char* data, size_t n, {u_ty} pivot) {{\n\
             \x20   uint8_t off_l[64], off_r[64];\n\
             \x20   size_t l = 0u, r = n;\n\
             \x20   size_t start_l = 0u, num_l = 0u, start_r = 0u, num_r = 0u;\n\
             \x20   while (r - l >= 128u) {{\n\
             \x20       if (num_l == 0u) {{\n\
             \x20           start_l = 0u;\n\
             \x20           for (uint8_t i = 0u; i < 64u; i++) {{\n\
             \x20               off_l[num_l] = i;\n\
             \x20               num_l += (size_t)(kr_radix_load_{core_suf}(data, l + i) {left_bad} pivot);\n\
             \x20           }}\n\
             \x20       }}\n\
             \x20       if (num_r == 0u) {{\n\
             \x20           start_r = 0u;\n\
             \x20           size_t base = r - 64u;\n\
             \x20           for (uint8_t i = 0u; i < 64u; i++) {{\n\
             \x20               off_r[num_r] = i;\n\
             \x20               num_r += (size_t)(kr_radix_load_{core_suf}(data, base + i) {right_bad} pivot);\n\
             \x20           }}\n\
             \x20       }}\n\
             \x20       size_t num = num_l < num_r ? num_l : num_r;\n\
             \x20       size_t base_r = r - 64u;\n\
             \x20       for (size_t k = 0u; k < num; k++) {{\n\
             \x20           size_t il = l + off_l[start_l + k];\n\
             \x20           size_t ir = base_r + off_r[start_r + k];\n\
             \x20           {u_ty} vl = kr_radix_load_{core_suf}(data, il);\n\
             \x20           {u_ty} vr = kr_radix_load_{core_suf}(data, ir);\n\
             \x20           kr_radix_store_{core_suf}(data, il, vr);\n\
             \x20           kr_radix_store_{core_suf}(data, ir, vl);\n\
             \x20       }}\n\
             \x20       num_l -= num; start_l += num;\n\
             \x20       num_r -= num; start_r += num;\n\
             \x20       if (num_l == 0u) l += 64u;\n\
             \x20       if (num_r == 0u) r -= 64u;\n\
             \x20   }}\n\
             \x20   size_t i = l, j = r;\n\
             \x20   for (;;) {{\n\
             \x20       while (i < j && kr_radix_load_{core_suf}(data, i) {left_ok} pivot) i++;\n\
             \x20       while (i < j && kr_radix_load_{core_suf}(data, j - 1u) {right_ok} pivot) j--;\n\
             \x20       if (i >= j) break;\n\
             \x20       j--;\n\
             \x20       {u_ty} vi = kr_radix_load_{core_suf}(data, i);\n\
             \x20       {u_ty} vj = kr_radix_load_{core_suf}(data, j);\n\
             \x20       kr_radix_store_{core_suf}(data, i, vj);\n\
             \x20       kr_radix_store_{core_suf}(data, j, vi);\n\
             \x20       i++;\n\
             \x20   }}\n\
             \x20   return i;\n\
             }}\n"
        )
        .unwrap();
    }

    // 8-bit u32-offset scatter on raw unsigned buffers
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
             \x20           for (; i < n; i++) {{ {u_ty} v = kr_radix_load_{core_suf}(src, i); kr_radix_store_{core_suf}(dst, off[(size_t){bes}]++, v); }}\n\
             \x20           break;\n\
             \x20       }}"
        )
        .unwrap();
    }
    out.push_str("    }\n}\n\n");

    // 24-bit 2-pass (12 + 12) raw LSD
    emit_raw_chunk_scatter(
        out,
        &format!("kr_radix_sc12_0_raw_{core_suf}"),
        core_suf,
        u_ty,
        12,
        0,
    );
    emit_raw_chunk_scatter(
        out,
        &format!("kr_radix_sc12_1_raw_{core_suf}"),
        core_suf,
        u_ty,
        12,
        12,
    );
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_lsd24_raw_{core_suf}(unsigned char* data, unsigned char* tmp, size_t n) {{\n\
         \x20   uint32_t h0[4096], h1[4096];\n\
         \x20   memset(h0, 0, sizeof(h0));\n\
         \x20   memset(h1, 0, sizeof(h1));\n\
         \x20   for (size_t i = 0u; i < n; i++) {{\n\
         \x20       {u_ty} u = kr_radix_load_{core_suf}(data, i);\n\
         \x20       h0[u & 0xFFFu]++;\n\
         \x20       h1[(u >> 12) & 0xFFFu]++;\n\
         \x20   }}\n\
         \x20   {u_ty} f = kr_radix_load_{core_suf}(data, 0u);\n\
         \x20   unsigned char* cur = data;\n\
         \x20   unsigned char* nxt = tmp;\n\
         \x20   if ((size_t)h0[f & 0xFFFu] != n) {{\n\
         \x20       kr_radix_sc12_0_raw_{core_suf}(cur, nxt, n, h0);\n\
         \x20       unsigned char* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if ((size_t)h1[(f >> 12) & 0xFFFu] != n) {{\n\
         \x20       kr_radix_sc12_1_raw_{core_suf}(cur, nxt, n, h1);\n\
         \x20       unsigned char* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if (cur != data) memcpy(data, cur, n * sizeof({u_ty}));\n\
         }}\n"
    )
    .unwrap();

    // 40-bit 4-pass (10 + 10 + 10 + 10) and 56-bit 6-pass (10 + 10 + 9 + 9 + 9 + 9) raw LSD
    if bytes == 8 {
        for (idx, (nbits, shift)) in [
            (10usize, 0usize),
            (10, 10),
            (9, 20),
            (9, 29),
            (9, 38),
            (9, 47),
        ]
        .iter()
        .enumerate()
        {
            emit_raw_chunk_scatter(
                out,
                &format!("kr_radix_sc56_{idx}_raw_{core_suf}"),
                core_suf,
                u_ty,
                *nbits,
                *shift,
            );
        }
        emit_raw_chunk_scatter(
            out,
            &format!("kr_radix_sc40_2_raw_{core_suf}"),
            core_suf,
            u_ty,
            10,
            20,
        );
        emit_raw_chunk_scatter(
            out,
            &format!("kr_radix_sc40_3_raw_{core_suf}"),
            core_suf,
            u_ty,
            10,
            30,
        );
        writeln!(
            out,
            "KR_UNUSED static void kr_radix_lsd40_raw_{core_suf}(unsigned char* data, unsigned char* tmp, size_t n) {{\n\
             \x20   uint32_t h0[1024], h1[1024], h2[1024], h3[1024];\n\
             \x20   memset(h0, 0, sizeof(h0)); memset(h1, 0, sizeof(h1));\n\
             \x20   memset(h2, 0, sizeof(h2)); memset(h3, 0, sizeof(h3));\n\
             \x20   for (size_t i = 0u; i < n; i++) {{\n\
             \x20       {u_ty} u = kr_radix_load_{core_suf}(data, i);\n\
             \x20       h0[u & 0x3FFu]++;\n\
             \x20       h1[(u >> 10) & 0x3FFu]++;\n\
             \x20       h2[(u >> 20) & 0x3FFu]++;\n\
             \x20       h3[(u >> 30) & 0x3FFu]++;\n\
             \x20   }}\n\
             \x20   {u_ty} f = kr_radix_load_{core_suf}(data, 0u);\n\
             \x20   unsigned char* cur = data;\n\
             \x20   unsigned char* nxt = tmp;\n\
             \x20   if ((size_t)h0[f & 0x3FFu] != n) {{ kr_radix_sc56_0_raw_{core_suf}(cur, nxt, n, h0); unsigned char* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h1[(f >> 10) & 0x3FFu] != n) {{ kr_radix_sc56_1_raw_{core_suf}(cur, nxt, n, h1); unsigned char* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h2[(f >> 20) & 0x3FFu] != n) {{ kr_radix_sc40_2_raw_{core_suf}(cur, nxt, n, h2); unsigned char* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h3[(f >> 30) & 0x3FFu] != n) {{ kr_radix_sc40_3_raw_{core_suf}(cur, nxt, n, h3); unsigned char* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if (cur != data) memcpy(data, cur, n * sizeof({u_ty}));\n\
             }}\n\n\
             KR_UNUSED static void kr_radix_lsd56_raw_{core_suf}(unsigned char* data, unsigned char* tmp, size_t n) {{\n\
             \x20   uint32_t h0[1024], h1[1024], h2[512], h3[512], h4[512], h5[512];\n\
             \x20   memset(h0, 0, sizeof(h0)); memset(h1, 0, sizeof(h1)); memset(h2, 0, sizeof(h2));\n\
             \x20   memset(h3, 0, sizeof(h3)); memset(h4, 0, sizeof(h4)); memset(h5, 0, sizeof(h5));\n\
             \x20   for (size_t i = 0u; i < n; i++) {{\n\
             \x20       {u_ty} u = kr_radix_load_{core_suf}(data, i);\n\
             \x20       h0[u & 0x3FFu]++;\n\
             \x20       h1[(u >> 10) & 0x3FFu]++;\n\
             \x20       h2[(u >> 20) & 0x1FFu]++;\n\
             \x20       h3[(u >> 29) & 0x1FFu]++;\n\
             \x20       h4[(u >> 38) & 0x1FFu]++;\n\
             \x20       h5[(u >> 47) & 0x1FFu]++;\n\
             \x20   }}\n\
             \x20   {u_ty} f = kr_radix_load_{core_suf}(data, 0u);\n\
             \x20   unsigned char* cur = data;\n\
             \x20   unsigned char* nxt = tmp;\n\
             \x20   if ((size_t)h0[f & 0x3FFu] != n) {{ kr_radix_sc56_0_raw_{core_suf}(cur, nxt, n, h0); unsigned char* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h1[(f >> 10) & 0x3FFu] != n) {{ kr_radix_sc56_1_raw_{core_suf}(cur, nxt, n, h1); unsigned char* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h2[(f >> 20) & 0x1FFu] != n) {{ kr_radix_sc56_2_raw_{core_suf}(cur, nxt, n, h2); unsigned char* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h3[(f >> 29) & 0x1FFu] != n) {{ kr_radix_sc56_3_raw_{core_suf}(cur, nxt, n, h3); unsigned char* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h4[(f >> 38) & 0x1FFu] != n) {{ kr_radix_sc56_4_raw_{core_suf}(cur, nxt, n, h4); unsigned char* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if ((size_t)h5[(f >> 47) & 0x1FFu] != n) {{ kr_radix_sc56_5_raw_{core_suf}(cur, nxt, n, h5); unsigned char* sw = cur; cur = nxt; nxt = sw; }}\n\
             \x20   if (cur != data) memcpy(data, cur, n * sizeof({u_ty}));\n\
             }}\n"
        )
        .unwrap();
    }

    // General L2-resident raw LSD
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_lsd_u32_raw_{core_suf}(\n\
         \x20   unsigned char* data, unsigned char* tmp, size_t n, int max_bits\n\
         ) {{\n\
         \x20   if (max_bits <= 0) return;\n\
         \x20   if (n <= 32u) {{\n\
         \x20       kr_radix_ins_raw_{core_suf}(data, n);\n\
         \x20       return;\n\
         \x20   }}"
    )
    .unwrap();
    if bytes == 8 {
        writeln!(
            out,
            "    if (max_bits <= 56 && max_bits > 48 && n >= 4096u) {{ kr_radix_lsd56_raw_{core_suf}(data, tmp, n); return; }}\n\
             \x20   if (max_bits <= 40 && max_bits > 32 && n >= 4096u) {{ kr_radix_lsd40_raw_{core_suf}(data, tmp, n); return; }}"
        )
        .unwrap();
    }
    writeln!(
        out,
        "    if (max_bits <= 10) {{\n\
         \x20       size_t nbins = (size_t)1u << (unsigned)max_bits;\n\
         \x20       if (n >= (nbins >> 1)) {{\n\
         \x20           {u_ty} mask = ({u_ty})(nbins - 1u);\n\
         \x20           {u_ty} prefix = kr_radix_load_{core_suf}(data, 0u) & ~mask;\n\
         \x20           uint32_t cnt[1024];\n\
         \x20           memset(cnt, 0, nbins * sizeof(uint32_t));\n\
         \x20           for (size_t i = 0u; i < n; i++) cnt[kr_radix_load_{core_suf}(data, i) & mask]++;\n\
         \x20           size_t pos = 0u;\n\
         \x20           for (size_t k = 0u; k < nbins; k++) {{\n\
         \x20               uint32_t c = cnt[k];\n\
         \x20               if (c == 0u) continue;\n\
         \x20               {u_ty} val = prefix | ({u_ty})k;\n\
         \x20               for (uint32_t j = 0u; j < c; j++) kr_radix_store_{core_suf}(data, pos + (size_t)j, val);\n\
         \x20               pos += (size_t)c;\n\
         \x20           }}\n\
         \x20           return;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   if (max_bits <= 24 && max_bits > 16 && n >= 4096u) {{ kr_radix_lsd24_raw_{core_suf}(data, tmp, n); return; }}\n\
         \x20   int max_byte = (max_bits - 1) >> 3;\n\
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
             \x20               {u_ty} u = kr_radix_load_{core_suf}(data, i);"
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
         \x20   {u_ty} first = kr_radix_load_{core_suf}(data, 0u);\n\
         \x20   unsigned char* cur = data;\n\
         \x20   unsigned char* nxt = tmp;\n\
         \x20   for (int b = 0; b <= max_byte; b++) {{\n\
         \x20       size_t fb = (size_t)((first >> ((unsigned)b * 8u)) & 0xFFu);\n\
         \x20       if ((size_t)hist[b][fb] == n) continue;\n\
         \x20       kr_radix_scatter_u32_raw_{core_suf}(cur, nxt, n, hist[b], b);\n\
         \x20       unsigned char* sw = cur; cur = nxt; nxt = sw;\n\
         \x20   }}\n\
         \x20   if (cur != data) memcpy(data, cur, n * sizeof({u_ty}));\n\
         }}\n"
    )
    .unwrap();

    // Bit-aligned in-place IPS2Ra block-buffered MSD on raw unsigned buffers
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_ips2ra_raw_{core_suf}(\n\
         \x20   unsigned char* restrict data, size_t n, unsigned shift, unsigned char* restrict staging,\n\
         \x20   size_t count[256], {u_ty}* out_diff\n\
         ) {{\n\
         \x20   enum {{ B = {ips_b}u, BS = {ips_bshift}u }};\n\
         \x20   const size_t blk_bytes = B * sizeof({u_ty});\n\
         \x20   uint32_t buf_len[256];\n\
         \x20   memset(buf_len, 0, sizeof(buf_len));\n\
         \x20   memset(count, 0, 256u * sizeof(size_t));\n\
         \x20   {u_ty} first = kr_radix_load_{core_suf}(data, 0u);\n\
         \x20   {u_ty} diff = 0u;\n\
         \x20   size_t write_pos = 0u;\n\
         \x20   if (shift == {top_shift}u) {{\n\
         \x20       for (size_t i = 0u; i < n; i++) {{\n\
         \x20           {u_ty} u = kr_radix_load_{core_suf}(data, i);\n\
         \x20           diff |= u ^ first;\n\
         \x20           size_t b = (size_t)(u >> {top_shift});\n\
         \x20           uint32_t len = buf_len[b];\n\
         \x20           kr_radix_store_{core_suf}(staging, (b << BS) + len, u);\n\
         \x20           len++;\n\
         \x20           if (KR_UNLIKELY(len == B)) {{\n\
         \x20               memcpy(data + write_pos * sizeof({u_ty}), staging + (b << BS) * sizeof({u_ty}), blk_bytes);\n\
         \x20               write_pos += B;\n\
         \x20               count[b] += B;\n\
         \x20               len = 0u;\n\
         \x20           }}\n\
         \x20           buf_len[b] = len;\n\
         \x20       }}\n\
         \x20   }} else if (shift == 0u) {{\n\
         \x20       for (size_t i = 0u; i < n; i++) {{\n\
         \x20           {u_ty} u = kr_radix_load_{core_suf}(data, i);\n\
         \x20           diff |= u ^ first;\n\
         \x20           size_t b = (size_t)(u & 0xFFu);\n\
         \x20           uint32_t len = buf_len[b];\n\
         \x20           kr_radix_store_{core_suf}(staging, (b << BS) + len, u);\n\
         \x20           len++;\n\
         \x20           if (KR_UNLIKELY(len == B)) {{\n\
         \x20               memcpy(data + write_pos * sizeof({u_ty}), staging + (b << BS) * sizeof({u_ty}), blk_bytes);\n\
         \x20               write_pos += B;\n\
         \x20               count[b] += B;\n\
         \x20               len = 0u;\n\
         \x20           }}\n\
         \x20           buf_len[b] = len;\n\
         \x20       }}\n\
         \x20   }} else {{\n\
         \x20       for (size_t i = 0u; i < n; i++) {{\n\
         \x20           {u_ty} u = kr_radix_load_{core_suf}(data, i);\n\
         \x20           diff |= u ^ first;\n\
         \x20           size_t b = (size_t)((u >> shift) & 0xFFu);\n\
         \x20           uint32_t len = buf_len[b];\n\
         \x20           kr_radix_store_{core_suf}(staging, (b << BS) + len, u);\n\
         \x20           len++;\n\
         \x20           if (KR_UNLIKELY(len == B)) {{\n\
         \x20               memcpy(data + write_pos * sizeof({u_ty}), staging + (b << BS) * sizeof({u_ty}), blk_bytes);\n\
         \x20               write_pos += B;\n\
         \x20               count[b] += B;\n\
         \x20               len = 0u;\n\
         \x20           }}\n\
         \x20           buf_len[b] = len;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   *out_diff = diff;\n\
         \x20   if (((diff >> shift) & 0xFFu) == 0u) {{\n\
         \x20       size_t b_only = (size_t)((first >> shift) & 0xFFu);\n\
         \x20       uint32_t bl = buf_len[b_only];\n\
         \x20       count[b_only] += (size_t)bl;\n\
         \x20       if (bl > 0u) {{\n\
         \x20           memcpy(data + write_pos * sizeof({u_ty}), staging + (b_only << BS) * sizeof({u_ty}), (size_t)bl * sizeof({u_ty}));\n\
         \x20       }}\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   size_t b_start[256], blk_begin[256], write_blk[256], read_blk[256];\n\
         \x20   size_t num_full_blocks = write_pos >> BS;\n\
         \x20   size_t sum = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       count[b] += (size_t)buf_len[b];\n\
         \x20       b_start[b] = sum;\n\
         \x20       sum += count[b];\n\
         \x20       size_t bb = b_start[b] >> BS;\n\
         \x20       size_t be = sum >> BS;\n\
         \x20       blk_begin[b] = bb;\n\
         \x20       write_blk[b] = bb;\n\
         \x20       if (bb >= num_full_blocks) read_blk[b] = bb;\n\
         \x20       else if (be < num_full_blocks) read_blk[b] = be;\n\
         \x20       else read_blk[b] = num_full_blocks;\n\
         \x20   }}\n\
         \x20   unsigned char blk_a[B * sizeof({u_ty})], blk_b[B * sizeof({u_ty})];\n\
         \x20   unsigned char* cur_blk = blk_a;\n\
         \x20   unsigned char* nxt_blk = blk_b;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       while (write_blk[b] < read_blk[b]) {{\n\
         \x20           size_t src_slot = --read_blk[b];\n\
         \x20           size_t d = (size_t)((kr_radix_load_{core_suf}(data, src_slot << BS) >> shift) & 0xFFu);\n\
         \x20           if (d == b && src_slot == write_blk[b]) {{\n\
         \x20               write_blk[b]++;\n\
         \x20               continue;\n\
         \x20           }}\n\
         \x20           KR_RADIX_PREFETCH(data + (write_blk[d] << BS) * sizeof({u_ty}));\n\
         \x20           memcpy(cur_blk, data + (src_slot << BS) * sizeof({u_ty}), blk_bytes);\n\
         \x20           for (;;) {{\n\
         \x20               size_t dst_slot = write_blk[d]++;\n\
         \x20               if (dst_slot < read_blk[d]) {{\n\
         \x20                   size_t next_d = (size_t)((kr_radix_load_{core_suf}(data, dst_slot << BS) >> shift) & 0xFFu);\n\
         \x20                   KR_RADIX_PREFETCH(data + (write_blk[next_d] << BS) * sizeof({u_ty}));\n\
         \x20                   memcpy(nxt_blk, data + (dst_slot << BS) * sizeof({u_ty}), blk_bytes);\n\
         \x20                   memcpy(data + (dst_slot << BS) * sizeof({u_ty}), cur_blk, blk_bytes);\n\
         \x20                   unsigned char* sw = cur_blk; cur_blk = nxt_blk; nxt_blk = sw;\n\
         \x20                   d = next_d;\n\
         \x20               }} else {{\n\
         \x20                   memcpy(data + (dst_slot << BS) * sizeof({u_ty}), cur_blk, blk_bytes);\n\
         \x20                   read_blk[d] = write_blk[d];\n\
         \x20                   break;\n\
         \x20               }}\n\
         \x20           }}\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   for (size_t b = 256u; b > 0u; ) {{\n\
         \x20       b--;\n\
         \x20       size_t fb = count[b] >> BS;\n\
         \x20       if (fb > 0u) {{\n\
         \x20           size_t lb = blk_begin[b] << BS;\n\
         \x20           size_t rb = (blk_begin[b] + fb) << BS;\n\
         \x20           size_t ov = b_start[b] - lb;\n\
         \x20           if (ov > 0u) memcpy(data + rb * sizeof({u_ty}), data + lb * sizeof({u_ty}), ov * sizeof({u_ty}));\n\
         \x20       }}\n\
         \x20       uint32_t bl = buf_len[b];\n\
         \x20       if (bl > 0u) {{\n\
         \x20           memcpy(data + (b_start[b] + count[b] - (size_t)bl) * sizeof({u_ty}), staging + (b << BS) * sizeof({u_ty}), (size_t)bl * sizeof({u_ty}));\n\
         \x20       }}\n\
         \x20   }}\n\
         }}\n"
    )
    .unwrap();

    // Recursive bit-aligned raw MSD coordinator
    writeln!(
        out,
        "KR_UNUSED static void kr_radix_msd_raw_{core_suf}(\n\
         \x20   unsigned char* data, size_t n, int max_bits, unsigned char* scratch, int eq_budget, int part_budget\n\
         ) {{\n\
         \x20   if (n <= 65536u) {{\n\
         \x20       kr_radix_lsd_u32_raw_{core_suf}(data, scratch, n, max_bits);\n\
         \x20       return;\n\
         \x20   }}\n\
         \x20   if (eq_budget > 0) {{\n\
         \x20       {u_ty} samp[16];\n\
         \x20       size_t st = n >> 4;\n\
         \x20       for (size_t k = 0u; k < 16u; k++) samp[k] = kr_radix_load_{core_suf}(data, k * st);\n\
         \x20       {u_ty} cand = samp[0];\n\
         \x20       int bal = 0;\n\
         \x20       for (size_t k = 0u; k < 16u; k++) {{\n\
         \x20           if (bal == 0) {{ cand = samp[k]; bal = 1; }}\n\
         \x20           else if (samp[k] == cand) bal++;\n\
         \x20           else bal--;\n\
         \x20       }}\n\
         \x20       int freq = 0;\n\
         \x20       for (size_t k = 0u; k < 16u; k++) if (samp[k] == cand) freq++;\n\
         \x20       if (freq >= 5) {{\n\
         \x20           size_t lt = kr_radix_part_lt_raw_{core_suf}(data, n, cand);\n\
         \x20           size_t le = lt + kr_radix_part_le_raw_{core_suf}(data + lt * sizeof({u_ty}), n - lt, cand);\n\
         \x20           int next_eq = ((le - lt) >= (n >> 3)) ? eq_budget : (eq_budget - 1);\n\
         \x20           if (lt > 1u) kr_radix_msd_raw_{core_suf}(data, lt, max_bits, scratch, next_eq, part_budget);\n\
         \x20           if (n - le > 1u) kr_radix_msd_raw_{core_suf}(data + le * sizeof({u_ty}), n - le, max_bits, scratch, next_eq, part_budget);\n\
         \x20           return;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   {u_ty} first = kr_radix_load_{core_suf}(data, 0u);\n\
         \x20   {u_ty} sdiff = 0u;\n\
         \x20   size_t step = n >> 6;\n\
         \x20   if (step == 0u) step = 1u;\n\
         \x20   for (size_t i = step; i < n; i += step) sdiff |= kr_radix_load_{core_suf}(data, i) ^ first;\n\
         \x20   sdiff |= kr_radix_load_{core_suf}(data, n - 1u) ^ first;\n\
         \x20   int hi = kr_radix_hibit_raw_{core_suf}(sdiff);\n\
         \x20   unsigned shift = (hi >= 7) ? (unsigned)(hi - 7) : 0u;\n\
         \x20   if (part_budget > 0 && hi >= 0) {{\n\
         \x20       {u_ty} bit = ((({u_ty})1u) << (unsigned)hi);\n\
         \x20       size_t b0 = (size_t)((first >> shift) & 0xFFu);\n\
         \x20       size_t b1 = b0, dist = 1u, c0 = 0u, c1 = 0u;\n\
         \x20       for (size_t i = 0u; i < n; i += step) {{\n\
         \x20           {u_ty} u = kr_radix_load_{core_suf}(data, i);\n\
         \x20           if (u & bit) c1++; else c0++;\n\
         \x20           size_t bx = (size_t)((u >> shift) & 0xFFu);\n\
         \x20           if (bx != b0 && bx != b1) {{\n\
         \x20               if (dist == 1u) {{ b1 = bx; dist = 2u; }}\n\
         \x20               else {{ dist = 3u; break; }}\n\
         \x20           }}\n\
         \x20       }}\n\
         \x20       if (dist == 2u) {{\n\
         \x20           {u_ty} u = kr_radix_load_{core_suf}(data, n - 1u);\n\
         \x20           if (u & bit) c1++; else c0++;\n\
         \x20           size_t bx = (size_t)((u >> shift) & 0xFFu);\n\
         \x20           if (bx != b0 && bx != b1) dist = 3u;\n\
         \x20       }}\n\
         \x20       if (dist == 2u && c0 >= 4u && c1 >= 4u) {{\n\
         \x20           {u_ty} prefix = 0u;\n\
         \x20           if (hi < {sign_shift}) {{\n\
         \x20               {u_ty} low_mask = ((({u_ty})1u) << (unsigned)(hi + 1)) - ({u_ty})1u;\n\
         \x20               prefix = first & ~low_mask;\n\
         \x20           }}\n\
         \x20           {u_ty} pivot = prefix | bit;\n\
         \x20           size_t split = kr_radix_part_lt_raw_{core_suf}(data, n, pivot);\n\
         \x20           if (split > 0u && split < n) {{\n\
         \x20               if (split > 1u) kr_radix_msd_raw_{core_suf}(data, split, max_bits, scratch, eq_budget, part_budget - 1);\n\
         \x20               if (n - split > 1u) kr_radix_msd_raw_{core_suf}(data + split * sizeof({u_ty}), n - split, max_bits, scratch, eq_budget, part_budget - 1);\n\
         \x20               return;\n\
         \x20           }}\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   size_t count[256];\n\
         \x20   {u_ty} diff = 0u;\n\
         \x20   kr_radix_ips2ra_raw_{core_suf}(data, n, shift, scratch, count, &diff);\n\
         \x20   int true_hi = kr_radix_hibit_raw_{core_suf}(diff);\n\
         \x20   if (true_hi < 0) return;\n\
         \x20   if ((unsigned)true_hi > shift + 7u) {{\n\
         \x20       shift = (true_hi >= 7) ? (unsigned)(true_hi - 7) : 0u;\n\
         \x20       kr_radix_ips2ra_raw_{core_suf}(data, n, shift, scratch, count, &diff);\n\
         \x20   }}\n\
         \x20   int next_bits = (int)shift;\n\
         \x20   while (next_bits > 0 && ((diff >> (unsigned)(next_bits - 1)) & ({u_ty})1u) == 0u) next_bits--;\n\
         \x20   if (next_bits <= 0) return;\n\
         \x20   size_t start = 0u;\n\
         \x20   for (size_t b = 0u; b < 256u; b++) {{\n\
         \x20       size_t cnt = count[b];\n\
         \x20       if (cnt > 1u) {{\n\
         \x20           kr_radix_msd_raw_{core_suf}(data + start * sizeof({u_ty}), cnt, next_bits, scratch, eq_budget, part_budget);\n\
         \x20       }}\n\
         \x20       start += cnt;\n\
         \x20   }}\n\
         }}\n"
    )
    .unwrap();
}

/// Entry point for `u32` and `u64`, delegating to the shared unsigned raw-byte radix core
/// with strictly bounded `<= 512 KB` scratch memory.
fn emit_raw_unsigned_entry(
    out: &mut String,
    suffix: &str,
    u_ty: &str,
    core_suf: &str,
    bytes: usize,
) {
    let bitwidth = bytes * 8;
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
        "    size_t scratch_elems = n < 65536u ? n : 65536u;\n\
         \x20   size_t scratch_bytes = scratch_elems * sizeof({u_ty});\n\
         \x20   unsigned char* scratch = (unsigned char*)kr_xmalloc(scratch_bytes);\n\
         \x20   kr_radix_msd_raw_{core_suf}((unsigned char*)data, n, {bitwidth}, scratch, 4, 8);\n\
         \x20   kr_free(scratch, scratch_bytes);\n\
         \x20   return true;\n\
         }}\n"
    )
    .unwrap();
}

/// Entry point for IEEE-754 `f32` and `f64` with strictly bounded `<= 512 KB` scratch:
/// 1. Partitions all NaNs to `[end..n)` while preserving their bit patterns.
/// 2. Falls through to PDQSort if `end < 256` (or returns immediately if `end <= 1`).
/// 3. Pre-checks already-sorted / reverse-sorted on `[0..end)`.
/// 4. Transforms `[0..end)` in-place via Michael Herf's order-preserving map (`memcpy`),
///    optionally separates negative/positive floats in one branchless pass on large mixed
///    inputs so exponent clustering jumps straight into mantissa bits, sorts via the shared
///    bounded-memory raw unsigned core, and inverse-transforms in-place.
fn emit_float_sort(
    out: &mut String,
    suffix: &str,
    c_ty: &str,
    core_suf: &str,
    u_ty: &str,
    bytes: usize,
) {
    let bitwidth = bytes * 8;
    let sign_shift = bitwidth - 1;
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
        "    size_t scratch_elems = end < 65536u ? end : 65536u;\n\
         \x20   size_t scratch_bytes = scratch_elems * sizeof({u_ty});\n\
         \x20   unsigned char* scratch = (unsigned char*)kr_xmalloc(scratch_bytes);\n\
         \x20   unsigned char* raw = (unsigned char*)data;\n\
         \x20   size_t k = 0u, end4 = end & ~(size_t)3u;\n\
         \x20   for (; k < end4; k += 4u) {{\n\
         \x20       {u_ty} r0 = kr_radix_load_{core_suf}(raw, k),\n\
         \x20              r1 = kr_radix_load_{core_suf}(raw, k + 1u),\n\
         \x20              r2 = kr_radix_load_{core_suf}(raw, k + 2u),\n\
         \x20              r3 = kr_radix_load_{core_suf}(raw, k + 3u);\n\
         \x20       kr_radix_store_{core_suf}(raw, k, kr_radix_{suffix}_to_ord(r0));\n\
         \x20       kr_radix_store_{core_suf}(raw, k + 1u, kr_radix_{suffix}_to_ord(r1));\n\
         \x20       kr_radix_store_{core_suf}(raw, k + 2u, kr_radix_{suffix}_to_ord(r2));\n\
         \x20       kr_radix_store_{core_suf}(raw, k + 3u, kr_radix_{suffix}_to_ord(r3));\n\
         \x20   }}\n\
         \x20   for (; k < end; k++) {{\n\
         \x20       kr_radix_store_{core_suf}(raw, k, kr_radix_{suffix}_to_ord(kr_radix_load_{core_suf}(raw, k)));\n\
         \x20   }}\n\
         \x20   bool split_sign = false;\n\
         \x20   if (end > 65536u) {{\n\
         \x20       {u_ty} sign_bit = ({one_lit} << {sign_shift});\n\
         \x20       size_t step = end >> 6, neg_c = 0u, pos_c = 0u;\n\
         \x20       for (size_t s = 0u; s < end; s += step) {{\n\
         \x20           if (kr_radix_load_{core_suf}(raw, s) < sign_bit) neg_c++; else pos_c++;\n\
         \x20       }}\n\
         \x20       if (neg_c >= 4u && pos_c >= 4u) {{\n\
         \x20           size_t sp = kr_radix_part_lt_raw_{core_suf}(raw, end, sign_bit);\n\
         \x20           if (sp > 1u) kr_radix_msd_raw_{core_suf}(raw, sp, {sign_shift}, scratch, 4, 8);\n\
         \x20           if (end - sp > 1u) kr_radix_msd_raw_{core_suf}(raw + sp * sizeof({u_ty}), end - sp, {sign_shift}, scratch, 4, 8);\n\
         \x20           split_sign = true;\n\
         \x20       }}\n\
         \x20   }}\n\
         \x20   if (!split_sign) {{\n\
         \x20       kr_radix_msd_raw_{core_suf}(raw, end, {bitwidth}, scratch, 4, 8);\n\
         \x20   }}\n\
         \x20   k = 0u;\n\
         \x20   for (; k < end4; k += 4u) {{\n\
         \x20       {u_ty} o0 = kr_radix_ord_to_{suffix}(kr_radix_load_{core_suf}(raw, k)),\n\
         \x20              o1 = kr_radix_ord_to_{suffix}(kr_radix_load_{core_suf}(raw, k + 1u)),\n\
         \x20              o2 = kr_radix_ord_to_{suffix}(kr_radix_load_{core_suf}(raw, k + 2u)),\n\
         \x20              o3 = kr_radix_ord_to_{suffix}(kr_radix_load_{core_suf}(raw, k + 3u));\n\
         \x20       {c_ty} d0, d1, d2, d3;\n\
         \x20       memcpy(&d0, &o0, sizeof(d0)); memcpy(&d1, &o1, sizeof(d1));\n\
         \x20       memcpy(&d2, &o2, sizeof(d2)); memcpy(&d3, &o3, sizeof(d3));\n\
         \x20       data[k] = d0; data[k + 1u] = d1; data[k + 2u] = d2; data[k + 3u] = d3;\n\
         \x20   }}\n\
         \x20   for (; k < end; k++) {{\n\
         \x20       {u_ty} o = kr_radix_ord_to_{suffix}(kr_radix_load_{core_suf}(raw, k));\n\
         \x20       {c_ty} d;\n\
         \x20       memcpy(&d, &o, sizeof(d));\n\
         \x20       data[k] = d;\n\
         \x20   }}\n\
         \x20   kr_free(scratch, scratch_bytes);\n\
         \x20   return true;\n\
         }}\n"
    )
    .unwrap();
}
