#pragma once

#include "lexora.h"

#include <inputscope.h>

namespace lexora_learning {
enum class FieldKind { Unclassified, NormalText, ChatOrSearch, PrivateText, Sensitive, Unavailable };
enum class FieldLearning { Blocked, SelectedChinese, Normal };

inline constexpr wchar_t kExtendedLearningSetting[] = L"ExtendedLearning";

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
        switch (scope) {
            case IS_DEFAULT:
            case IS_TEXT:
            case IS_CHINESE_HALFWIDTH:
            case IS_CHINESE_FULLWIDTH:
                text = true;
                break;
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
                // Unknown values explicitly provided by the host are not the
                // same as no label. Retain fail-closed handling for those.
                sensitive = true;
                password = password || is_password_scope(scope);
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

inline FieldLearning field_learning(FieldKind kind, bool extended) {
    if (kind == FieldKind::NormalText ||
        (extended && kind == FieldKind::ChatOrSearch))
        return FieldLearning::Normal;
    if (extended && kind == FieldKind::Unclassified)
        return FieldLearning::SelectedChinese;
    return FieldLearning::Blocked;
}

inline uint32_t core_scope(FieldKind kind, FieldLearning policy) {
    if (kind == FieldKind::Sensitive) return LEXORA_SENSITIVE;
    return policy == FieldLearning::Blocked ? LEXORA_UNKNOWN : LEXORA_TEXT_FIELD;
}

inline bool permits_learning(FieldLearning policy, bool enabled, bool private_mode,
                             bool selected_chinese, bool normal_word) {
    if (!enabled || private_mode) return false;
    return policy == FieldLearning::Normal ? normal_word :
           policy == FieldLearning::SelectedChinese && selected_chinese;
}
}  // namespace lexora_learning
