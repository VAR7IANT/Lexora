#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <msctf.h>
#include <wrl/client.h>
#include <atomic>
#include <string>

using Microsoft::WRL::ComPtr;

inline constexpr CLSID kLexoraClsid =
    {0x95c3c349, 0x2da8, 0x4059, {0xb5, 0xf7, 0x94, 0x18, 0x42, 0x29, 0x4d, 0x70}};
inline constexpr GUID kLexoraProfile =
    {0x6c8fb19a, 0x5898, 0x4634, {0x98, 0xd1, 0x52, 0x3c, 0x3e, 0x0a, 0x93, 0x5f}};
inline constexpr LANGID kLexoraLanguage = MAKELANGID(LANG_CHINESE, SUBLANG_CHINESE_SIMPLIFIED);
inline constexpr wchar_t kSettingsKey[] = L"Software\\Lexora\\Alpha";
inline constexpr wchar_t kDisplayName[] = L"Lexora 拼音";

extern HINSTANCE g_module;
extern std::atomic<long> g_objects;

inline std::wstring module_path(HMODULE module) {
    std::wstring path(32768, L'\0');
    const DWORD size = GetModuleFileNameW(module, path.data(), static_cast<DWORD>(path.size()));
    if (size == 0 || size >= path.size()) return {};
    path.resize(size);
    return path;
}

inline std::string to_utf8(const std::wstring& text) {
    if (text.empty()) return {};
    const int size = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, text.data(),
                                        static_cast<int>(text.size()), nullptr, 0, nullptr, nullptr);
    if (!size) return {};
    std::string result(size, '\0');
    WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, text.data(),
                        static_cast<int>(text.size()), result.data(), size, nullptr, nullptr);
    return result;
}

inline std::wstring from_utf8(const std::string& text) {
    if (text.empty()) return {};
    const int size = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(),
                                        static_cast<int>(text.size()), nullptr, 0);
    if (!size) return {};
    std::wstring result(size, L'\0');
    MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(),
                        static_cast<int>(text.size()), result.data(), size);
    return result;
}

inline DWORD read_setting(const wchar_t* name) {
    DWORD result = 0;
    DWORD size = sizeof(result);
    if (RegGetValueW(HKEY_CURRENT_USER, kSettingsKey, name, RRF_RT_REG_DWORD, nullptr,
                     &result, &size) != ERROR_SUCCESS) return 0;
    return result;
}
