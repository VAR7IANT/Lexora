#pragma once

#include "common.h"
#include "lexora.h"

class DesktopApi {
public:
    DesktopApi() = default;
    DesktopApi(const DesktopApi&) = delete;
    DesktopApi& operator=(const DesktopApi&) = delete;
    ~DesktopApi() {
        if (module_) FreeLibrary(module_);
    }

    decltype(&::lexora_abi_version) lexora_abi_version = nullptr;
    decltype(&::lexora_open) lexora_open = nullptr;
    decltype(&::lexora_close) lexora_close = nullptr;
    decltype(&::lexora_set_scope) lexora_set_scope = nullptr;
    decltype(&::lexora_option) lexora_option = nullptr;
    decltype(&::lexora_reset) lexora_reset = nullptr;
    decltype(&::lexora_clear_learning) lexora_clear_learning = nullptr;
    decltype(&::lexora_would_handle) lexora_would_handle = nullptr;
    decltype(&::lexora_event) lexora_event = nullptr;
    decltype(&::lexora_text) lexora_text = nullptr;
    decltype(&::lexora_finish_commit) lexora_finish_commit = nullptr;
    decltype(&::lexora_record_learned) lexora_record_learned = nullptr;
    decltype(&::lexora_record_learned_v2) lexora_record_learned_v2 = nullptr;
    decltype(&::lexora_replace_learning_snapshot) lexora_replace_learning_snapshot = nullptr;
    decltype(&::lexora_preview_learned) lexora_preview_learned = nullptr;
    decltype(&::lexora_cancel_learning_preview) lexora_cancel_learning_preview = nullptr;
    decltype(&::lexora_candidate_diagnostic) lexora_candidate_diagnostic = nullptr;
    decltype(&::lexora_load_model) lexora_load_model = nullptr;
    decltype(&::lexora_set_context) lexora_set_context = nullptr;

    bool load(const std::wstring& dir) {
        if (module_) return true;
        // The installer puts all dependencies in the administrator-writable
        // program directory. Never search the foreground application's path.
        module_ = LoadLibraryExW((dir + L"lexora_desktop.dll").c_str(), nullptr,
                                 LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!module_) return false;
        const bool complete =
            symbol(lexora_abi_version, "lexora_abi_version") &&
            symbol(lexora_open, "lexora_open") &&
            symbol(lexora_close, "lexora_close") &&
            symbol(lexora_set_scope, "lexora_set_scope") &&
            symbol(lexora_option, "lexora_option") &&
            symbol(lexora_reset, "lexora_reset") &&
            symbol(lexora_clear_learning, "lexora_clear_learning") &&
            symbol(lexora_would_handle, "lexora_would_handle") &&
            symbol(lexora_event, "lexora_event") &&
            symbol(lexora_text, "lexora_text") &&
            symbol(lexora_finish_commit, "lexora_finish_commit");
        symbol(lexora_record_learned, "lexora_record_learned");
        symbol(lexora_record_learned_v2, "lexora_record_learned_v2");
        symbol(lexora_replace_learning_snapshot, "lexora_replace_learning_snapshot");
        symbol(lexora_preview_learned, "lexora_preview_learned");
        symbol(lexora_cancel_learning_preview, "lexora_cancel_learning_preview");
        symbol(lexora_candidate_diagnostic, "lexora_candidate_diagnostic");
        symbol(lexora_load_model, "lexora_load_model");
        symbol(lexora_set_context, "lexora_set_context");
        if (complete && lexora_abi_version() == 1) return true;
        FreeLibrary(module_);
        module_ = nullptr;
        return false;
    }
private:
    template <class T> bool symbol(T& out, const char* name) {
        out = reinterpret_cast<T>(GetProcAddress(module_, name));
        return out != nullptr;
    }
    HMODULE module_ = nullptr;
};
