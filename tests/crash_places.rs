//! Every message about a failed check says where it is: the file, the line and the column.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// One way to crash. The `@` is where the message has to point, and isn't part of the program.
struct Crash {
    name: &'static str,
    helper: &'static str,
    call: &'static str,
    message: &'static str,
    /// The message in a release build, if it is another one. See `kr_strview_slice_last`.
    release: Option<&'static str>,
    /// Only a program built with `--debug` stops here.
    only_debug: bool,
    /// What the program prints before that.
    printed: &'static str,
}

const CRASHES: &[Crash] = &[
    Crash {
        name: "index",
        helper: "fn index(xs: &[int], i: int) -> int { return xs[@i] }",
        call: "print(index(&[1, 2], 5))",
        message: "list index out of bounds: index 5, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "second_index_on_the_line",
        helper: "fn second_index_on_the_line(xs: &[int], i: int) -> int { return xs[0] + xs[@i + 1] }",
        call: "print(second_index_on_the_line(&[1, 2], 5))",
        message: "list index out of bounds: index 6, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "nested",
        helper: "fn nested(xs: &[[int]], i: int) -> int { return xs[0][@i] }",
        call: "print(nested(&[[1, 2]], 2))",
        message: "list index out of bounds: index 2, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "part_of_a_text",
        helper: r#"fn part_of_a_text(text: &str, i: int) -> &str { return text.split(",")[@i] }"#,
        call: r#"print(part_of_a_text("a,b", 2))"#,
        message: "list index out of bounds: index 2, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "line_of_a_text",
        helper: "fn line_of_a_text(text: &str, i: int) -> usize { return text.lines().len() + text.lines()[@i].len() }",
        call: r#"print(line_of_a_text("a", 1))"#,
        message: "list index out of bounds: index 1, len 1",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "store",
        helper: "fn store(xs: &mut [int], i: int) { xs[@i] = 4 }",
        call: r#"let mut xs = [1]
    store(&mut xs, 1)"#,
        message: "list index out of bounds: index 1, len 1",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "compound",
        helper: "fn compound(xs: &mut [int], i: int) { xs[@i] += 4 }",
        call: r#"let mut xs = [1]
    compound(&mut xs, 1)"#,
        message: "list index out of bounds: index 1, len 1",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "array",
        helper: "fn array(xs: &[int; 3], i: int) -> int { return xs[@i] }",
        call: "print(array(&[1, 2, 3], 3))",
        message: "array index out of bounds: index 3, len 3",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "array_store",
        helper: "fn array_store(xs: &mut [int; 3], i: int) { xs[@i] = 1 }",
        call: r#"let mut xs: [int; 3] = [1, 2, 3]
    array_store(&mut xs, 3)"#,
        message: "array index out of bounds: index 3, len 3",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "map",
        helper: "fn map(m: &[&str: int], k: &str) -> int { return m[@k] }",
        call: r#"let m = ["a": 1]
    print(map(&m, "b"))"#,
        message: "map key not found",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "map_store",
        helper: "fn map_store(m: &mut [&str: int], k: &str) { m[@k] += 1 }",
        call: r#"let mut m = ["a": 1]
    map_store(&mut m, "b")"#,
        message: "map key not found (`get_or_insert(key, value)` adds a missing one)",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "swap_i",
        helper: "fn swap_i(xs: &mut [int], i: int, j: int) { xs.swap(@i, j) }",
        call: r#"let mut xs = [1, 2]
    swap_i(&mut xs, 3, 0)"#,
        message: "list index out of bounds: index 3, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "swap_j",
        helper: "fn swap_j(xs: &mut [int], i: int, j: int) { xs.swap(i, @j) }",
        call: r#"let mut xs = [1, 2]
    swap_j(&mut xs, 0, 4)"#,
        message: "list index out of bounds: index 4, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "array_swap",
        helper: "fn array_swap(xs: &mut [int; 2], i: int, j: int) { xs.swap(i, @j) }",
        call: r#"let mut xs: [int; 2] = [1, 2]
    array_swap(&mut xs, 0, 4)"#,
        message: "array index out of bounds: index 4, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "read_number",
        helper: "fn read_number(data: &[u8], at: int) -> u64 { return data.read_u64_le(@at) }",
        call: "print(read_number(&[1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10], 5))",
        message: "list index out of bounds: 8 bytes at index 5, len 10",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "read_number_before",
        helper: "fn read_number_before(data: &[u8], at: int) -> u16 { return data.read_u16_be(@at - 1) }",
        call: "print(read_number_before(&[1u8, 2, 3], 0))",
        message: "list index out of bounds: 2 bytes at index -1, len 3",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "write_number",
        helper: "fn write_number(data: &mut [u8], at: usize) { data.write_u32_be(@at, 1) }",
        call: r#"let mut data = [0u8; 4][..].copy()
    write_number(&mut data, usize.max)"#,
        message: "list index out of bounds: 4 bytes at index 18446744073709551615, len 4",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "write_number_array",
        helper: "fn write_number_array(data: &mut [u8; 5], at: i32) { data.write_u32_le(@at, 1) }",
        call: r#"let mut data = [0u8; 5]
    write_number_array(&mut data, 2)"#,
        message: "array index out of bounds: 4 bytes at index 2, len 5",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "insert",
        helper: "fn insert(xs: &mut [int], i: int) { xs.insert(@i, 9) }",
        call: r#"let mut xs = [1, 2]
    insert(&mut xs, 3)"#,
        message: "list index out of bounds: index 3, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "part",
        helper: "fn part(xs: &[int], a: int, b: int) -> int { return xs[@a..b].len() as int }",
        call: "print(part(&[1, 2], 1, 3))",
        message: "list part out of bounds: 1..3, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "open_part",
        helper: "fn open_part(xs: &[int], a: int) -> int { return xs[@a..].len() as int }",
        call: "print(open_part(&[1, 2], 3))",
        message: "list part out of bounds: 3..2, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_part",
        helper: "fn text_part(s: &str, a: int, b: int) { print(s[@a..b]) }",
        call: r#"text_part("hello", 2, 9)"#,
        message: "text part out of bounds: 2..9, len 5",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "divide",
        helper: "fn divide(a: int, b: int) -> int { return a * 2 @/ b }",
        call: "print(divide(4, 0))",
        message: "division by zero",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "divide_in_parentheses",
        helper: "fn divide_in_parentheses(a: int, b: int) -> int { return (a + 1) @/ (b - b) }",
        call: "print(divide_in_parentheses(4, 1))",
        message: "division by zero",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "divide_after_a_comment",
        helper: r#"fn divide_after_a_comment(a: int, b: int) -> int {
    return (a // the `/` is below
        @/ b)
}"#,
        call: "print(divide_after_a_comment(4, 0))",
        message: "division by zero",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "remainder",
        helper: "fn remainder(a: u8, b: u8) -> u8 { return a @% b }",
        call: "print(remainder(4, 0))",
        message: "remainder by zero",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "divide_and_store",
        helper: r#"fn divide_and_store(a: int) -> int {
    let mut x = 5
    x @/= a
    return x
}"#,
        call: "print(divide_and_store(0))",
        message: "division by zero",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "smallest",
        helper: "fn smallest(a: i32, b: i32) -> i32 { return a @/ b }",
        call: "print(smallest(i32.min, -1))",
        message: "integer overflow in division",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "add",
        helper: "fn add(a: int, b: int) -> int { return a - 1 @+ b }",
        call: "print(add(int.max, 2))",
        message: "integer overflow",
        release: None,
        only_debug: true,
        printed: "",
    },
    Crash {
        name: "multiply",
        helper: "fn multiply(a: u8, b: u8) -> u8 { return a @* b + a * 0 }",
        call: "print(multiply(100, 3))",
        message: "integer overflow",
        release: None,
        only_debug: true,
        printed: "",
    },
    Crash {
        name: "subtract_and_store",
        helper: r#"fn subtract_and_store(a: usize) -> usize {
    let mut x = a
    x @-= 1
    return x
}"#,
        call: "print(subtract_and_store(0))",
        message: "integer overflow",
        release: None,
        only_debug: true,
        printed: "",
    },
    Crash {
        name: "negate",
        helper: "fn negate(a: i8) -> i8 { return @-a }",
        call: "print(negate(-128))",
        message: "integer overflow",
        release: None,
        only_debug: true,
        printed: "",
    },
    Crash {
        name: "clamp",
        helper: "fn clamp(a: int, b: int) -> int { return 5.@clamp(a, b) }",
        call: "print(clamp(3, 1))",
        message: "`low` is above `high` in `.clamp(low, high)`",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "below_zero",
        helper: r#"fn below_zero(xs: &[int], i: int) -> int { return xs[@i] }"#,
        call: r#"print(below_zero(&[1, 2], -1))"#,
        message: "list index out of bounds: index -1, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "below_zero_i32",
        helper: r#"fn below_zero_i32(xs: &mut [int], i: i32) { xs[@i - 300] = 5 }"#,
        call: r#"let mut xs = [1, 2]
    below_zero_i32(&mut xs, 100)"#,
        message: "list index out of bounds: index -200, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "below_zero_i8",
        helper: r#"fn below_zero_i8(xs: &[int], i: i8) -> int { return xs[@i] }"#,
        call: r#"print(below_zero_i8(&[1, 2], i8.min))"#,
        message: "list index out of bounds: index -128, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "below_zero_array",
        helper: r#"fn below_zero_array(xs: &[int; 3], i: int) -> int { return xs[@i] }"#,
        call: r#"print(below_zero_array(&[1, 2, 3], -3))"#,
        message: "array index out of bounds: index -3, len 3",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "below_zero_swap",
        helper: r#"fn below_zero_swap(xs: &mut [int], i: int) { xs.swap(0, @i) }"#,
        call: r#"let mut xs = [1, 2]
    below_zero_swap(&mut xs, -1)"#,
        message: "list index out of bounds: index -1, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "part_below_zero",
        helper: r#"fn part_below_zero(xs: &[int], i: int) -> usize { return xs[@i..2].len() }"#,
        call: r#"print(part_below_zero(&[1, 2], -1))"#,
        message: "list part out of bounds: -1..2, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "part_ends_below_zero",
        helper: r#"fn part_ends_below_zero(xs: &[int], i: int) -> usize { return xs[@1..i].len() }"#,
        call: r#"print(part_ends_below_zero(&[1, 2], -5))"#,
        message: "list part out of bounds: 1..-5, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "insert_below_zero",
        helper: "fn insert_below_zero(xs: &mut [int], i: int) { xs.insert(@i, 9) }",
        call: r#"let mut xs = [1, 2]
    insert_below_zero(&mut xs, -1)"#,
        message: "list index out of bounds: index -1, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "removed_part_ends_below_zero",
        helper: "fn removed_part_ends_below_zero(xs: &mut [int], i: int) { xs.remove_range(@1, i) }",
        call: r#"let mut xs = [1, 2]
    removed_part_ends_below_zero(&mut xs, -1)"#,
        message: "list part out of bounds: 1..-1, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "part_of_a_text_below_zero",
        helper: r#"fn part_of_a_text_below_zero(text: &str, i: int) -> &str { return text.split(",")[@i] }"#,
        call: r#"print(part_of_a_text_below_zero("a,b", -1))"#,
        message: "list index out of bounds: index -1, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "part_the_wrong_way_round",
        helper: r#"fn part_the_wrong_way_round(xs: &[int], i: int) -> usize { return xs[@i..1].len() }"#,
        call: r#"print(part_the_wrong_way_round(&[1, 2], 2))"#,
        message: "list part starts at 2, but ends at 1",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "large_usize",
        helper: r#"fn large_usize(xs: &[int]) -> int { return xs[@usize.max - xs.len()] }"#,
        call: r#"print(large_usize(&[1, 2]))"#,
        message: "list index out of bounds: index 18446744073709551613, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_too_short",
        helper: r#"fn text_too_short(text: &str, i: int) -> &str { return text[@i..9] }"#,
        call: r#"print(text_too_short("hello", 1))"#,
        message: "text part out of bounds: 1..9, len 5",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_below_zero",
        helper: r#"fn text_below_zero(text: &str, i: int) -> &str { return text[@i..] }"#,
        call: r#"print(text_below_zero("hello", -2))"#,
        message: "text part out of bounds: -2..5, len 5",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_the_wrong_way_round",
        helper: r#"fn text_the_wrong_way_round(text: &str, i: int) -> &str { return text[@i..1] }"#,
        call: r#"print(text_the_wrong_way_round("hello", 3))"#,
        message: "text part starts at 3, but ends at 1",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_starts_in_a_letter",
        helper: r#"fn text_starts_in_a_letter(text: &str, i: int) -> &str { return text[@i..4] }"#,
        call: r#"print(text_starts_in_a_letter("héllo", 2))"#,
        message: "text part 2..4 starts in the middle of `é` (bytes 1..3)",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_ends_in_an_emoji",
        helper: r#"fn text_ends_in_an_emoji(text: &str, i: int) -> &str { return text[@..i] }"#,
        call: r#"print(text_ends_in_an_emoji("ab😀", 5))"#,
        message: "text part 0..5 ends in the middle of `😀` (bytes 2..6)",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "last_too_large",
        helper: r#"fn last_too_large(xs: &[int], i: int) -> usize { return xs[@0..=i].len() }"#,
        call: r#"print(last_too_large(&[1, 2], 2))"#,
        message: "list part out of bounds: 0..=2, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "last_is_written",
        helper: r#"fn last_is_written(xs: &[int]) -> usize { return xs[@1..=7].len() }"#,
        call: r#"print(last_is_written(&[1, 2]))"#,
        message: "list part out of bounds: 1..=7, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "last_below_zero",
        helper: r#"fn last_below_zero(xs: &[int], i: int) -> usize { return xs[@0..=i].len() }"#,
        call: r#"print(last_below_zero(&[1, 2], -1))"#,
        message: "list part out of bounds: 0..=-1, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "last_far_below_zero",
        helper: r#"fn last_far_below_zero(xs: &[int], i: i8) -> usize { return xs[@..=i].len() }"#,
        call: r#"print(last_far_below_zero(&[1, 2], -2))"#,
        message: "list part out of bounds: 0..=-2, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "largest_last",
        helper: r#"fn largest_last(xs: &[int], i: int) -> usize { return xs[@0..=i].len() }"#,
        call: r#"print(largest_last(&[1, 2], int.max))"#,
        message: "list part out of bounds: 0..=9223372036854775807, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "smallest_last",
        helper: r#"fn smallest_last(xs: &[int], i: int) -> usize { return xs[@0..=i].len() }"#,
        call: r#"print(smallest_last(&[1, 2], int.min))"#,
        message: "list part out of bounds: 0..=-9223372036854775808, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "largest_usize_last",
        helper: r#"fn largest_usize_last(xs: &[int], i: usize) -> usize { return xs[@0..=i].len() }"#,
        call: r#"print(largest_usize_last(&[1, 2], usize.max))"#,
        message: "list part out of bounds: 0..=18446744073709551615, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "last_before_start",
        helper: r#"fn last_before_start(xs: &[int], i: int) -> usize { return xs[@i..=0].len() }"#,
        call: r#"print(last_before_start(&[1, 2], 2))"#,
        message: "list part starts at 2, but ends at 0",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_last_too_large",
        helper: r#"fn text_last_too_large(text: &str, i: int) -> usize { return text[@1..=i].len() }"#,
        call: r#"print(text_last_too_large("hello", 5))"#,
        message: "text part out of bounds: 1..=5, len 5",
        release: Some("text part is out of bounds, ends before it starts, or cuts a character in two, len 5"),
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_last_below_zero",
        helper: r#"fn text_last_below_zero(text: &str, i: int) -> usize { return text[@0..=i].len() }"#,
        call: r#"print(text_last_below_zero("hello", -5))"#,
        message: "text part out of bounds: 0..=-5, len 5",
        release: Some("text part is out of bounds, ends before it starts, or cuts a character in two, len 5"),
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_last_before_start",
        helper: r#"fn text_last_before_start(text: &str, i: int) -> usize { return text[@3..=i].len() }"#,
        call: r#"print(text_last_before_start("hello", 1))"#,
        message: "text part starts at 3, but ends at 1",
        release: Some("text part is out of bounds, ends before it starts, or cuts a character in two, len 5"),
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_last_in_a_letter",
        helper: r#"fn text_last_in_a_letter(text: &str, i: int) -> usize { return text[@0..=i].len() }"#,
        call: r#"print(text_last_in_a_letter("héllo", 1))"#,
        message: "text part 0..=1 ends in the middle of `é` (bytes 1..3)",
        release: Some("text part is out of bounds, ends before it starts, or cuts a character in two, len 6"),
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "assert_in_two_lines",
        helper: r#"fn assert_in_two_lines(a: int) {
    assert(@a > 3
        && a < 9)
}"#,
        call: r#"assert_in_two_lines(2)"#,
        message: "assertion failed: a > 3 && a < 9",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "assert_with_a_text",
        helper: r#"fn assert_with_a_text(a: &str) { assert(@a != "100%d \\ \"") }"#,
        call: r#"assert_with_a_text("100%d \\ \"")"#,
        message: r#"assertion failed: a != "100%d \\ \"""#,
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "plain_assert",
        helper: "fn plain_assert(a: int) { assert(@a > 3) }",
        call: "plain_assert(2)",
        message: "assertion failed: a > 3",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "text_of_assert",
        helper: r#"fn text_of_assert(a: int) { assert(@a > 3, f"a is {a}") }"#,
        call: "text_of_assert(2)",
        message: "assertion failed: a is 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "loop",
        helper: r#"fn loop(xs: &[int], n: int) -> int {
    let mut t = 0
    for i in 0..n {
        t += xs[@i]
    }
    return t
}"#,
        call: "print(loop(&[1, 2, 3], 4))",
        message: "list index out of bounds: index 3, len 3",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "fixed_index_in_a_loop",
        helper: r#"fn fixed_index_in_a_loop(xs: &[int], k: int, n: int) -> int {
    let mut t = 0
    for i in 0..n {
        print("round", i)
        t += xs[@k]
    }
    return t
}"#,
        call: "print(fixed_index_in_a_loop(&[1, 2, 3], 4, 3))",
        message: "list index out of bounds: index 4, len 3",
        release: None,
        only_debug: false,
        printed: r#"round 0
