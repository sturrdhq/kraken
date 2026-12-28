/* ============================================================================
 * std/time: clocks, waiting and dates
 *
 * Needs KRAKEN_RUNTIME_H before it.
 *
 * Dates are always UTC and follow today's calendar, also before 1582. The
 * functions only calculate, so they work the same on every system and thread.
 * ============================================================================ */
#ifndef KR_STD_CLOCK
#define KR_STD_CLOCK

#include <errno.h>
#include <time.h>

/* Milliseconds since 1970. This clock can jump when somebody sets it. */
KR_UNUSED static int64_t kr_time_now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* The time in 1/4096 of a millisecond since 1970, for `std/uuid`. It is always more than the last time, also if the clock
 * goes back: then it counts on from the last one. Only one part of a program has this function, so there is only one
 * `last`. A thread puts its number there in one step, so no two get the same one. */
KR_UNUSED static uint64_t kr_time_never_twice(void) {
    static uint64_t last;
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    const uint64_t ns = (uint64_t)t.tv_nsec;
    uint64_t time = ((uint64_t)t.tv_sec * 1000u + ns / 1000000u) << 12 | (ns % 1000000u) * 4096u / 1000000u;
    uint64_t before = __atomic_load_n(&last, __ATOMIC_RELAXED);
    do {
        if (time <= before) time = before + 1u;
    } while (!__atomic_compare_exchange_n(&last, &before, time, true, __ATOMIC_RELAXED, __ATOMIC_RELAXED));
    return time;
}

/* Nanoseconds since some moment. It never goes back, so use it to measure time. It stands still while the
 * computer sleeps. */
KR_UNUSED static int64_t kr_time_timer_ns(void) {
#if defined(__APPLE__)
    /* macOS uses this clock for all waits with a time, so a wait never seems to end too early. CLOCK_MONOTONIC
     * runs a bit faster or slower than that while macOS corrects the time, and it goes on during sleep. */
    return (int64_t)clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
#else
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
#endif
}

/* Waits at least this long, also if a signal interrupts it. */
KR_UNUSED static void kr_time_sleep_ms(int64_t ms) {
    if (ms <= 0) return;
    struct timespec left = {(time_t)(ms / 1000), (long)(ms % 1000) * 1000000};
    while (nanosleep(&left, &left) != 0 && errno == EINTR) {}
}

/* ---- Time limits ----
 *
 * A function that can wait takes `timeout_ms`: below 0 for no limit, and 0 to not
 * wait at all. One wait can take several steps, so it first works out the moment
 * to stop, on the clock of `kr_time_timer_ns`. */

#define KR_TIME_NEVER INT64_MAX

KR_UNUSED static int64_t kr_time_limit(int64_t timeout_ms) {
    if (timeout_ms < 0) return KR_TIME_NEVER;
    int64_t now = kr_time_timer_ns();
    if (timeout_ms > (KR_TIME_NEVER - now) / 1000000) return KR_TIME_NEVER;
    return now + timeout_ms * 1000000;
}

/* Nanoseconds until then, or 0 if it has passed. */
KR_UNUSED static int64_t kr_time_left(int64_t limit) {
    if (limit == KR_TIME_NEVER) return KR_TIME_NEVER;
    int64_t now = kr_time_timer_ns();
    return limit > now ? limit - now : 0;
}

typedef struct KrDate {
    int64_t year;
    int month;   /* 1 to 12 */
    int day;     /* 1 to 31 */
    int hour;
    int minute;
    int second;
    int ms;
    int weekday; /* 0 is Sunday */
} KrDate;

/* The calculation counts days from 1 March of the year 0, so a leap day is the
 * last day of a year. 146097 is the number of days in 400 years. */
