/* What `launcher` and `ask-launcher` say to each other, through a socket that only root and the website can open.
 *
 * A request is one program: the 4 letters of ASK, `r` to compile and run it or `f` to format it, the length of the
 * text, and the text. Or it is a package: `p`, and instead of the text what the git servers have sent, in the form for
 * `kraken docs --json --packs`. Then the asking side closes its direction. There is nothing else to say: no path, no
 * user, no number of a job and no option.
 *
 * The answer has the 4 letters of ANSWER, the stage that ended last, its exit code, the lengths of both outputs, and
 * the outputs. The exit codes are those of `sandbox`, and with 125 the launcher itself had a problem.
 *
 * A length has 4 bytes, the smallest part first. */
#ifndef LAUNCHER_H
#define LAUNCHER_H

#include <stdint.h>

#define SOCKET_FOLDER "/run/launcher"
#define SOCKET_PATH SOCKET_FOLDER "/socket"

#define ASK "KRQ1"
#define ASK_HEAD 9 /* letters, kind, length */
#define TO_RUN 'r'
#define TO_FORMAT 'f'
#define TO_READ 'p'
/* As in the website, see MOST_BYTES in server/website/api.kr. */
#define MOST_TEXT 65536u
/* As in the website, see MOST_PACKS_BYTES in server/reader.kr. */
#define MOST_PACKS (24u * 1024u * 1024u)

#define ANSWER "KRA1"
#define ANSWER_HEAD 14 /* letters, stage, exit code, length of stdout, length of stderr */
#define COMPILED 'c'
#define RAN 'r'
#define FORMATTED 'f'
#define HAS_READ 'p'
#define NOTHING 'n' /* the request was refused, or the launcher had a problem before the first stage */
/* The sandbox passes on 1 MiB at most, and adds a line of its own. */
#define MOST_OUTPUT (1024u * 1024u + 4096u)

/* The longest text for a kind of job, or 0 if there is no such job. */
static inline uint32_t most_for(unsigned char kind) {
    return kind == TO_RUN || kind == TO_FORMAT ? MOST_TEXT : kind == TO_READ ? MOST_PACKS : 0;
}

static inline void put_length(unsigned char* at, uint32_t n) {
    for (int i = 0; i < 4; i++) at[i] = (unsigned char)(n >> (8 * i));
}

static inline uint32_t get_length(const unsigned char* at) {
    return (uint32_t)at[0] | (uint32_t)at[1] << 8 | (uint32_t)at[2] << 16 | (uint32_t)at[3] << 24;
}

#endif