"#,
    },
    Crash {
        name: "loop_with_a_print",
        helper: r#"fn loop_with_a_print(xs: &[int], n: int) {
    for i in 0..n {
        print(xs[@i])
    }
}"#,
        call: "loop_with_a_print(&[1, 2, 3], 4)",
        message: "list index out of bounds: index 3, len 3",
        release: None,
        only_debug: false,
        printed: r#"1
2
3
"#,
    },
    Crash {
        name: "loop_back",
        helper: r#"fn loop_back(xs: &[int]) -> int {
    let mut t = 0
    let mut i = 2
    while true {
        t += xs[@i]
        i -= 1
    }
    return t
}"#,
        call: "print(loop_back(&[1, 2, 3]))",
        message: "list index out of bounds: index -1, len 3",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "two_lists",
        helper: r#"fn two_lists(a: &[int], b: &[int]) -> int {
    let mut t = 0
    for i in 0..a.len() {
        t += a[i] * b[@i]
    }
    return t
}"#,
        call: "print(two_lists(&[1, 2, 3], &[1, 2]))",
        message: "list index out of bounds: index 2, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "store_in_a_loop",
        helper: r#"fn store_in_a_loop(a: &mut [int], n: int) {
    for i in 0..n {
        a[@i] = i
    }
}"#,
        call: r#"let mut a = [0, 0]
    store_in_a_loop(&mut a, 3)"#,
        message: "list index out of bounds: index 2, len 2",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "generic",
        helper: "fn generic[T](xs: &[T], i: int) -> &T { return &xs[@i] }",
        call: r#"print(generic(&["a"], 1))"#,
        message: "list index out of bounds: index 1, len 1",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "method",
        helper: r#"struct Row {
    cells: [int]

    fn at(&self, i: int) -> int { return self.cells[@i] }
}"#,
        call: r#"let r = Row(cells: [1])
    print(r.at(1))"#,
        message: "list index out of bounds: index 1, len 1",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "in_a_text",
        helper: r#"fn in_a_text(xs: &[int], i: int) { print(f"it is {xs[@i]}") }"#,
        call: "in_a_text(&[1], 1)",
        message: "list index out of bounds: index 1, len 1",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "after_a_wide_letter",
        helper: r#"fn after_a_wide_letter(xs: &[int], i: int) { print("é", xs[@i]) }"#,
        call: "after_a_wide_letter(&[1], 1)",
        message: "list index out of bounds: index 1, len 1",
        release: None,
        only_debug: false,
        printed: "",
    },
    Crash {
        name: "main",
        helper: "fn first_of(xs: [int]) -> int { return xs[0] }",
        call: "print([1][@first_of([3])])",
        message: "list index out of bounds: index 3, len 1",
        release: None,
        only_debug: false,
        printed: "",
    },
];

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("kraken_places_{label}_{}_{count}", std::process::id()));
        fs::create_dir_all(&dir).expect("a folder");
        Self(dir)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        fs::write(path, text).expect("a file");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs `kraken` with a cache of its own, and returns the end code, the output and the messages.
