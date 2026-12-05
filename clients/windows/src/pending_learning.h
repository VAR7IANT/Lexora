#pragma once

#include <optional>
#include <string>
#include <string_view>
#include <utility>

namespace lexora_learning {
// One tentative word, never a history. TSF must establish current scope, settings,
// context identity and a collapsed caret before calling confirm().
class PendingLearning {
public:
    struct Word { std::wstring code; std::wstring text; };
    bool active() const { return !word_.text.empty(); }
    void stage(std::wstring code, std::wstring text) { word_ = {std::move(code), std::move(text)}; }
    void discard() { word_ = {}; }
    std::optional<Word> confirm(std::wstring_view observed, std::wstring_view suffix) {
        auto word = std::move(word_);
        word_ = {};
        if (word.text.empty() || observed != word.text) return std::nullopt;
        // A following ASCII space establishes an English word boundary. Otherwise
        // an email, identifier or a longer secret may start with this common word.
        const bool english = word.text.front() < 128;
        if (suffix != L" " && (english || !suffix.empty())) return std::nullopt;
        return word;
    }
private:
    Word word_;
};
}  // namespace lexora_learning
