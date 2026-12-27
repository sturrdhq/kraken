#include "tree_sitter/parser.h"

// The parts of Kraken that the rules in `grammar.js` can't describe.

enum Token {
    // The end of a line that ends a statement, and one that doesn't.
    NEWLINE,
    LINE_GOES_ON,
    BLOCK_COMMENT,
    STRING_CONTENT,
    // The same for `f"..."`, where a brace ends it too.
    FORMAT_CONTENT,
    // The same between two `"""`, where only another `"""` ends it.
    LONG_CONTENT,
    LONG_FORMAT_CONTENT,
    // The end of a line inside `"..."`, while somebody types and the second quote is missing. The rest of the file
    // keeps its colours.
    MISSING_QUOTE,
};

void *tree_sitter_kraken_external_scanner_create(void) { return NULL; }
void tree_sitter_kraken_external_scanner_destroy(void *scanner) { (void)scanner; }
unsigned tree_sitter_kraken_external_scanner_serialize(void *scanner, char *buffer) {
    (void)scanner;
    (void)buffer;
    return 0;
}
void tree_sitter_kraken_external_scanner_deserialize(void *scanner, const char *buffer, unsigned length) {
    (void)scanner;
    (void)buffer;
    (void)length;
}

static void advance(TSLexer *lexer) { lexer->advance(lexer, false); }

static bool is_space(int32_t c) { return c == ' ' || c == '\t' || c == '\r' || c == '\n'; }

static bool is_word(int32_t c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_';
}

// Reads the rest of a block comment, after its `/*`. There can be other comments inside it.
static void skip_block_comment(TSLexer *lexer) {
    unsigned depth = 1;
    while (depth > 0 && !lexer->eof(lexer)) {
        int32_t before = lexer->lookahead;
        advance(lexer);
        if (before == '/' && lexer->lookahead == '*') {
            advance(lexer);
            depth++;
        } else if (before == '*' && lexer->lookahead == '/') {
            advance(lexer);
            depth--;
        }
    }
}

// True if the code goes on after the end of this line: the next one starts with `.name` or `else`.
static bool goes_on(TSLexer *lexer) {
    while (!lexer->eof(lexer)) {
        if (is_space(lexer->lookahead)) {
            advance(lexer);
        } else if (lexer->lookahead == '/') {
            advance(lexer);
            if (lexer->lookahead == '*') {
                advance(lexer);
                skip_block_comment(lexer);
            } else if (lexer->lookahead == '/') {
                while (lexer->lookahead != '\n' && !lexer->eof(lexer)) advance(lexer);
            } else {
                return false;
            }
        } else if (lexer->lookahead == '.') {
            advance(lexer);
            return lexer->lookahead != '.';
        } else {
            for (const char *word = "else"; *word; word++) {
                if (lexer->lookahead != *word) return false;
                advance(lexer);
            }
            return !is_word(lexer->lookahead);
        }
    }
    return false;
}

// Reads text over several lines, up to an escape, a value or the `"""` at its end.
static bool read_long_text(TSLexer *lexer, bool is_format) {
    bool has_content = false;
    while (lexer->lookahead != '\\' && !lexer->eof(lexer) &&
           !(is_format && (lexer->lookahead == '{' || lexer->lookahead == '}'))) {
        lexer->mark_end(lexer);
        unsigned quotes = 0;
        while (lexer->lookahead == '"' && quotes < 3) {
            advance(lexer);
            quotes++;
        }
        if (quotes == 3) return has_content;
        if (quotes == 0) advance(lexer);
        has_content = true;
    }
    lexer->mark_end(lexer);
    return has_content;
}

bool tree_sitter_kraken_external_scanner_scan(void *scanner, TSLexer *lexer, const bool *valid) {
    (void)scanner;
    // After a mistake everything is valid, and then this can't tell if it is inside a string.
    if ((valid[LONG_CONTENT] || valid[LONG_FORMAT_CONTENT]) && !valid[NEWLINE]) {
        lexer->result_symbol = valid[LONG_CONTENT] ? LONG_CONTENT : LONG_FORMAT_CONTENT;
        return read_long_text(lexer, !valid[LONG_CONTENT]);
    }
    if ((valid[STRING_CONTENT] || valid[FORMAT_CONTENT]) && !valid[NEWLINE]) {
        bool is_format = valid[FORMAT_CONTENT];
        bool has_content = false;
        while (lexer->lookahead != '"' && lexer->lookahead != '\\' && lexer->lookahead != '\n' &&
               lexer->lookahead != '\r' && !lexer->eof(lexer) &&
               !(is_format && (lexer->lookahead == '{' || lexer->lookahead == '}'))) {
            advance(lexer);
            has_content = true;
        }
        lexer->result_symbol = is_format ? FORMAT_CONTENT : STRING_CONTENT;
        if (has_content || !valid[MISSING_QUOTE]) return has_content;
        lexer->result_symbol = MISSING_QUOTE;
        return lexer->lookahead == '\n' || lexer->lookahead == '\r' || lexer->eof(lexer);
    }
    while (is_space(lexer->lookahead)) {
        if (lexer->lookahead == '\n' && valid[NEWLINE]) {
            advance(lexer);
            lexer->mark_end(lexer);
            lexer->result_symbol = goes_on(lexer) ? LINE_GOES_ON : NEWLINE;
            return true;
        }
        lexer->advance(lexer, true);
    }
    if (valid[BLOCK_COMMENT] && lexer->lookahead == '/') {
        advance(lexer);
        if (lexer->lookahead != '*') return false;
        advance(lexer);
        skip_block_comment(lexer);
        lexer->mark_end(lexer);
        lexer->result_symbol = BLOCK_COMMENT;
        return true;
    }
    return false;
}