fn kraken(dir: &Path, cache: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kraken"))
        .args(args)
        .current_dir(dir)
        .env("XDG_CACHE_HOME", cache)
        .output()
        .expect("kraken runs");
    text_of(out)
}

fn text_of(out: std::process::Output) -> (Option<i32>, String, String) {
    let text = |bytes| String::from_utf8(bytes).expect("UTF-8");
    (out.status.code(), text(out.stdout), text(out.stderr))
}

fn build(dir: &TempDir, mode: &str, file: &str, program: &str) {
    let (code, out, err) = kraken(&dir.0, &dir.0.join("cache"), &["build", mode, file, "-o", program]);
    assert_eq!(code, Some(0), "{file} {mode}: {out}{err}");
}

/// Takes the first `@` out of `text`, and adds the line and column where it was, counted from `line`.
fn marked(text: &str, line: usize) -> (String, Option<(usize, usize)>) {
    let Some(at) = text.find('@') else { return (text.to_string(), None) };
    let before = &text[..at];
    let start = before.rfind('\n').map_or(0, |end| end + 1);
    let place = (line + before.matches('\n').count(), before[start..].chars().count() + 1);
    (format!("{before}{}", &text[at + 1..]), Some(place))
}

/// One program with every crash in it, and the place of each. The first argument of the program is which one to run.
fn all_crashes(more_functions: usize) -> (String, Vec<(usize, usize)>) {
    let mut src = String::from("import \"std/os\"\n\n");
    let mut places = Vec::new();
    for crash in CRASHES {
        let (helper, place) = marked(crash.helper, src.matches('\n').count() + 1);
        places.push(place);
        src += &format!("{helper}\n\n");
    }
    for i in 0..more_functions {
        src += &format!("fn more_{i}(n: int) -> int {{ return n * {i} + 1 }}\n\n");
    }
    src += "fn main() {\n    let args = os.args()\n    let which = str(args[1])\n";
    for i in 0..more_functions {
        src += &format!("    if which == \"more_{i}\" {{ print(more_{i}(2)) }}\n");
    }
    for (crash, place) in CRASHES.iter().zip(&mut places) {
        src += &format!("    if which == \"{}\" {{\n        ", crash.name);
        let start = src.len() - src.rfind('\n').map_or(0, |end| end + 1);
        let (call, found) = marked(crash.call, src.matches('\n').count() + 1);
        if let Some((line, column)) = found {
            *place = Some((line, column + start));
        }
        src += &format!("{call}\n    }}\n");
    }
    src += "}\n";
    (src, places.into_iter().map(|place| place.expect("every crash has an `@`")).collect())
}

