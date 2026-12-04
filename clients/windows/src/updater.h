#pragma once

#include "common.h"

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cstdint>
#include <cstdio>
#include <functional>
#include <string>
#include <vector>

namespace lexora_updater {

constexpr wchar_t kRepoOwner[] = L"VAR7IANT";
constexpr wchar_t kRepoName[] = L"Lexora";

struct ReleaseInfo {
    std::wstring tag;           // e.g. L"v0.1.0-alpha.2"
    std::wstring asset_name;    // e.g. L"Lexora-0.1.0-alpha.2-windows-x64.exe"
    std::wstring asset_url;     // HTTPS download URL
    std::wstring checksum_url;  // HTTPS SHA256SUMS.txt URL
    uint64_t asset_size = 0;
};

struct CheckResult {
    bool ok = false;
    bool has_update = false;
    ReleaseInfo latest;
    std::wstring message;
};

struct DownloadResult {
    bool ok = false;
    std::wstring local_path;
    std::wstring sha256;
    std::wstring message;
};

struct SemVer {
    int major = 0;
    int minor = 0;
    int patch = 0;
    bool is_prerelease = false;
    int pre_stage = 0;  // 0=other, 1=alpha, 2=beta, 3=rc
    int pre_num = 0;
    bool valid = false;
};

inline SemVer parse_semver(const std::wstring& raw) {
    SemVer v{};
    size_t i = 0;
    while (i < raw.size() && (raw[i] == L'v' || raw[i] == L'V' || raw[i] == L' ')) ++i;
    auto read_int = [&](int& out) -> bool {
        if (i >= raw.size() || raw[i] < L'0' || raw[i] > L'9') return false;
        long long acc = 0;
        while (i < raw.size() && raw[i] >= L'0' && raw[i] <= L'9') {
            acc = acc * 10 + (raw[i] - L'0');
            if (acc > 1000000) return false;
            ++i;
        }
        out = static_cast<int>(acc);
        return true;
    };
    if (!read_int(v.major)) return v;
    if (i >= raw.size() || raw[i] != L'.') return v;
    ++i;
    if (!read_int(v.minor)) return v;
    if (i < raw.size() && raw[i] == L'.') {
        ++i;
        if (!read_int(v.patch)) return v;
    }
    if (i < raw.size() && raw[i] == L'-') {
        v.is_prerelease = true;
        ++i;
        std::wstring pre;
        while (i < raw.size() && raw[i] != L'+' && raw[i] != L' ') {
            wchar_t ch = raw[i++];
            if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
            pre.push_back(ch);
        }
        if (pre.rfind(L"alpha", 0) == 0) v.pre_stage = 1;
        else if (pre.rfind(L"beta", 0) == 0) v.pre_stage = 2;
        else if (pre.rfind(L"rc", 0) == 0) v.pre_stage = 3;
        const size_t dot = pre.find_last_of(L'.');
        if (dot != std::wstring::npos && dot + 1 < pre.size()) {
            long long num = 0;
            bool ok = true;
            for (size_t k = dot + 1; k < pre.size(); ++k) {
                if (pre[k] < L'0' || pre[k] > L'9') {
                    ok = false;
                    break;
                }
                num = num * 10 + (pre[k] - L'0');
                if (num > 1000000) {
                    ok = false;
                    break;
                }
            }
            if (ok) v.pre_num = static_cast<int>(num);
        }
    }
    v.valid = true;
    return v;
}

// Returns > 0 if a > b, < 0 if a < b, 0 if equal.
inline int compare_semver(const std::wstring& a_str, const std::wstring& b_str) {
    const SemVer a = parse_semver(a_str);
    const SemVer b = parse_semver(b_str);
    if (!a.valid || !b.valid) return 0;
    if (a.major != b.major) return a.major < b.major ? -1 : 1;
    if (a.minor != b.minor) return a.minor < b.minor ? -1 : 1;
    if (a.patch != b.patch) return a.patch < b.patch ? -1 : 1;
    if (a.is_prerelease != b.is_prerelease) return a.is_prerelease ? -1 : 1;
    if (!a.is_prerelease) return 0;
    if (a.pre_stage != b.pre_stage) return a.pre_stage < b.pre_stage ? -1 : 1;
    if (a.pre_num != b.pre_num) return a.pre_num < b.pre_num ? -1 : 1;
    return 0;
}

inline bool is_safe_asset_filename(const std::wstring& name) {
    if (name.size() < 16 || name.size() > 128) return false;
    if (name.rfind(L"Lexora-", 0) != 0) return false;
    const std::wstring suffix = L"-windows-x64.exe";
    if (name.size() <= suffix.size() ||
        name.compare(name.size() - suffix.size(), suffix.size(), suffix) != 0) {
        return false;
    }
    for (wchar_t ch : name) {
        const bool ok = (ch >= L'a' && ch <= L'z') || (ch >= L'A' && ch <= L'Z') ||
                        (ch >= L'0' && ch <= L'9') || ch == L'.' || ch == L'-' || ch == L'_';
        if (!ok) return false;
    }
    if (name.find(L"..") != std::wstring::npos) return false;
    return true;
}

namespace detail {

using HINTERNET = LPVOID;
using INTERNET_PORT = WORD;

struct UrlComponentsW {
    DWORD dwStructSize;
    LPWSTR lpszScheme;
    DWORD dwSchemeLength;
    int nScheme;
    LPWSTR lpszHostName;
    DWORD dwHostNameLength;
    INTERNET_PORT nPort;
    LPWSTR lpszUserName;
    DWORD dwUserNameLength;
    LPWSTR lpszPassword;
    DWORD dwPasswordLength;
    LPWSTR lpszUrlPath;
    DWORD dwUrlPathLength;
    LPWSTR lpszExtraInfo;
    DWORD dwExtraInfoLength;
};

constexpr DWORD kAccessTypeDefaultProxy = 0;
constexpr DWORD kAccessTypeAutomaticProxy = 4;
constexpr DWORD kFlagSecure = 0x00800000;
constexpr DWORD kQueryStatusCode = 19;
constexpr DWORD kQueryContentLength = 5;
constexpr DWORD kQueryFlagNumber = 0x20000000;
constexpr int kSchemeHttps = 2;
constexpr DWORD kOptionRedirectPolicy = 88;
constexpr DWORD kRedirectDisallowHttpsToHttp = 0;  // WINHTTP_OPTION_REDIRECT_POLICY_FALLBACK_HTTPS_TO_HTTP is 1; default is disallow

struct WinHttpApi {
    HMODULE mod = nullptr;
    HINTERNET(WINAPI* Open)(LPCWSTR, DWORD, LPCWSTR, LPCWSTR, DWORD) = nullptr;
    HINTERNET(WINAPI* Connect)(HINTERNET, LPCWSTR, INTERNET_PORT, DWORD) = nullptr;
    HINTERNET(WINAPI* OpenRequest)(HINTERNET, LPCWSTR, LPCWSTR, LPCWSTR, LPCWSTR, LPCWSTR*, DWORD) = nullptr;
    BOOL(WINAPI* SendRequest)(HINTERNET, LPCWSTR, DWORD, LPVOID, DWORD, DWORD, DWORD_PTR) = nullptr;
    BOOL(WINAPI* ReceiveResponse)(HINTERNET, LPVOID) = nullptr;
    BOOL(WINAPI* QueryHeaders)(HINTERNET, DWORD, LPCWSTR, LPVOID, LPDWORD, LPDWORD) = nullptr;
    BOOL(WINAPI* ReadData)(HINTERNET, LPVOID, DWORD, LPDWORD) = nullptr;
    BOOL(WINAPI* CloseHandle)(HINTERNET) = nullptr;
    BOOL(WINAPI* CrackUrl)(LPCWSTR, DWORD, DWORD, UrlComponentsW*) = nullptr;
    BOOL(WINAPI* SetTimeouts)(HINTERNET, int, int, int, int) = nullptr;

