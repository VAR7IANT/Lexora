#pragma once

#include "lexora.h"

#include <inputscope.h>
#include <oleauto.h>

namespace lexora_learning {
enum class FieldKind { Unclassified, NormalText, ChatOrSearch, PrivateText, Sensitive, Unavailable };
enum class FieldLearning { Blocked, Normal };

enum class ScopeRead { Absent, Present, Unavailable };

// TSF documents S_FALSE as the host not supporting this app property.
inline ScopeRead app_property_status(HRESULT hr, bool has_property) {
    if (hr == S_FALSE && !has_property) return ScopeRead::Absent;
    return hr == S_OK && has_property ? ScopeRead::Present : ScopeRead::Unavailable;
}

inline ScopeRead scope_value_status(HRESULT hr, const VARIANT& value, bool collapsed) {
    if (hr == S_OK && value.vt == VT_UNKNOWN && value.punkVal) return ScopeRead::Present;
    // S_FALSE also covers a range with mixed property values. Accept an empty
    // result as unlabeled only for a collapsed caret, not a selected range.
    if ((hr == S_OK || hr == S_FALSE) && value.vt == VT_EMPTY && collapsed)
        return ScopeRead::Absent;
    return ScopeRead::Unavailable;
}

// Inverted DWORD under HKCU\Software\Lexora\Alpha: 0 (or absent) = full-scenario
// learning enabled by default; non-zero = explicitly disabled by the user.
inline constexpr wchar_t kLearningOffSetting[] = L"LearningOff";

inline bool is_learning_enabled(DWORD learning_off) {
    return learning_off == 0;
}

inline bool is_password_scope(InputScope scope) {
    switch (scope) {
        case IS_PASSWORD:
        case IS_NUMERIC_PASSWORD:
        case IS_NUMERIC_PIN:
        case IS_ALPHANUMERIC_PIN:
        case IS_ALPHANUMERIC_PIN_SET:
            return true;
        default:
            return false;
    }
}

struct InputScopePolicy {
    bool text = false;
    bool chat_or_search = false;
    bool private_text = false;
    bool sensitive = false;
    bool password = false;

    void add(InputScope scope) {
        if (is_password_scope(scope)) {
            sensitive = true;
            password = true;
            return;
        }
        switch (scope) {
            case IS_CHAT:
            case IS_CHAT_WITHOUT_EMOJI:
            case IS_SEARCH:
            case IS_SEARCH_INCREMENTAL:
                chat_or_search = true;
                break;
            case IS_PRIVATE:
                private_text = true;
                break;
            default:
                // Full-scenario mode: every non-password/non-PIN input box
                // (ordinary text, browser URL/search bars, chat, IDE, terminal,
                // forms, etc.) allows Chinese composition and learning; word-shape
                // filtering still rejects digits/OTPs, URLs, emails, and secrets.
                text = true;
                break;
        }
    }

    FieldKind kind() const {
        if (sensitive) return FieldKind::Sensitive;
        if (private_text) return FieldKind::PrivateText;
        if (chat_or_search) return FieldKind::ChatOrSearch;
        return text ? FieldKind::NormalText : FieldKind::Unclassified;
    }
};

// Full-scenario learning policy: strictly exclude only Password / PIN /
// keyboard-disabled sensitive fields. Manual Privacy Mode and the master
// learning switch are enforced separately in permits_learning() and Tip.
inline FieldLearning field_learning(FieldKind kind) {
    return kind == FieldKind::Sensitive ? FieldLearning::Blocked : FieldLearning::Normal;
}

inline uint32_t core_scope(FieldKind kind, FieldLearning policy) {
    if (kind == FieldKind::Sensitive) return LEXORA_SENSITIVE;
    return policy == FieldLearning::Blocked ? LEXORA_UNKNOWN : LEXORA_TEXT_FIELD;
}

inline bool permits_learning(FieldLearning policy, bool enabled, bool private_mode,
                             bool normal_word) {
    return policy == FieldLearning::Normal && enabled && !private_mode && normal_word;
}
}  // namespace lexora_learning
