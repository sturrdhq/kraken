/* Writes many floats as text, one in each line. The Rust test makes the same floats and knows the right text.
 * Every f64 is also read again, and has to be the same one. Every f32 also becomes the f64 with the same digits.
 *
 *   float_test f32 FROM STEP COUNT    the floats with the bits FROM, FROM + STEP and so on
 *   float_test f64 SEED COUNT         random bits, and random numbers with a few digits
 *   float_test powers                 every power of ten: its highest 128 bits, and its logarithm to the base 2
 */
#include "kraken_rt.h"
#include "text.h"

/* The same as `Random` in src/runtime/std_tests.rs. */
static uint64_t next(uint64_t* state) {
    uint64_t z = *state += UINT64_C(0x9E3779B97F4A7C15);
    z = (z ^ (z >> 30)) * UINT64_C(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)) * UINT64_C(0x94D049BB133111EB);
    return z ^ (z >> 31);
}

static void put(uint8_t* text, size_t n) {
    text[n] = '\n';
    if (fwrite(text, 1, n + 1u, stdout) != n + 1u) exit(1);
}

int main(int argc, char** argv) {
    uint8_t text[KR_FMT_MOST + 1u];
    if (argc == 5 && strcmp(argv[1], "f32") == 0) {
        uint32_t bits = (uint32_t)strtoul(argv[2], NULL, 10);
        uint32_t step = (uint32_t)strtoul(argv[3], NULL, 10);
        for (uint64_t left = strtoull(argv[4], NULL, 10); left > 0; left--, bits += step) {
            float v;
            memcpy(&v, &bits, sizeof(v));
            size_t n = kr_fmt_f32(v, text);
            put(text, n);
            /* The same number as by way of the text. */
            double same = kr_float_of_f32(v), read = 0;
            if (isfinite(v) ? kr_parse_float((KrStrView){text, n}, &read) != KR_PARSE_OK || memcmp(&same, &read, sizeof(read)) != 0
                            : isfinite(same)) {
                text[n] = 0;
                fprintf(stderr, "%s becomes %.17g\n", (const char*)text, same);
                return 1;
            }
        }
        return 0;
    }
    if (argc == 4 && strcmp(argv[1], "f64") == 0) {
        uint64_t state = strtoull(argv[2], NULL, 10);
        for (uint64_t left = strtoull(argv[3], NULL, 10); left > 0; left--) {
            uint64_t bits = next(&state);
            double v;
            memcpy(&v, &bits, sizeof(v));
            if (left % 2u == 0) v = (double)(bits >> (bits % 64u)) / (double)(1u + (left % 1000u) * 100u);
            size_t n = kr_fmt_f64(v, text);
            put(text, n);
            double back = 0;
            if (isfinite(v) && (kr_parse_float((KrStrView){text, n}, &back) != KR_PARSE_OK || back != v)) {
                text[n] = 0;
                fprintf(stderr, "%s is read as %.17g\n", (const char*)text, back);
                return 1;
            }
        }
        return 0;
    }
    if (argc == 2 && strcmp(argv[1], "powers") == 0) {
        for (int power = -342; power <= 324; power++) {
            KrPower ten = kr_power_of_ten(power);
            printf("%016" PRIx64 "%016" PRIx64 " %d\n", ten.high, ten.low, kr_log2_of_ten(power));
        }
        return 0;
    }
    return 2;
}