    bool load() {
        if (mod) return true;
        mod = LoadLibraryExW(L"winhttp.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!mod) return false;
        auto sym = [this](auto& fn, const char* name) {
            fn = reinterpret_cast<std::remove_reference_t<decltype(fn)>>(
                reinterpret_cast<void*>(GetProcAddress(mod, name)));
            return fn != nullptr;
        };
        return sym(Open, "WinHttpOpen") && sym(Connect, "WinHttpConnect") &&
               sym(OpenRequest, "WinHttpOpenRequest") && sym(SendRequest, "WinHttpSendRequest") &&
               sym(ReceiveResponse, "WinHttpReceiveResponse") && sym(QueryHeaders, "WinHttpQueryHeaders") &&
               sym(ReadData, "WinHttpReadData") && sym(CloseHandle, "WinHttpCloseHandle") &&
               sym(CrackUrl, "WinHttpCrackUrl") && sym(SetTimeouts, "WinHttpSetTimeouts");
    }
};

inline WinHttpApi& winhttp() {
    static WinHttpApi api{};
    return api;
}

inline bool is_allowed_host(const std::wstring& host_raw) {
    std::wstring host = host_raw;
    for (auto& ch : host) {
        if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
    }
    return host == L"api.github.com" || host == L"github.com" ||
           host == L"objects.githubusercontent.com" ||
           host == L"release-assets.githubusercontent.com" ||
           host == L"github-releases.githubusercontent.com";
}

inline bool https_get(const std::wstring& url,
                      const wchar_t* extra_headers,
                      const std::function<bool(const uint8_t*, DWORD, uint64_t, uint64_t)>& on_chunk,
                      const std::atomic<bool>& cancel,
                      std::wstring& err) {
    auto& http = winhttp();
    if (!http.load()) {
        err = L"无法加载系统 WinHTTP 组件";
        return false;
    }
    wchar_t host[256]{};
    wchar_t path[2048]{};
    wchar_t extra[512]{};
    UrlComponentsW uc{};
    uc.dwStructSize = sizeof(uc);
    uc.lpszHostName = host;
    uc.dwHostNameLength = 256;
    uc.lpszUrlPath = path;
    uc.dwUrlPathLength = 2048;
    uc.lpszExtraInfo = extra;
    uc.dwExtraInfoLength = 512;
    if (!http.CrackUrl(url.c_str(), static_cast<DWORD>(url.size()), 0, &uc) ||
        uc.nScheme != kSchemeHttps || uc.dwHostNameLength == 0) {
        err = L"更新地址无效（仅允许 HTTPS）";
        return false;
    }
    const std::wstring host_str(host, uc.dwHostNameLength);
    if (!is_allowed_host(host_str)) {
        err = L"拒绝访问不受信任的更新域名";
        return false;
    }
    std::wstring full_path(path, uc.dwUrlPathLength);
    if (uc.dwExtraInfoLength > 0) full_path.append(extra, uc.dwExtraInfoLength);
    if (full_path.empty()) full_path = L"/";

    HINTERNET session = http.Open(L"Lexora-Updater/0.1.0-alpha.2", kAccessTypeAutomaticProxy,
                                  nullptr, nullptr, 0);
    if (!session) {
        session = http.Open(L"Lexora-Updater/0.1.0-alpha.2", kAccessTypeDefaultProxy,
                            nullptr, nullptr, 0);
    }
    if (!session) {
        err = L"无法初始化网络会话";
        return false;
    }
    http.SetTimeouts(session, 10000, 10000, 15000, 30000);

    HINTERNET conn = http.Connect(session, host_str.c_str(), uc.nPort, 0);
    HINTERNET req = nullptr;
    bool ok = false;
    do {
        if (!conn) {
            err = L"无法连接到 GitHub 服务器";
            break;
        }
        req = http.OpenRequest(conn, L"GET", full_path.c_str(), nullptr, nullptr, nullptr, kFlagSecure);
        if (!req) {
            err = L"无法创建 HTTPS 请求";
            break;
        }
        const DWORD hdr_len = extra_headers ? static_cast<DWORD>(wcslen(extra_headers)) : 0;
        if (!http.SendRequest(req, extra_headers, hdr_len, nullptr, 0, 0, 0) ||
            !http.ReceiveResponse(req, nullptr)) {
            err = L"网络请求失败，请检查网络连接或代理设置";
            break;
        }
        DWORD status = 0;
        DWORD status_sz = sizeof(status);
        if (!http.QueryHeaders(req, kQueryStatusCode | kQueryFlagNumber, nullptr, &status, &status_sz, nullptr) ||
            status < 200 || status >= 300) {
            err = L"服务器返回异常状态码 (" + std::to_wstring(status) + L")";
            break;
        }
        uint64_t total = 0;
        wchar_t len_buf[64]{};
        DWORD len_sz = sizeof(len_buf);
        if (http.QueryHeaders(req, kQueryContentLength, nullptr, len_buf, &len_sz, nullptr)) {
            total = _wcstoui64(len_buf, nullptr, 10);
        }
        uint64_t got_total = 0;
        std::vector<uint8_t> buf(32768);
        ok = true;
        for (;;) {
            if (cancel.load()) {
                err = L"已取消";
                ok = false;
                break;
            }
            DWORD got = 0;
            if (!http.ReadData(req, buf.data(), static_cast<DWORD>(buf.size()), &got)) {
                err = L"读取响应数据失败";
                ok = false;
                break;
            }
            if (got == 0) break;
            got_total += got;
            if (!on_chunk(buf.data(), got, got_total, total)) {
                ok = false;
                break;
            }
        }
    } while (false);

    if (req) http.CloseHandle(req);
    if (conn) http.CloseHandle(conn);
    http.CloseHandle(session);
    return ok;
}

// Compute lowercase hex SHA-256 of a local file via Windows CNG (bcrypt.dll).
inline bool sha256_file(const std::wstring& path, std::wstring& out_hex, std::wstring& err) {
    using NTSTATUS = LONG;
    using BCRYPT_ALG_HANDLE = PVOID;
    using BCRYPT_HASH_HANDLE = PVOID;

    static HMODULE mod = LoadLibraryExW(L"bcrypt.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!mod) {
        err = L"无法加载系统加密组件 bcrypt.dll";
        return false;
    }
    using OpenAlgFn = NTSTATUS(WINAPI*)(BCRYPT_ALG_HANDLE*, LPCWSTR, LPCWSTR, ULONG);
    using CloseAlgFn = NTSTATUS(WINAPI*)(BCRYPT_ALG_HANDLE, ULONG);
    using CreateHashFn = NTSTATUS(WINAPI*)(BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE*, PUCHAR, ULONG, PUCHAR, ULONG, ULONG);
    using HashDataFn = NTSTATUS(WINAPI*)(BCRYPT_HASH_HANDLE, PUCHAR, ULONG, ULONG);
    using FinishHashFn = NTSTATUS(WINAPI*)(BCRYPT_HASH_HANDLE, PUCHAR, ULONG, ULONG);
    using DestroyHashFn = NTSTATUS(WINAPI*)(BCRYPT_HASH_HANDLE);

    static const auto pOpen = reinterpret_cast<OpenAlgFn>(reinterpret_cast<void*>(GetProcAddress(mod, "BCryptOpenAlgorithmProvider")));
    static const auto pClose = reinterpret_cast<CloseAlgFn>(reinterpret_cast<void*>(GetProcAddress(mod, "BCryptCloseAlgorithmProvider")));
    static const auto pCreate = reinterpret_cast<CreateHashFn>(reinterpret_cast<void*>(GetProcAddress(mod, "BCryptCreateHash")));
    static const auto pHash = reinterpret_cast<HashDataFn>(reinterpret_cast<void*>(GetProcAddress(mod, "BCryptHashData")));
    static const auto pFinish = reinterpret_cast<FinishHashFn>(reinterpret_cast<void*>(GetProcAddress(mod, "BCryptFinishHash")));
    static const auto pDestroy = reinterpret_cast<DestroyHashFn>(reinterpret_cast<void*>(GetProcAddress(mod, "BCryptDestroyHash")));
    if (!pOpen || !pClose || !pCreate || !pHash || !pFinish || !pDestroy) {
        err = L"系统加密组件缺少 SHA-256 接口";
        return false;
    }

    HANDLE f = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING,
                           FILE_ATTRIBUTE_NORMAL, nullptr);
    if (f == INVALID_HANDLE_VALUE) {
        err = L"无法读取已下载的安装包";
        return false;
    }

