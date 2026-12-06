#pragma once

#include "lexora.h"

#include <cstdint>
#include <string>

namespace lexora_learning {
// Track the ABI editor limit, not the smaller persistence limit. These
// host characters each occupy one UTF-8 byte.
constexpr std::size_t kMaxCompositionAscii = LEXORA_MAX_RAW_CODE_BYTES;

inline void append_learning_code_key(std::wstring& raw, uint32_t key) {
    if (raw.size() < kMaxCompositionAscii && ((key >= 'a' && key <= 'z') || key == '\''))
        raw.push_back(static_cast<wchar_t>(key));
}

inline void backspace_learning_code(std::wstring& raw) {
    if (!raw.empty()) raw.pop_back();
}

// Match core/desktop's correction semantics: picking a non-top1 slot, picking
// from a later page, or assembling a phrase segment-by-segment all count as
// explicit corrections over the default top-1 candidate.
inline bool is_correction_pick(bool segment_selected, bool segment_correction, bool corrected_pick) {
    return segment_selected || segment_correction || corrected_pick;
}
}  // namespace lexora_learning
