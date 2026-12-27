/* `list.retain(keep)`, written out once for each call: ITEM_X, CLOSURE_X and the ending _X are filled in, KEEP_X(a) calls the
 * closure with the item at `a`, and CLOSE_X(a) closes that item. The ones that stay move up in one go, and the others are
 * closed at once, in the order of the list. If the closure crashes, the gap is closed, so the list has every item that was
 * not taken out yet. */
typedef struct { ITEM_X* items; size_t* len; size_t kept, at, n; } KrGap_X;
KR_UNUSED static inline void kr_close_gap_X(KrGap_X* gap) {
    if (gap->at != gap->n) memmove(gap->items + gap->kept, gap->items + gap->at, (gap->n - gap->at) * sizeof(ITEM_X));
    *gap->len = gap->kept + (gap->n - gap->at);
}
KR_UNUSED static void kr_retain_X(ITEM_X* items, size_t* len, CLOSURE_X f) {
    size_t n = *len, first = 0;
    while (first < n && KEEP_X(items + first)) first++;
    if (first == n) return;
    __attribute__((cleanup(kr_close_gap_X))) KrGap_X gap = {items, len, first, first + 1, n};
    CLOSE_X(items + first);
    while (gap.at < n) {
        ITEM_X* item = items + gap.at;
        bool keep = KEEP_X(item);
        gap.at++;
        if (CLOSES_X) {
            if (keep) items[gap.kept++] = *item;
            else CLOSE_X(item);
        } else {
            items[gap.kept] = *item;
            gap.kept += keep;
        }
    }
}
