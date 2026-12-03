#include "runtime.h"

#include <cstdio>
#include <oleauto.h>
#include <string_view>

int wmain(int argc, wchar_t** argv) {
    if (argc != 2) return 1;
    if (FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED))) return 2;
    const auto check = [&]() -> int {
        ComPtr<ITfTextInputProcessorEx> tip;
        const auto status = CoCreateInstance(kLexoraClsid, nullptr, CLSCTX_INPROC_SERVER,
                                             IID_PPV_ARGS(&tip));
        if (std::wstring_view(argv[1]) == L"--uninstalled")
            return status == REGDB_E_CLASSNOTREG ? 0 : 3;
        if (FAILED(status)) {
            std::printf("COM activation failed: 0x%08lx\n", static_cast<unsigned long>(status));
            return 4;
        }
        ComPtr<ITfInputProcessorProfiles> profiles;
        if (FAILED(CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr,
                                    CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&profiles)))) return 5;
        BSTR name = nullptr;
        const auto description = profiles->GetLanguageProfileDescription(kLexoraClsid, kLexoraLanguage,
                                                                         kLexoraProfile, &name);
        const bool exists = SUCCEEDED(description) && name;
        SysFreeString(name);
        if (!exists) return 6;

        DesktopApi engine;
        const auto dir = std::wstring(argv[1]) + L"\\";
        if (!engine.load(dir)) return 7;
        const auto assets = to_utf8(dir + L"rime");
        uint64_t id = 0;
        if (engine.lexora_open(reinterpret_cast<const uint8_t*>(assets.data()),
                               static_cast<uint32_t>(assets.size()), &id) != LEXORA_OK) return 8;
        const auto compose = [&]() -> int {
            lexora_state state{};
            for (const unsigned char ch : std::string_view("nihao")) {
                if (engine.lexora_event(id, LEXORA_LETTER, ch, &state) != LEXORA_OK ||
                    !(state.flags & LEXORA_COMPOSING)) return 9;
            }
            const auto read = [&](uint32_t kind, uint32_t index) {
                uint8_t bytes[128]{};
                uint32_t count = 0;
                if (engine.lexora_text(id, kind, index, bytes, sizeof(bytes), &count) != LEXORA_OK)
                    return std::wstring{};
                return from_utf8(std::string(reinterpret_cast<const char*>(bytes), count));
            };
            for (uint32_t index = 0; index < state.candidate_count; ++index) {
                if (read(LEXORA_CANDIDATE, index) != L"你好") continue;
                if (engine.lexora_event(id, LEXORA_CHOOSE, index, &state) != LEXORA_OK ||
                    !(state.flags & LEXORA_HAS_COMMIT) || read(LEXORA_COMMIT, 0) != L"你好") return 10;
                return engine.lexora_finish_commit(id, 1) == LEXORA_OK ? 0 : 11;
            }
            return 12;
        };
        const auto result = compose();
        engine.lexora_close(id);
        return result;
    };
    const auto result = check();
    CoUninitialize();
    return result;
}
