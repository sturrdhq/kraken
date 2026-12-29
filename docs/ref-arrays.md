# Fixed Arrays

`[T; N]` holds exactly `N` values. The compiler knows the length, and the values need no memory of their own on the heap.

## Make one

```kraken
const SIZE = 4

fn main() {
    let days: [int; 3] = [31, 28, 31]
    let mut buffer = [0u8; 256]
    let grid = [[0; SIZE]; SIZE]
    buffer[0] = 1
    print(days, buffer.len(), grid.len(), buffer[0])
}
//> [31, 28, 31] 256 4 1
```

- `[value; N]` repeats a value. The value has to be one that copies by itself, such as a number.
- `[a, b, c]` is a [list](ref-lists.md), unless a fixed array is expected, as with `days` above.
- The length is a number or a calculation with [constants](ref-variables.md#const). It can't be a variable or a [type parameter](ref-generics.md).
- One array can take 2 MiB at most. Use a [list](ref-lists.md) for more.

## A fixed array or a list?

| | `[T; N]` | `[T]` |
| :--- | :--- | :--- |
| Length | Always the same | Grows and shrinks |
| Where the items are | In the variable or struct itself | On the heap |
| Copies by itself | Yes, if its items do | No |
| `push`, `pop`, `insert` and so on | No | Yes |

## What it can do

`a[i]`, `a[i] = v`, `==`, `for` loops and `print` work as for a list. An index that is a constant and too large is already an error when the program is built.

```kraken error
fn main() {
    let days: [int; 3] = [31, 28, 31]
    print(days[3])
}
```

```text
error: array index 3 is out of bounds for fixed array of length 3
```

These methods are the same as for a list:

| Method | What it does |
| :--- | :--- |
| [`len`](ref-lists.md#len), [`is_empty`](ref-lists.md#is_empty) | The length |
| [`get`](ref-lists.md#get), [`first`](ref-lists.md#first), [`last`](ref-lists.md#last), [`slice`](ref-lists.md#slice) | An item or a part, or `none` |
| [`contains`](ref-lists.md#contains), [`index_of`](ref-lists.md#index_of) | Search |
| [`sum`](ref-lists.md#sum), [`min`](ref-lists.md#min), [`max`](ref-lists.md#max) | All numbers added up, the smallest and the largest item |
| [`swap`](ref-lists.md#swap) | Swaps two items |
| [`sort_by`](ref-lists.md#sort_by) | Sorts the items |
| [`map`](ref-lists.md#map), [`filter`](ref-lists.md#filter) | A new list |
| [`find`](ref-lists.md#find), [`any`](ref-lists.md#any), [`all`](ref-lists.md#all), [`count`](ref-lists.md#count) | Search with a function |
| [`copy`](ref-lists.md#copy) | A second array |

A `[u8; N]` can also [read and write numbers](ref-bytes.md#numbers) as a list of bytes does.

## As a parameter

A function that only reads should take a [`&[T]`](ref-list-parts.md), because lists and fixed arrays of every length fit. To change the items, take a `&mut [T; N]`.

```kraken
fn average(xs: &[int]) -> int { return xs.sum() / xs.len() as int }

fn reset(xs: &mut [int; 3]) {
    for x in xs { *x = 0 }
}

fn main() {
    let mut days: [int; 3] = [31, 28, 31]
    print(average(&days), average(&[1, 2, 6]))
    reset(&mut days)
    print(days)
}
//> 30 3
//> [0, 0, 0]
```
