/* `is_letter()` of a `char`, for all letters that Unicode calls alphabetic, as in Rust. Only a program that calls it has
 * this and the table.
 *
 * Needs KRAKEN_RUNTIME_H and letters_table.h before it. A program in several parts sets KR_LETTERS_PARTS, and has the
 * table in only one of them. */

#if defined(KR_LETTERS_PARTS)
extern const uint8_t kr_letter_groups[];
extern const uint8_t kr_letter_blocks[][8];
extern const uint64_t kr_letter_bits[][2];
#endif

KR_UNUSED static inline bool kr_is_letter(uint32_t c) {
    if (c < 0x80u) return (c | 32u) - 'a' < 26u;
    /* Everything from here on is no letter. */
    if (c >= 0x33800u) return false;
    const uint64_t* bits = kr_letter_bits[kr_letter_blocks[kr_letter_groups[c >> 10]][c >> 7 & 7u]];
    return (bits[c >> 6 & 1u] >> (c & 63u) & 1u) != 0;
}
