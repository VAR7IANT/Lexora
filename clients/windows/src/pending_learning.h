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
        } else if (!suffix.empty() && suffix != L" ") {
            // ASCII punctuation can be passed through by TSF at commit. These
            // exact separators are safe for a wholly CJK selected word only.
            constexpr std::wstring_view kCjkBoundaries = L"。！？、，；：,.!?;:";
            if (suffix.size() != 1 || kCjkBoundaries.find(suffix.front()) == std::wstring_view::npos)
                return std::nullopt;
        }
        return word;
    }
private:
    Word word_;
};
}  // namespace lexora_learning