fn check_all(mode: &str, more_functions: usize) {
    let dir = TempDir::new("all");
    let (src, places) = all_crashes(more_functions);
    dir.write("main.kr", &src);
    build(&dir, mode, "main.kr", "program");
    let mut wrong = String::new();
    for (crash, (line, column)) in CRASHES.iter().zip(places) {
        if crash.only_debug && mode != "--debug" {
            continue;
        }
        let out = Command::new(dir.0.join("program")).arg(crash.name).output().expect("the program runs");
        let (code, out, err) = text_of(out);
        let says = crash.release.filter(|_| mode == "--release").unwrap_or(crash.message);
        let message = format!("kraken panic: {says}\n  --> main.kr:{line}:{column}\n");
        // After that, there are the functions that led to it, see `crash_list.rs`.
        let list = err.strip_prefix(&message).unwrap_or("");
        let has_list = list.starts_with("     in ") && list.lines().last().is_some_and(|last| last.contains(" main"));
        if code.is_some() || out != crash.printed || !has_list {
            wrong += &format!("{}: {code:?} {out:?}\n{err}wanted {:?}\n{message}\n", crash.name, crash.printed);
        }
    }
    assert!(wrong.is_empty(), "{mode}, {more_functions} more functions:\n{wrong}");
}

#[test]
fn every_crash_names_its_place_in_debug() {
    check_all("--debug", 0);
}

