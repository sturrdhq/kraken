# Methods of Built-in Types

Text, lists, bytes, maps, optionals, numbers and characters have these methods without an import.

## Text

| Method | What it does |
| :--- | :--- |
| [`.len`](ref-text.md#len) | How many bytes the text has. |
| [`.is_empty`](ref-text.md#is_empty) | Whether it has no bytes. |
| [`.byte`](ref-text.md#byte) | The byte at a position, or none after the end. |
| [`.bytes`](ref-text.md#bytes) | All bytes, without copying them. |
| [`.slice`](ref-text.md#slice) | The same as text[start..end], but none instead of a panic if a position is wrong. |
| [`.contains`](ref-text.md#contains) | Whether text is somewhere in it. |
| [`.starts_with`](ref-text.md#starts_with) | Whether it begins with text. |
| [`.ends_with`](ref-text.md#ends_with) | Whether it ends with text. |
| [`.find`](ref-text.md#find) | The position where text first starts, or none. |
| [`.trim`](ref-text.md#trim) | The text without white space at both ends. |
| [`.strip_prefix`](ref-text.md#strip_prefix) | The rest after text, or none if it doesn't begin with text. |
| [`.strip_suffix`](ref-text.md#strip_suffix) | The part before text, or none if it doesn't end with text. |
| [`.split`](ref-text.md#split) | The parts between each separator. |
| [`.lines`](ref-text.md#lines) | The lines, without their line ends. |
| [`.replace`](ref-text.md#replace) | New text with every from replaced by to. |
| [`.to_lower`](ref-text.md#to_lower) | New text with a to z for A to Z. |
| [`.to_upper`](ref-text.md#to_upper) | New text with A to Z for a to z. |
| [`.copy`](ref-text.md#copy) | A str with the same text. |
| [`.push`](ref-text.md#push) | Adds one character at the end. |
| [`.push_str`](ref-text.md#push_str) | Adds text at the end. |
| [`.reserve`](ref-text.md#reserve) | Gets memory for more bytes at once. |
| [`.parse_int`](ref-text.md#parse_int) | The whole number in the text, or none. |
| [`.parse_float`](ref-text.md#parse_float) | The number in the text, or none. |

## Lists

| Method | What it does |
| :--- | :--- |
| [`.len`](ref-lists.md#len) | How many items there are. |
| [`.is_empty`](ref-lists.md#is_empty) | Whether there are no items. |
| [`.slice`](ref-lists.md#slice) | The same as xs[start..end], but none instead of a panic if a position is wrong. |
| [`.contains`](ref-lists.md#contains) | Whether an equal item is in the list. |
| [`.find`](ref-lists.md#find) | The first item that f says yes to, or none. |
| [`.copy`](ref-lists.md#copy) | A second list with a copy of every item. |
| [`.push`](ref-lists.md#push) | Adds an item at the end. |
| [`.reserve`](ref-lists.md#reserve) | Gets memory for more items at once. |
| [`.get`](ref-lists.md#get) | A pointer to the item at a position, or none if there is no such item. |
| [`.first`](ref-lists.md#first) | A pointer to the first item, or none if the list is empty. |
| [`.last`](ref-lists.md#last) | A pointer to the last item, or none if the list is empty. |
| [`.sum`](ref-lists.md#sum) | All items added up, for a list of numbers. |
| [`.min`](ref-lists.md#min) | The smallest item, or none if the list is empty. |
| [`.max`](ref-lists.md#max) | The largest item, or none if the list is empty. |
| [`.index_of`](ref-lists.md#index_of) | The position of the first equal item, or none. |
| [`.join`](ref-lists.md#join) | All items in one text, with separator between them. |
| [`.filter`](ref-lists.md#filter) | A list with the items that f says yes to. |
| [`.map`](ref-lists.md#map) | A list with what f gives for each item. |
| [`.any`](ref-lists.md#any) | Whether f says yes to at least one item. |
| [`.all`](ref-lists.md#all) | Whether f says yes to every item. |
| [`.count`](ref-lists.md#count) | How many items f says yes to. |
| [`.sort_by`](ref-lists.md#sort_by) | Sorts the list itself. |
| [`.retain`](ref-lists.md#retain) | Keeps the items that f says yes to, and removes the others. |
| [`.insert`](ref-lists.md#insert) | Puts an item at a position and moves the ones after it up. |
| [`.append`](ref-lists.md#append) | Moves all items of another list to the end of this one. |
| [`.extend`](ref-lists.md#extend) | Adds a copy of each item. |
| [`.pop`](ref-lists.md#pop) | Takes out the last item. |
| [`.remove`](ref-lists.md#remove) | Takes out the item at a position and moves the ones after it down. |
| [`.truncate`](ref-lists.md#truncate) | Keeps the first len items and frees the others. |
| [`.remove_range`](ref-lists.md#remove_range) | Removes the items from start to just before end, and moves the ones after them down. |
| [`.clear`](ref-lists.md#clear) | Removes all items. |
| [`.reverse`](ref-lists.md#reverse) | Turns the order around. |
| [`.swap`](ref-lists.md#swap) | Swaps two items. |

## Bytes

| Method | What it does |
| :--- | :--- |
| [`.contains`](ref-bytes.md#contains) | Whether this byte is there, or these bytes one after the other. |
| [`.starts_with`](ref-bytes.md#starts_with) | Whether they begin with these bytes. |
| [`.ends_with`](ref-bytes.md#ends_with) | Whether they end with these bytes. |
| [`.trim`](ref-bytes.md#trim) | The bytes without the spaces, tabs and line ends at both ends. |
| [`.split`](ref-bytes.md#split) | The parts between the separators. |
| [`.lines`](ref-bytes.md#lines) | The lines, without \n or \r\n. |
| [`.index_of`](ref-bytes.md#index_of) | The first position of this byte, or where these bytes first start, or none. |
| [`.text`](ref-bytes.md#text-1) | The same bytes as text, without copying them, or none if they aren't valid UTF-8. |
| [`.read_u32_le`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.read_u16_le`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.read_u16_be`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.read_u32_be`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.read_u64_le`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.read_u64_be`](ref-bytes.md#read_u32_le) | Reads the number that starts at this position. |
| [`.write_u32_le`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`.write_u16_le`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`.write_u16_be`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`.write_u32_be`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`.write_u64_le`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |
| [`.write_u64_be`](ref-bytes.md#write_u32_le) | Writes the number over the bytes that are there. |

## Maps

| Method | What it does |
| :--- | :--- |
| [`.len`](ref-maps.md#len) | How many entries there are. |
| [`.is_empty`](ref-maps.md#is_empty) | Whether there are no entries. |
| [`.contains`](ref-maps.md#contains) | Whether there is an entry with this key. |
| [`.copy`](ref-maps.md#copy) | A second map with a copy of every entry. |
| [`.reserve`](ref-maps.md#reserve) | Gets memory for more entries at once. |
| [`.get`](ref-maps.md#get) | A pointer to the value, or none if the key isn't there. |
| [`.remove`](ref-maps.md#remove) | Takes an entry out and gives its value, or none. |
| [`.get_or_insert`](ref-maps.md#get_or_insert) | A &mut to the value of this key. |
| [`.next_key`](ref-maps.md#next_key) | The keys one by one, for an iterator over a map of your own. |

## Optionals

| Method | What it does |
| :--- | :--- |
| [`.copy`](ref-optionals.md#copy) | A copy of the value, or none. |
| [`.is_some`](ref-optionals.md#is_some) | Whether there is a value. |
| [`.is_none`](ref-optionals.md#is_none) | Whether it is none. |
| [`.take`](ref-optionals.md#take) | Moves the value out and leaves none behind. |

## Integers

| Method | What it does |
| :--- | :--- |
| [`.min`](ref-integers.md#min) | The smaller one of two numbers. |
| [`.max`](ref-integers.md#max) | The larger one of two numbers. |
| [`.clamp`](ref-integers.md#clamp) | The number itself, or low if it is smaller, or high if it is larger. |
| [`.abs`](ref-integers.md#abs) | The number without its sign. |
| [`.checked_add`](ref-integers.md#checked_add) | The result, or none if it doesn't fit. |
| [`.checked_sub`](ref-integers.md#checked_add) | The result, or none if it doesn't fit. |
| [`.checked_mul`](ref-integers.md#checked_add) | The result, or none if it doesn't fit. |
| [`.wrapping_add`](ref-integers.md#wrapping_add) | The result, which wraps around if it doesn't fit. |
| [`.wrapping_sub`](ref-integers.md#wrapping_add) | The result, which wraps around if it doesn't fit. |
| [`.wrapping_mul`](ref-integers.md#wrapping_add) | The result, which wraps around if it doesn't fit. |
| [`.saturating_add`](ref-integers.md#saturating_add) | The result, or the largest or smallest value of the type if it doesn't fit. |
| [`.saturating_sub`](ref-integers.md#saturating_add) | The result, or the largest or smallest value of the type if it doesn't fit. |
| [`.saturating_mul`](ref-integers.md#saturating_add) | The result, or the largest or smallest value of the type if it doesn't fit. |
| [`.count_ones`](ref-integers.md#count_ones) | How many bits of the number are 1. |
| [`.leading_zeros`](ref-integers.md#leading_zeros) | How many zeros the number begins with in binary, from its highest bit. |
| [`.trailing_zeros`](ref-integers.md#trailing_zeros) | How many zeros the number ends with in binary, which is also the place of its lowest 1. |

## Floats

| Method | What it does |
| :--- | :--- |
| [`.min`](ref-floats.md#min) | The smaller one of two numbers. |
| [`.max`](ref-floats.md#max) | The larger one of two numbers. |
| [`.clamp`](ref-floats.md#clamp) | The number itself, or low if it is smaller, or high if it is larger. |
| [`.abs`](ref-floats.md#abs) | The number without its sign. |
| [`.sqrt`](ref-floats.md#sqrt) | The square root. |
| [`.floor`](ref-floats.md#floor) | The next whole number below, as a float. |
| [`.ceil`](ref-floats.md#ceil) | The next whole number above, as a float. |
| [`.round`](ref-floats.md#round) | The nearest whole number, as a float. |
| [`.trunc`](ref-floats.md#trunc) | The number without the part after the point. |
| [`.is_nan`](ref-floats.md#is_nan) | Whether it is nan. |
| [`.is_inf`](ref-floats.md#is_inf) | Whether it is infinity, with either sign. |
| [`.is_finite`](ref-floats.md#is_finite) | Whether it is a normal number, so neither infinity nor nan. |

## Characters

| Method | What it does |
| :--- | :--- |
| [`.is_digit`](ref-bool-and-char.md#is_digit) | Whether it is one of 0 to 9. |
| [`.is_letter`](ref-bool-and-char.md#is_letter) | Whether it is a letter: of any language for a char, and only a to z and A to Z for a u8. |
| [`.is_space`](ref-bool-and-char.md#is_space) | Whether it is white space, such as a space, a tab or a new line. |

## Methods that several types have

### abs

| For | What it does |
| :--- | :--- |
| [Integers](ref-integers.md#abs) | The number without its sign. |
| [Floats](ref-floats.md#abs) | The number without its sign. |

### clamp

| For | What it does |
| :--- | :--- |
| [Integers](ref-integers.md#clamp) | The number itself, or low if it is smaller, or high if it is larger. |
| [Floats](ref-floats.md#clamp) | The number itself, or low if it is smaller, or high if it is larger. |

### contains

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#contains) | Whether text is somewhere in it. |
| [Lists](ref-lists.md#contains) | Whether an equal item is in the list. |
| [Bytes](ref-bytes.md#contains) | Whether this byte is there, or these bytes one after the other. |
| [Maps](ref-maps.md#contains) | Whether there is an entry with this key. |

### copy

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#copy) | A str with the same text. |
| [Lists](ref-lists.md#copy) | A second list with a copy of every item. |
| [Maps](ref-maps.md#copy) | A second map with a copy of every entry. |
| [Optionals](ref-optionals.md#copy) | A copy of the value, or none. |

### ends_with

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#ends_with) | Whether it ends with text. |
| [Bytes](ref-bytes.md#ends_with) | Whether they end with these bytes. |

### find

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#find) | The position where text first starts, or none. |
| [Lists](ref-lists.md#find) | The first item that f says yes to, or none. |

### get

| For | What it does |
| :--- | :--- |
| [Lists](ref-lists.md#get) | A pointer to the item at a position, or none if there is no such item. |
| [Maps](ref-maps.md#get) | A pointer to the value, or none if the key isn't there. |

### index_of

| For | What it does |
| :--- | :--- |
| [Lists](ref-lists.md#index_of) | The position of the first equal item, or none. |
| [Bytes](ref-bytes.md#index_of) | The first position of this byte, or where these bytes first start, or none. |

### is_empty

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#is_empty) | Whether it has no bytes. |
| [Lists](ref-lists.md#is_empty) | Whether there are no items. |
| [Maps](ref-maps.md#is_empty) | Whether there are no entries. |

### len

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#len) | How many bytes the text has. |
| [Lists](ref-lists.md#len) | How many items there are. |
| [Maps](ref-maps.md#len) | How many entries there are. |

### lines

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#lines) | The lines, without their line ends. |
| [Bytes](ref-bytes.md#lines) | The lines, without \n or \r\n. |

### max

| For | What it does |
| :--- | :--- |
| [Lists](ref-lists.md#max) | The largest item, or none if the list is empty. |
| [Integers](ref-integers.md#max) | The larger one of two numbers. |
| [Floats](ref-floats.md#max) | The larger one of two numbers. |

### min

| For | What it does |
| :--- | :--- |
| [Lists](ref-lists.md#min) | The smallest item, or none if the list is empty. |
| [Integers](ref-integers.md#min) | The smaller one of two numbers. |
| [Floats](ref-floats.md#min) | The smaller one of two numbers. |

### push

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#push) | Adds one character at the end. |
| [Lists](ref-lists.md#push) | Adds an item at the end. |

### remove

| For | What it does |
| :--- | :--- |
| [Lists](ref-lists.md#remove) | Takes out the item at a position and moves the ones after it down. |
| [Maps](ref-maps.md#remove) | Takes an entry out and gives its value, or none. |

### reserve

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#reserve) | Gets memory for more bytes at once. |
| [Lists](ref-lists.md#reserve) | Gets memory for more items at once. |
| [Maps](ref-maps.md#reserve) | Gets memory for more entries at once. |

### slice

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#slice) | The same as text[start..end], but none instead of a panic if a position is wrong. |
| [Lists](ref-lists.md#slice) | The same as xs[start..end], but none instead of a panic if a position is wrong. |

### split

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#split) | The parts between each separator. |
| [Bytes](ref-bytes.md#split) | The parts between the separators. |

### starts_with

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#starts_with) | Whether it begins with text. |
| [Bytes](ref-bytes.md#starts_with) | Whether they begin with these bytes. |

### trim

| For | What it does |
| :--- | :--- |
| [Text](ref-text.md#trim) | The text without white space at both ends. |
| [Bytes](ref-bytes.md#trim) | The bytes without the spaces, tabs and line ends at both ends. |