    BCRYPT_ALG_HANDLE alg = nullptr;
    BCRYPT_HASH_HANDLE hash = nullptr;
    bool ok = false;
    do {
        if (pOpen(&alg, L"SHA256", nullptr, 0) < 0) break;
        if (pCreate(alg, &hash, nullptr, 0, nullptr, 0, 0) < 0) break;
        std::vector<uint8_t> buf(65536);
        bool read_ok = true;
        for (;;) {
            DWORD got = 0;
            if (!ReadFile(f, buf.data(), static_cast<DWORD>(buf.size()), &got, nullptr)) {
                read_ok = false;
                break;
            }
            if (got == 0) break;
            if (pHash(hash, buf.data(), got, 0) < 0) {
                read_ok = false;
                break;
            }
        }
        if (!read_ok) break;
        uint8_t digest[32]{};
        if (pFinish(hash, digest, sizeof(digest), 0) < 0) break;
        static const wchar_t kHex[] = L"0123456789abcdef";
        out_hex.clear();
        out_hex.reserve(64);
        for (uint8_t b : digest) {
            out_hex.push_back(kHex[(b >> 4) & 0xF]);
            out_hex.push_back(kHex[b & 0xF]);
        }
        ok = true;
    } while (false);

    if (hash) pDestroy(hash);
    if (alg) pClose(alg, 0);
    CloseHandle(f);
    if (!ok && err.empty()) err = L"计算 SHA-256 失败";
    return ok;
}

// Minimal JSON string extractor for GitHub Releases API objects.
inline bool skip_ws(const std::string& s, size_t& i) {
    while (i < s.size() && (s[i] == ' ' || s[i] == '\t' || s[i] == '\r' || s[i] == '\n')) ++i;
    return i < s.size();
}

inline bool read_json_string(const std::string& s, size_t& i, std::string& out) {
    if (!skip_ws(s, i) || s[i] != '"') return false;
    ++i;
    out.clear();
    while (i < s.size()) {
        char c = s[i++];
        if (c == '"') return true;
        if (c == '\\') {
            if (i >= s.size()) return false;
            char esc = s[i++];
            switch (esc) {
                case '"': out.push_back('"'); break;
                case '\\': out.push_back('\\'); break;
                case '/': out.push_back('/'); break;
                case 'b': out.push_back('\b'); break;
                case 'f': out.push_back('\f'); break;
                case 'n': out.push_back('\n'); break;
                case 'r': out.push_back('\r'); break;
                case 't': out.push_back('\t'); break;
                case 'u':
                    if (i + 4 > s.size()) return false;
                    i += 4;
                    break;
                default:
                    out.push_back(esc);
                    break;
            }
        } else {
            out.push_back(c);
        }
    }
    return false;
}

inline bool skip_json_value(const std::string& s, size_t& i);

inline bool skip_json_container(const std::string& s, size_t& i, char open_ch, char close_ch) {
    if (!skip_ws(s, i) || s[i] != open_ch) return false;
    ++i;
    if (!skip_ws(s, i)) return false;
    if (s[i] == close_ch) {
        ++i;
        return true;
    }
    while (i < s.size()) {
        if (open_ch == '{') {
            std::string key;
            if (!read_json_string(s, i, key)) return false;
            if (!skip_ws(s, i) || s[i] != ':') return false;
            ++i;
        }
        if (!skip_json_value(s, i)) return false;
        if (!skip_ws(s, i)) return false;
        if (s[i] == ',') {
            ++i;
            continue;
        }
        if (s[i] == close_ch) {
            ++i;
            return true;
        }
        return false;
    }
    return false;
}

inline bool skip_json_value(const std::string& s, size_t& i) {
    if (!skip_ws(s, i)) return false;
    if (s[i] == '"') {
        std::string dummy;
        return read_json_string(s, i, dummy);
    }
    if (s[i] == '{') return skip_json_container(s, i, '{', '}');
    if (s[i] == '[') return skip_json_container(s, i, '[', ']');
    while (i < s.size() && s[i] != ',' && s[i] != '}' && s[i] != ']' &&
           s[i] != ' ' && s[i] != '\t' && s[i] != '\r' && s[i] != '\n') {
        ++i;
    }
    return true;
}

inline bool read_json_bool(const std::string& s, size_t& i, bool& out) {
    if (!skip_ws(s, i)) return false;
    if (s.compare(i, 4, "true") == 0) {
        i += 4;
        out = true;
        return true;
    }
    if (s.compare(i, 5, "false") == 0) {
        i += 5;
        out = false;
        return true;
    }
    return false;
}

inline bool read_json_u64(const std::string& s, size_t& i, uint64_t& out) {
    if (!skip_ws(s, i) || s[i] < '0' || s[i] > '9') return false;
    uint64_t acc = 0;
    while (i < s.size() && s[i] >= '0' && s[i] <= '9') {
        acc = acc * 10 + static_cast<uint64_t>(s[i++] - '0');
    }
    out = acc;
    return true;
}

inline bool parse_assets_array(const std::string& s, size_t& i, ReleaseInfo& rel) {
    if (!skip_ws(s, i) || s[i] != '[') return false;
    ++i;
    if (!skip_ws(s, i)) return false;
    if (s[i] == ']') {
        ++i;
        return true;
    }
    while (i < s.size()) {
        if (!skip_ws(s, i) || s[i] != '{') return false;
        ++i;
        std::string name;
        std::string url;
        uint64_t size = 0;
        if (!skip_ws(s, i)) return false;
        if (s[i] != '}') {
            while (i < s.size()) {
                std::string key;
                if (!read_json_string(s, i, key)) return false;
                if (!skip_ws(s, i) || s[i] != ':') return false;
                ++i;
                if (key == "name") {
                    if (!read_json_string(s, i, name)) return false;
                } else if (key == "browser_download_url") {
                    if (!read_json_string(s, i, url)) return false;
                } else if (key == "size") {
                    if (!read_json_u64(s, i, size)) {
                        if (!skip_json_value(s, i)) return false;
                    }
                } else {
                    if (!skip_json_value(s, i)) return false;
                }
                if (!skip_ws(s, i)) return false;
                if (s[i] == ',') {
                    ++i;
                    continue;
                }
                if (s[i] == '}') {
                    ++i;
                    break;
                }
                return false;
            }
        } else {
            ++i;
        }
        const std::wstring wname = from_utf8(name);
        const std::wstring wurl = from_utf8(url);
        if (is_safe_asset_filename(wname) && wurl.rfind(L"https://", 0) == 0) {
            rel.asset_name = wname;
            rel.asset_url = wurl;
            rel.asset_size = size;
        } else if (wname == L"SHA256SUMS.txt" && wurl.rfind(L"https://", 0) == 0) {
            rel.checksum_url = wurl;
        }
        if (!skip_ws(s, i)) return false;
        if (s[i] == ',') {
            ++i;
            continue;
        }
        if (s[i] == ']') {
            ++i;
            return true;
        }
        return false;
    }
    return false;
}

inline bool parse_releases_json(const std::string& json, std::vector<ReleaseInfo>& out) {
    out.clear();
    size_t i = 0;
    if (!skip_ws(json, i) || json[i] != '[') return false;
    ++i;
    if (!skip_ws(json, i)) return false;
    if (json[i] == ']') return true;
    while (i < json.size()) {
        if (!skip_ws(json, i) || json[i] != '{') return false;
        ++i;
        bool draft = false;
        ReleaseInfo rel{};
        if (!skip_ws(json, i)) return false;
        if (json[i] != '}') {
            while (i < json.size()) {
                std::string key;
                if (!read_json_string(json, i, key)) return false;
                if (!skip_ws(json, i) || json[i] != ':') return false;
                ++i;
                if (key == "draft") {
                    if (!read_json_bool(json, i, draft)) return false;
                } else if (key == "tag_name") {
                    std::string tag;
                    if (!read_json_string(json, i, tag)) return false;
                    rel.tag = from_utf8(tag);
                } else if (key == "assets") {
                    if (!parse_assets_array(json, i, rel)) return false;
                } else {
                    if (!skip_json_value(json, i)) return false;
                }
                if (!skip_ws(json, i)) return false;
                if (json[i] == ',') {
                    ++i;
                    continue;
                }
                if (json[i] == '}') {
                    ++i;
                    break;
                }
                return false;
            }
        } else {
            ++i;
        }
        if (!draft && !rel.tag.empty() && !rel.asset_name.empty() &&
            !rel.asset_url.empty() && !rel.checksum_url.empty()) {
            out.push_back(std::move(rel));
        }
        if (!skip_ws(json, i)) return false;
        if (json[i] == ',') {
            ++i;
            continue;
        }
        if (json[i] == ']') return true;
        return false;
    }
    return false;
}

inline bool extract_expected_sha256(const std::string& sums_text, const std::wstring& asset_name,
                                    std::wstring& out_hex) {
    const std::string target = to_utf8(asset_name);
    if (target.empty()) return false;
    size_t pos = 0;
    while (pos < sums_text.size()) {
        size_t end = sums_text.find('\n', pos);
        if (end == std::string::npos) end = sums_text.size();
        std::string line = sums_text.substr(pos, end - pos);
        pos = end + 1;
        while (!line.empty() && (line.back() == '\r' || line.back() == ' ' || line.back() == '\t')) {
            line.pop_back();
        }
        if (line.size() < 66) continue;
        bool hex_ok = true;
        for (size_t k = 0; k < 64; ++k) {
            const char c = line[k];
            const bool is_hex = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
            if (!is_hex) {
                hex_ok = false;
                break;
            }
        }
        if (!hex_ok || (line[64] != ' ' && line[64] != '\t')) continue;
        size_t name_start = 64;
        while (name_start < line.size() && (line[name_start] == ' ' || line[name_start] == '\t' || line[name_start] == '*')) {
            ++name_start;
        }
        std::string fname = line.substr(name_start);
        if (fname.rfind("./", 0) == 0) fname.erase(0, 2);
        if (fname == target) {
            out_hex.clear();
            out_hex.reserve(64);
            for (size_t k = 0; k < 64; ++k) {
                char c = line[k];
                if (c >= 'A' && c <= 'F') c = static_cast<char>(c - 'A' + 'a');
                out_hex.push_back(static_cast<wchar_t>(c));
            }
            return true;
        }
    }
    return false;
}

}  // namespace detail

inline CheckResult check_latest(const std::wstring& current_version, const std::atomic<bool>& cancel) {
    CheckResult res{};
    const std::wstring url = std::wstring(L"https://api.github.com/repos/") + kRepoOwner + L"/" +
                             kRepoName + L"/releases?per_page=10";
    std::string body;
    std::wstring err;
    const bool ok = detail::https_get(
        url, L"Accept: application/vnd.github+json\r\n",
        [&](const uint8_t* data, DWORD len, uint64_t total_got, uint64_t) -> bool {
            if (total_got > 1024 * 1024) {
                err = L"发布列表响应过大";
                return false;
            }
            body.append(reinterpret_cast<const char*>(data), len);
            return true;
        },
        cancel, err);
    if (!ok) {
        res.message = err.empty() ? L"检查更新失败" : err;
        return res;
    }
    std::vector<ReleaseInfo> releases;
    if (!detail::parse_releases_json(body, releases)) {
        res.message = L"解析 GitHub Release 信息失败";
        return res;
    }
    if (releases.empty()) {
        res.ok = true;
        res.has_update = false;
        res.message = L"暂未找到可用的 Windows 安装包发布版";
        return res;
    }
    size_t best_idx = 0;
    for (size_t i = 1; i < releases.size(); ++i) {
        if (compare_semver(releases[i].tag, releases[best_idx].tag) > 0) {
            best_idx = i;
        }
    }
    res.ok = true;
    res.latest = std::move(releases[best_idx]);
    if (compare_semver(res.latest.tag, current_version) > 0) {
        res.has_update = true;
        res.message = L"发现新版本 " + res.latest.tag + L"（含 SHA-256 校验文件，可点击下载安装）";
    } else {
        res.has_update = false;
        res.message = L"当前已是最新版本（" + res.latest.tag + L"）";
    }
    return res;
}

inline DownloadResult download_and_verify(
    const ReleaseInfo& rel,
    const std::function<void(uint64_t, uint64_t)>& on_progress,
    const std::atomic<bool>& cancel) {
    DownloadResult res{};
    if (!is_safe_asset_filename(rel.asset_name) || rel.asset_url.empty() || rel.checksum_url.empty()) {
        res.message = L"发布包元数据不完整，已中止下载";
        return res;
    }

    // Step 1: Fetch SHA256SUMS.txt over HTTPS first (fail-closed if missing).
    std::string sums_body;
    std::wstring err;
    if (!detail::https_get(
            rel.checksum_url, nullptr,
            [&](const uint8_t* data, DWORD len, uint64_t total_got, uint64_t) -> bool {
                if (total_got > 128 * 1024) {
                    err = L"校验文件过大";
                    return false;
                }
                sums_body.append(reinterpret_cast<const char*>(data), len);
                return true;
            },
            cancel, err)) {
        res.message = L"下载 SHA256SUMS.txt 失败：" + err;
        return res;
    }
    std::wstring expected_sha;
    if (!detail::extract_expected_sha256(sums_body, rel.asset_name, expected_sha)) {
        res.message = L"SHA256SUMS.txt 中未找到该安装包条目，已中止";
        return res;
    }

    // Step 2: Download installer to %TEMP%\Lexora-Update\<asset_name>.
    wchar_t temp_dir[MAX_PATH]{};
    const DWORD tlen = GetTempPathW(MAX_PATH, temp_dir);
    if (tlen == 0 || tlen >= MAX_PATH - 40) {
        res.message = L"无法定位系统临时目录";
        return res;
    }
    std::wstring update_dir = std::wstring(temp_dir, tlen) + L"Lexora-Update";
    if (!CreateDirectoryW(update_dir.c_str(), nullptr) && GetLastError() != ERROR_ALREADY_EXISTS) {
        res.message = L"无法创建更新缓存目录";
        return res;
    }
    const std::wstring dest_path = update_dir + L"\\" + rel.asset_name;
    const std::wstring part_path = dest_path + L".part";
    HANDLE f = CreateFileW(part_path.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS,
                           FILE_ATTRIBUTE_NORMAL, nullptr);
    if (f == INVALID_HANDLE_VALUE) {
        res.message = L"无法写入临时安装文件";
        return res;
    }

    const uint64_t expected_size = rel.asset_size;
    const bool dl_ok = detail::https_get(
        rel.asset_url, nullptr,
        [&](const uint8_t* data, DWORD len, uint64_t got_total, uint64_t content_len) -> bool {
            if (got_total > 256ULL * 1024ULL * 1024ULL) {
                err = L"安装包体积超出限制";
                return false;
            }
            DWORD written = 0;
            if (!WriteFile(f, data, len, &written, nullptr) || written != len) {
                err = L"写入本地磁盘失败";
                return false;
            }
            if (on_progress) on_progress(got_total, content_len > 0 ? content_len : expected_size);
            return true;
        },
        cancel, err);
    CloseHandle(f);
    if (!dl_ok) {
        DeleteFileW(part_path.c_str());
        res.message = L"下载安装包失败：" + err;
        return res;
    }

    // Step 3: Verify SHA-256 against SHA256SUMS.txt before moving into place.
    std::wstring actual_sha;
    if (!detail::sha256_file(part_path, actual_sha, err)) {
        DeleteFileW(part_path.c_str());
        res.message = err;
        return res;
    }
    if (actual_sha != expected_sha) {
        DeleteFileW(part_path.c_str());
        res.message = L"SHA-256 校验不匹配，已删除文件并中止安装";
        return res;
    }
    if (!MoveFileExW(part_path.c_str(), dest_path.c_str(), MOVEFILE_REPLACE_EXISTING)) {
        DeleteFileW(part_path.c_str());
        res.message = L"无法完成安装包落盘";
        return res;
    }

    res.ok = true;
    res.local_path = dest_path;
    res.sha256 = actual_sha;
    res.message = L"SHA-256 校验通过，正在启动 " + rel.tag + L" 安装程序…";
    return res;
}

inline bool launch_installer(HWND owner, const std::wstring& exe_path) {
    using ShellExecuteWFn = HINSTANCE(WINAPI*)(HWND, LPCWSTR, LPCWSTR, LPCWSTR, LPCWSTR, INT);
    static const auto fn = []() -> ShellExecuteWFn {
        if (auto mod = LoadLibraryExW(L"shell32.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
            return reinterpret_cast<ShellExecuteWFn>(
                reinterpret_cast<void*>(GetProcAddress(mod, "ShellExecuteW")));
        }
        return nullptr;
    }();
    if (!fn) return false;
    const auto ret = reinterpret_cast<INT_PTR>(
        fn(owner, L"open", exe_path.c_str(), nullptr, nullptr, SW_SHOWNORMAL));
    return ret > 32;
}

}  // namespace lexora_updater