#[test]
fn every_crash_names_its_place_in_release() {
    check_all("--release", 0);
}

/// A program with this many functions is compiled in several pieces.
#[test]
fn every_crash_names_its_place_in_a_large_program() {
    check_all("--debug", 60);
    check_all("--release", 60);
}

/// The program can run on another computer, so it never says in which folder it was built.
#[test]
fn names_of_files_start_from_the_project() {
    let dir = TempDir::new("names");
    dir.write("app/kraken.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n");
    dir.write("app/src/main.kr", "import \"shop\"\n\nfn main() { print(shop.first(&[])) }\n");
    dir.write("app/src/shop/cart.kr", "pub fn first(xs: &[int]) -> int { return xs[0] }\n");
    dir.write("alone.kr", "fn first(xs: &[int]) -> int { return xs[0] }\n\nfn main() { print(first(&[])) }\n");
    let cache = dir.0.join("cache");
    let full = |name: &str| dir.0.join(name).display().to_string();
    let (in_app, alone) = (full("app/src/main.kr"), full("alone.kr"));
    let cart = "src/shop/cart.kr:1:45";
    let cases: [(&str, &[&str], &str); 6] = [
        ("app", &["run"], cart),
        ("app/src/shop", &["run"], cart),
        ("app", &["run", "src/main.kr"], cart),
        (".", &["run", &in_app], cart),
        (".", &["run", "alone.kr"], "alone.kr:1:41"),
        ("app", &["run", &alone], "alone.kr:1:41"),
    ];
    for (folder, args, place) in cases {
        let (_, _, err) = kraken(&dir.0.join(folder), &cache, args);
        let (function, main) = if place == cart { ("shop.first", "src/main.kr:3:19") } else { ("first", "alone.kr:3:19") };
        let wanted = format!(
            "kraken panic: list index out of bounds: index 0, len 0\n  --> {place}\n     in {function}\n     \
             called by main at {main}\n"
        );
        assert_eq!(err, wanted, "{args:?} in {folder}");
    }
}

