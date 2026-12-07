#pragma once

// Single source of the desktop version shown in the settings window and, with
// developer mode on, in the candidate window. tests/dev_mode.cpp checks that it
// matches Lexora.iss so an installer can never report a different version.

#include <string>

#define LEXORA_VERSION_W L"0.1.0-alpha.11"

// build.ps1 writes build_info.h (short git commit) next to the objects; a build
// without it (no git checkout) simply shows no commit.
#if defined(__has_include)
#if __has_include("build_info.h")
#include "build_info.h"
#endif
#endif
#ifndef LEXORA_BUILD_COMMIT_W
#define LEXORA_BUILD_COMMIT_W L""
#endif

namespace lexora_version {

inline constexpr wchar_t kVersion[] = LEXORA_VERSION_W;
inline constexpr wchar_t kCommit[] = LEXORA_BUILD_COMMIT_W;

// Settings value under HKCU\Software\Lexora\Alpha; 0 or missing = off.
inline constexpr wchar_t kDevModeSetting[] = L"DevMode";

// "开发者模式 · 0.1.0-alpha.10 · 6fa7778" (commit part only when known).
inline std::wstring dev_label(const wchar_t* version = kVersion, const wchar_t* commit = kCommit) {
    std::wstring label = L"开发者模式 · ";
    label += version;
    if (commit && *commit) {
        label += L" · ";
        label += commit;
    }
    return label;
}

}  // namespace lexora_version
