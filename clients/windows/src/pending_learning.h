#pragma once

#include "lexora.h"

#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <utility>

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

// One tentative word, never a history. TSF must establish current scope, settings,
// context identity and a collapsed caret before calling confirm().
class PendingLearning {
public:
    struct Word { std::wstring code; std::wstring text; bool correction = false; };
    bool active() const { return !word_.text.empty(); }
    const Word& word() const { return word_; }
    void stage(std::wstring code, std::wstring text, bool correction = false) {
        word_ = {std::move(code), std::move(text), correction};
    }
    void discard() { word_ = {}; }
    std::optional<Word> confirm(std::wstring_view observed, std::wstring_view suffix) {
        auto word = std::move(word_);
        word_ = {};
        if (word.text.empty() || observed != word.text) return std::nullopt;
        // A following ASCII space establishes an English word boundary. Otherwise
        // an email, identifier or a longer secret may start with this common word.
        const bool english = word.text.front() < 128;
        if (english) {
            if (suffix != L" ") return std::nullopt;
        } else if (!suffix.empty()) {
            // ASCII/CJK punctuation and space separators can follow a committed
            // CJK word before the next composition or Enter submission. Never
            // accept alphanumeric continuations or long arbitrary gaps.
            constexpr std::wstring_view kCjkBoundaries = L" 。！？、，；：”’）】》…,.!?;:";
            if (suffix.size() > 2) return std::nullopt;
            for (wchar_t ch : suffix) {
                if (kCjkBoundaries.find(ch) == std::wstring_view::npos) return std::nullopt;
            }
        }
        return word;
    }
private:
    Word word_;
};
}  // namespace lexora_learning