#[test]
fn a_failed_test_names_its_place() {
    let dir = TempDir::new("test");
    dir.write("sums.kr", "test \"sums\" {\n    let two = 2\n    assert(two == 2)\n    assert(two == 3, \"not three\")\n}\n");
    let (code, out, err) = kraken(&dir.0, &dir.0.join("cache"), &["test", "sums.kr"]);
    assert_ne!(code, Some(0));
    let all = out + &err;
    assert!(all.contains("kraken panic: assertion failed: not three"), "{all}");
    assert!(all.contains("--> sums.kr:4:12"), "{all}");
}

/// A new line at the top of a file only changes the file with the places.
#[test]
fn new_lines_keep_the_compiled_pieces() {
    let dir = TempDir::new("lines");
    let (src, places) = all_crashes(60);
    let pieces = || {
        let files = fs::read_dir(dir.0.join("cache/kraken/shards")).expect("the folder with the pieces");
        files.filter(|file| file.as_ref().is_ok_and(|f| f.path().extension().is_some_and(|e| e == "o"))).count()
    };
    dir.write("main.kr", &src);
    build(&dir, "--release", "main.kr", "program");
    let before = pieces();
    dir.write("main.kr", &format!("\n\n\n{src}"));
    build(&dir, "--release", "main.kr", "program");
    assert_eq!(pieces(), before + 1);
    let out = Command::new(dir.0.join("program")).arg(CRASHES[0].name).output().expect("the program runs");
    let (_, _, err) = text_of(out);
    let (line, column) = places[0];
    assert!(err.contains(&format!("\n  --> main.kr:{}:{column}\n", line + 3)), "{err}");
}