KR_UNUSED static KrDate kr_time_to_date(int64_t unix_ms) {
    int64_t days = unix_ms / 86400000;
    int64_t rest = unix_ms % 86400000;
    if (rest < 0) {
        rest += 86400000;
        days--;
    }
    KrDate d;
    d.ms = (int)(rest % 1000);
    d.second = (int)(rest / 1000 % 60);
    d.minute = (int)(rest / 60000 % 60);
    d.hour = (int)(rest / 3600000);
    int64_t weekday = (days + 4) % 7;
    d.weekday = (int)(weekday < 0 ? weekday + 7 : weekday);

    int64_t from_march = days + 719468;
    int64_t era = (from_march >= 0 ? from_march : from_march - 146096) / 146097;
    int64_t day = from_march - era * 146097;
    int64_t year = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    int64_t in_year = day - (365 * year + year / 4 - year / 100);
    int64_t month = (5 * in_year + 2) / 153;
    d.day = (int)(in_year - (153 * month + 2) / 5) + 1;
    d.month = (int)(month < 10 ? month + 3 : month - 9);
    d.year = year + era * 400 + (d.month <= 2 ? 1 : 0);
    return d;
}

/* The other way. False if there is no such date, such as 30 February, or if it is
 * more than 200 million years away. `weekday` is not used. */
KR_UNUSED static bool kr_time_from_date(const KrDate* d, int64_t* unix_ms) {
    static const int days_in[] = {31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31};
    if (d->year < -200000000 || d->year > 200000000) return false;
    if (d->month < 1 || d->month > 12) return false;
    bool leap = d->year % 4 == 0 && (d->year % 100 != 0 || d->year % 400 == 0);
    int most = days_in[d->month - 1] + (d->month == 2 && leap ? 1 : 0);
    if (d->day < 1 || d->day > most) return false;
    if (d->hour < 0 || d->hour > 23 || d->minute < 0 || d->minute > 59) return false;
    if (d->second < 0 || d->second > 59 || d->ms < 0 || d->ms > 999) return false;

    int64_t year = d->year - (d->month <= 2 ? 1 : 0);
    int64_t era = (year >= 0 ? year : year - 399) / 400;
    int64_t in_era = year - era * 400;
    int64_t month = d->month > 2 ? d->month - 3 : d->month + 9;
    int64_t in_year = (153 * month + 2) / 5 + d->day - 1;
    int64_t days = era * 146097 + in_era * 365 + in_era / 4 - in_era / 100 + in_year - 719468;
    *unix_ms = ((days * 24 + d->hour) * 60 + d->minute) * 60000 + d->second * 1000 + d->ms;
    return true;
}

/* "2026-12-24T20:03:00.123Z", for logs. */
KR_UNUSED static KrStr kr_time_iso_text(int64_t unix_ms) {
    KrDate d = kr_time_to_date(unix_ms);
    char buf[64];
    const char* sign = d.year < 0 ? "-" : "";
    int64_t year = d.year < 0 ? -d.year : d.year;
    int n = snprintf(buf, sizeof(buf), "%s%04" PRId64 "-%02d-%02dT%02d:%02d:%02d.%03dZ", sign, year,
                     d.month, d.day, d.hour, d.minute, d.second, d.ms);
    return kr_str_from_view(kr_strview_lit(buf, (size_t)n));
}

/* "Thu, 24 Dec 2026 20:03:00 GMT", for HTTP headers. HTTP only knows years with 4
 * digits. */
KR_UNUSED static KrStr kr_time_http_text(int64_t unix_ms) {
    static const char days[] = "SunMonTueWedThuFriSat";
    static const char months[] = "JanFebMarAprMayJunJulAugSepOctNovDec";
    KrDate d = kr_time_to_date(unix_ms);
    char buf[64];
    int n = snprintf(buf, sizeof(buf), "%.3s, %02d %.3s %04" PRId64 " %02d:%02d:%02d GMT",
                     days + d.weekday * 3, d.day, months + (d.month - 1) * 3, d.year, d.hour, d.minute,
                     d.second);
    return kr_str_from_view(kr_strview_lit(buf, (size_t)n));
}

#endif
