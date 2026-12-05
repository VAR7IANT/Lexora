#ifndef LEXORA_DESKTOP_H
#define LEXORA_DESKTOP_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {
    LEXORA_OK = 0,
    LEXORA_INVALID = -1, LEXORA_BAD_HANDLE = -2, LEXORA_BACKEND = -3,
    LEXORA_BUFFER = -4, LEXORA_NO_TEXT = -5, LEXORA_LIMIT = -6,
    LEXORA_INTERNAL = -127
};
enum { LEXORA_UNKNOWN = 0, LEXORA_TEXT_FIELD = 1, LEXORA_SENSITIVE = 2 };
enum {
    LEXORA_LEARNING = 1, LEXORA_PRIVATE = 2,
    LEXORA_INTELLIGENCE = 3, LEXORA_FUZZY_PINYIN = 4,
    LEXORA_TRADITIONAL = 5, LEXORA_NEXT_WORD = 6, LEXORA_NEURAL_MODEL = 7,
    LEXORA_SHUANGPIN_XIAOHE = 8, LEXORA_SHUANGPIN_MS = 9
};
enum {
    LEXORA_LETTER = 1, LEXORA_BACKSPACE = 2, LEXORA_ESCAPE = 3, LEXORA_SPACE = 4,
    LEXORA_ENTER = 5, LEXORA_PREVIOUS = 6, LEXORA_NEXT = 7, LEXORA_CHOOSE = 8,
    LEXORA_TOGGLE = 9
};
enum { LEXORA_PREEDIT = 1, LEXORA_CANDIDATE = 2, LEXORA_COMMIT = 3, LEXORA_PREDICTION = 4 };
/* Native input edit ceiling; persistent learning has its separate 64-byte cap. */
#define LEXORA_MAX_RAW_CODE_BYTES 128u
enum {
    LEXORA_HANDLED = 1, LEXORA_COMPOSING = 2, LEXORA_HAS_COMMIT = 4,
    LEXORA_CHINESE = 8, LEXORA_IN_PRIVATE = 16, LEXORA_LEARNING_ENABLED = 32
};

typedef struct lexora_state {
    uint32_t flags;
    uint32_t candidate_count;
    uint32_t page;
} lexora_state;

/* ABI version 1. Paths are UTF-8 and identify trusted, precompiled data.
   On error open leaves id at zero. A closed handle can never be reused. */
uint32_t lexora_abi_version(void);
int32_t lexora_open(const uint8_t *path, uint32_t length, uint64_t *id);
int32_t lexora_close(uint64_t id);

int32_t lexora_set_scope(uint64_t id, uint32_t scope);
int32_t lexora_option(uint64_t id, uint32_t option, uint32_t enabled);
int32_t lexora_reset(uint64_t id);
int32_t lexora_clear_learning(uint64_t id);
/* This query is side-effect free. A nonnegative result is 0 or 1. */
int32_t lexora_would_handle(uint64_t id, uint32_t kind, uint32_t value);
int32_t lexora_event(uint64_t id, uint32_t kind, uint32_t value, lexora_state *state);

/* Text is UTF-8 bytes, with no trailing NUL. With out=NULL and capacity=0,
   returns LEXORA_BUFFER for nonempty text and writes the required size.
   Outputs must not overlap. Two calls must observe the same snapshot. */
int32_t lexora_text(uint64_t id, uint32_t kind, uint32_t index,
                    uint8_t *out, uint32_t capacity, uint32_t *length);
/* Acknowledge successful insertion to enable opt-in learning. A new event,
   scope/mode change or reset drops an outstanding unacknowledged commit. */
int32_t lexora_finish_commit(uint64_t id, uint32_t accepted);
int32_t lexora_add_word(uint64_t id, const uint8_t *code, uint32_t code_len,
                        const uint8_t *text, uint32_t text_len);
/* Seed or increment a learned frequency (Chinese Han phrases or ASCII English 3-24 letters).
   Applied only in regular text fields when privacy mode is off. */
int32_t lexora_record_learned(uint64_t id, const uint8_t *code, uint32_t code_len,
                              const uint8_t *text, uint32_t text_len, uint32_t delta);
/* Optional ABI v1 extensions. Only the adapter's encrypted local store provides
   these absolute totals. Count 0 removes the key. last_seen_ms is UTC Unix time
   in ms; 0 means unknown.
   The adapter serializes a full snapshot replacement and subsequent upserts. */
int32_t lexora_record_learned_v2(uint64_t id, const uint8_t *code, uint32_t code_len,
                                 const uint8_t *text, uint32_t text_len,
                                 uint32_t count, uint64_t last_seen_ms, uint32_t corrections);
int32_t lexora_replace_learning_snapshot(uint64_t id);
/* One revocable, session-only insertion; correction is 0 or 1.
   The adapter must cancel on undo, deletion, or failed confirmation. */
int32_t lexora_preview_learned(uint64_t id, const uint8_t *code, uint32_t code_len,
                               const uint8_t *text, uint32_t text_len, uint32_t correction);
int32_t lexora_cancel_learning_preview(uint64_t id);
/* Uses lexora_text's output convention. Score metadata only, no user text;
   never exposes diagnostics from private or sensitive fields. */
int32_t lexora_candidate_diagnostic(uint64_t id, uint32_t index,
                                    uint8_t *out, uint32_t capacity, uint32_t *length);
/* Load an offline LXMD v1 model with mandatory 64-hex SHA-256 verification.
   Null/empty/mismatched hashes are rejected; failures leave native Rime intact. */
int32_t lexora_load_model(uint64_t id, const uint8_t *path, uint32_t path_len,
                          const uint8_t *sha256, uint32_t sha256_len);
/* Provide volatile in-memory preceding text for contextual reranking and next-word
   association. Dropped automatically in sensitive fields or privacy mode. */
int32_t lexora_set_context(uint64_t id, const uint8_t *text, uint32_t text_len);

/* All API calls are memory-safe when the caller supplies valid pointers and
   lengths. Calls may run concurrently, but the adapter must serialize a
   session's event/read/ack sequence. Operations already in flight may finish
   after close. No Rust object or allocation crosses the ABI. */
#ifdef __cplusplus
}
#endif
#endif
