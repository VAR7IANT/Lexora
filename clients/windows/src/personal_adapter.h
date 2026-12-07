#pragma once

// In-app management for verified Lexora PersonalAdapter (LXMD v1 model_type=6) artifacts
// and local DPAPI-learned habit export (JSONL) for self-hosted 1C2G VPS training.
//
// Zero network access: validates LXMD header, section bounds, base_model_sha256 binding,
// and SHA-256 via Windows CNG (bcrypt.dll) before atomically installing into
// %LOCALAPPDATA%\Lexora\models\personal-adapter.lxmd and bumping HKCU AdapterGen.

#include "common.h"
#include "learning_log.h"
#include "updater.h"

#include <commdlg.h>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace lexora_adapter {

inline constexpr wchar_t kAdapterGenSetting[] = L"AdapterGen";
inline constexpr uint32_t kLxmdVersion = 1;
inline constexpr uint32_t kModelTypePersonalAdapter = 6;
inline constexpr uint32_t kSecMetadataJson = 6;
inline constexpr uint64_t kMaxAdapterBytes = 16ULL * 1024ULL * 1024ULL;  // 16 MiB safety cap

struct AdapterStatus {
    bool installed = false;
    std::wstring version;
    std::wstring sha256;
    std::wstring base_sha256;
    uint64_t bytes = 0;
    std::wstring summary;
};

struct OperationResult {
    bool ok = false;
    std::wstring message;
};

namespace detail {

inline bool read_u32_le(const std::vector<uint8_t>& buf, size_t off, uint32_t& out) {
    if (off + 4 > buf.size()) return false;
    out = static_cast<uint32_t>(buf[off]) | (static_cast<uint32_t>(buf[off + 1]) << 8) |
          (static_cast<uint32_t>(buf[off + 2]) << 16) | (static_cast<uint32_t>(buf[off + 3]) << 24);
    return true;
}

inline bool read_u64_le(const std::vector<uint8_t>& buf, size_t off, uint64_t& out) {
    if (off + 8 > buf.size()) return false;
    uint64_t v = 0;
    for (size_t i = 0; i < 8; ++i) {
        v |= static_cast<uint64_t>(buf[off + i]) << (i * 8);
    }
    out = v;
    return true;
}

inline std::wstring lower_hex_64(const std::string& raw) {
    std::wstring out;
    out.reserve(64);
    for (char ch : raw) {
        if ((ch >= '0' && ch <= '9') || (ch >= 'a' && ch <= 'f')) {
            out.push_back(static_cast<wchar_t>(ch));
        } else if (ch >= 'A' && ch <= 'F') {
            out.push_back(static_cast<wchar_t>(ch - 'A' + 'a'));
        } else if (!out.empty()) {
            break;
        }
        if (out.size() == 64) break;
    }
    return out.size() == 64 ? out : std::wstring{};
}

// Extracts a flat JSON string field value (e.g. `"base_model_sha256":"..."`).
inline bool extract_json_string(const std::string& json, const char* key, std::string& out) {
    const std::string needle = std::string("\"") + key + "\"";
    size_t pos = json.find(needle);
    if (pos == std::string::npos) return false;
    pos += needle.size();
    while (pos < json.size() && (json[pos] == ' ' || json[pos] == '\t' || json[pos] == '\r' || json[pos] == '\n')) {
        ++pos;
    }
    if (pos >= json.size() || json[pos] != ':') return false;
    ++pos;
    while (pos < json.size() && (json[pos] == ' ' || json[pos] == '\t' || json[pos] == '\r' || json[pos] == '\n')) {
        ++pos;
    }
    if (pos >= json.size() || json[pos] != '"') return false;
    ++pos;
    out.clear();
    while (pos < json.size()) {
        const char c = json[pos++];
        if (c == '\\') {
            if (pos >= json.size()) return false;
            const char esc = json[pos++];
            switch (esc) {
                case '"': out.push_back('"'); break;
                case '\\': out.push_back('\\'); break;
                case '/': out.push_back('/'); break;
                case 'n': out.push_back('\n'); break;
                case 'r': out.push_back('\r'); break;
                case 't': out.push_back('\t'); break;
                default: out.push_back(esc); break;
            }
        } else if (c == '"') {
            return true;
        } else {
            out.push_back(c);
        }
    }
    return false;
}

inline std::wstring user_models_dir() {
    wchar_t buf[MAX_PATH]{};
    const DWORD n = GetEnvironmentVariableW(L"LOCALAPPDATA", buf, MAX_PATH);
    if (n == 0 || n >= MAX_PATH) return {};
    return std::wstring(buf, n) + L"\\Lexora\\models";
}

inline bool ensure_dir(const std::wstring& dir) {
    if (dir.empty()) return false;
    size_t pos = 0;
    while (pos < dir.size()) {
        const size_t slash = dir.find(L'\\', pos);
        const std::wstring sub = (slash == std::wstring::npos) ? dir : dir.substr(0, slash);
        if (!sub.empty() && sub.back() != L':') {
            if (!CreateDirectoryW(sub.c_str(), nullptr)) {
                const DWORD err = GetLastError();
                if (err != ERROR_ALREADY_EXISTS) return false;
            }
        }
        if (slash == std::wstring::npos) break;
        pos = slash + 1;
    }
    return true;
}

inline bool read_file_bounded(const std::wstring& path, uint64_t max_bytes, std::vector<uint8_t>& out) {
    HANDLE fh = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                            nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (fh == INVALID_HANDLE_VALUE) return false;
    LARGE_INTEGER sz{};
    if (!GetFileSizeEx(fh, &sz) || sz.QuadPart <= 0 || static_cast<uint64_t>(sz.QuadPart) > max_bytes) {
        CloseHandle(fh);
        return false;
    }
    out.resize(static_cast<size_t>(sz.QuadPart));
    size_t total = 0;
    while (total < out.size()) {
        DWORD got = 0;
        const DWORD chunk = static_cast<DWORD>((std::min<size_t>)(out.size() - total, 65536));
        if (!ReadFile(fh, out.data() + total, chunk, &got, nullptr) || got == 0) {
            CloseHandle(fh);
            out.clear();
            return false;
        }
        total += got;
    }
    CloseHandle(fh);
    return true;
}

inline bool write_file_atomic(const std::wstring& path, const void* data, size_t len) {
    const std::wstring tmp = path + L".tmp";
    HANDLE fh = CreateFileW(tmp.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (fh == INVALID_HANDLE_VALUE) return false;
    const auto* ptr = static_cast<const uint8_t*>(data);
    size_t written_total = 0;
    while (written_total < len) {
        DWORD wrote = 0;
        const DWORD chunk = static_cast<DWORD>((std::min<size_t>)(len - written_total, 65536));
        if (!WriteFile(fh, ptr + written_total, chunk, &wrote, nullptr) || wrote != chunk) {
            CloseHandle(fh);
            DeleteFileW(tmp.c_str());
            return false;
        }
        written_total += wrote;
    }
    FlushFileBuffers(fh);
    CloseHandle(fh);
    if (!MoveFileExW(tmp.c_str(), path.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
        DeleteFileW(tmp.c_str());
        return false;
    }
    return true;
}

// Reads the installed base model SHA-256 next to LexoraSettings.exe (if present).
inline std::wstring read_installed_base_sha256() {
    const std::wstring exe = module_path(nullptr);
    const size_t slash = exe.find_last_of(L"\\/");
    if (slash == std::wstring::npos) return {};
    const std::wstring sha_path = exe.substr(0, slash + 1) + L"models\\lexora-context-lm.sha256";
    std::vector<uint8_t> raw;
    if (!read_file_bounded(sha_path, 256, raw)) return {};
    return lower_hex_64(std::string(reinterpret_cast<const char*>(raw.data()), raw.size()));
}

inline bool bump_adapter_generation() {
    const DWORD next = read_setting(kAdapterGenSetting) + 1U;
    HKEY key = nullptr;
    if (RegCreateKeyExW(HKEY_CURRENT_USER, kSettingsKey, 0, nullptr, 0, KEY_SET_VALUE, nullptr, &key, nullptr) !=
        ERROR_SUCCESS) {
        return false;
    }
    const LONG rc = RegSetValueExW(key, kAdapterGenSetting, 0, REG_DWORD, reinterpret_cast<const BYTE*>(&next),
                                   sizeof(next));
    RegCloseKey(key);
    return rc == ERROR_SUCCESS;
}

inline bool parse_adapter_header_and_meta(const std::vector<uint8_t>& buf, std::wstring& out_version,
                                          std::wstring& out_base_sha, std::wstring& err) {
    if (buf.size() < 32 || std::memcmp(buf.data(), "LXMD", 4) != 0) {
        err = L"文件不是有效的 LXMD v1 模型格式";
        return false;
    }
    uint32_t version = 0, model_type = 0, vocab = 0, hidden = 0, layers = 0, bottleneck = 0;
    if (!read_u32_le(buf, 4, version) || !read_u32_le(buf, 8, model_type) || !read_u32_le(buf, 16, vocab) ||
        !read_u32_le(buf, 20, hidden) || !read_u32_le(buf, 24, layers) || !read_u32_le(buf, 28, bottleneck)) {
        err = L"模型文件头已损坏";
        return false;
    }
    if (version != kLxmdVersion || model_type != kModelTypePersonalAdapter) {
        err = L"所选文件不是 PersonalAdapter 个人习惯模型（需要 model_type = 6）";
        return false;
    }
    if (vocab < 4 || vocab > 65536 || hidden == 0 || hidden > 4096 || bottleneck == 0 || bottleneck > 256) {
        err = L"个人模型维度超出安全范围，已拒绝加载";
        return false;
    }

    size_t pos = 32;
    size_t sections = 0;
    std::string meta_json;
    while (pos < buf.size()) {
        if (++sections > 1024 || pos + 12 > buf.size()) {
            err = L"个人模型段结构已损坏";
            return false;
        }
        uint32_t sec_id = 0;
        uint64_t sec_len = 0;
        if (!read_u32_le(buf, pos, sec_id) || !read_u64_le(buf, pos + 4, sec_len)) {
            err = L"个人模型段长度无效";
            return false;
        }
        pos += 12;
        if (sec_len > buf.size() - pos) {
            err = L"个人模型文件已截断";
            return false;
        }
        if (sec_id == kSecMetadataJson) {
            meta_json.assign(reinterpret_cast<const char*>(buf.data() + pos), static_cast<size_t>(sec_len));
        }
        pos += static_cast<size_t>(sec_len);
    }

    if (meta_json.empty()) {
        err = L"个人模型缺少元数据段（base_model_sha256）";
        return false;
    }
    std::string base_sha_raw;
    if (!extract_json_string(meta_json, "base_model_sha256", base_sha_raw)) {
        err = L"个人模型缺少 base_model_sha256 基座绑定字段";
        return false;
    }
    out_base_sha = lower_hex_64(base_sha_raw);
    if (out_base_sha.size() != 64) {
        err = L"个人模型 base_model_sha256 格式无效";
        return false;
    }
    std::string ver_raw;
    if (extract_json_string(meta_json, "version", ver_raw) && !ver_raw.empty()) {
        out_version = from_utf8(ver_raw);
    } else {
        out_version = L"custom";
    }
    return true;
}

inline std::string json_escape(const std::string& s) {
    std::string out;
    out.reserve(s.size() + 8);
    for (unsigned char c : s) {
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (c < 0x20) {
                    char buf[8]{};
                    std::snprintf(buf, sizeof(buf), "\\u%04x", static_cast<unsigned>(c));
                    out += buf;
                } else {
                    out.push_back(static_cast<char>(c));
                }
                break;
        }
    }
    return out;
}

}  // namespace detail

// Loads the currently installed personal adapter status from %LOCALAPPDATA%\Lexora\models\.
inline AdapterStatus load_status() {
    AdapterStatus st{};
    const std::wstring dir = detail::user_models_dir();
    if (dir.empty()) {
        st.summary = L"未导入（当前运行纯通用基座模型）";
        return st;
    }
    const std::wstring model_path = dir + L"\\personal-adapter.lxmd";
    const std::wstring sha_path = dir + L"\\personal-adapter.sha256";

    std::vector<uint8_t> sha_raw;
    std::vector<uint8_t> model_buf;
    if (!detail::read_file_bounded(sha_path, 256, sha_raw) ||
        !detail::read_file_bounded(model_path, kMaxAdapterBytes, model_buf)) {
        st.summary = L"未导入（当前运行纯通用基座模型）· 支持导入自托管 VPS 训练的 .lxmd 增量模型";
        return st;
    }
    const std::wstring expected_sha =
        detail::lower_hex_64(std::string(reinterpret_cast<const char*>(sha_raw.data()), sha_raw.size()));
    std::wstring actual_sha, hash_err, ver, base_sha, parse_err;
    if (expected_sha.size() != 64 || !lexora_updater::detail::sha256_file(model_path, actual_sha, hash_err) ||
        actual_sha != expected_sha || !detail::parse_adapter_header_and_meta(model_buf, ver, base_sha, parse_err)) {
        st.summary = L"已发现个人模型文件但校验未通过（已自动回退纯基座模型），请重新导入";
        return st;
    }

    st.installed = true;
    st.version = ver;
    st.sha256 = actual_sha;
    st.base_sha256 = base_sha;
    st.bytes = model_buf.size();

    wchar_t kb_buf[32]{};
    std::swprintf(kb_buf, sizeof(kb_buf) / sizeof(kb_buf[0]), L"%.1f KiB", static_cast<double>(st.bytes) / 1024.0);
    st.summary = L"已启用 · 版本 " + st.version + L" · " + kb_buf + L" · SHA " + st.sha256.substr(0, 12) +
                 L" · 自动热生效";
    return st;
}

// Validates a selected .lxmd file (LXMD v1 PersonalAdapter + base SHA binding + SHA-256)
// and atomically installs it into %LOCALAPPDATA%\Lexora\models\, triggering TSF hot reload.
inline OperationResult import_adapter_file(const std::wstring& src_path) {
    OperationResult res{};
    std::vector<uint8_t> buf;
    if (!detail::read_file_bounded(src_path, kMaxAdapterBytes, buf)) {
        res.message = L"无法读取所选文件，或文件超过 16 MiB 上限。";
        return res;
    }
    std::wstring version, base_sha, parse_err;
    if (!detail::parse_adapter_header_and_meta(buf, version, base_sha, parse_err)) {
        res.message = L"导入失败：" + parse_err;
        return res;
    }

    // If Lexora's bundled base model SHA-256 is present, strictly enforce matching base_model_sha256.
    const std::wstring installed_base_sha = detail::read_installed_base_sha256();
    if (installed_base_sha.size() == 64 && installed_base_sha != base_sha) {
        res.message = L"导入已拒绝：该个人模型绑定的基座 SHA-256（" + base_sha.substr(0, 12) +
                      L"…）与本机当前基座（" + installed_base_sha.substr(0, 12) + L"…）不一致。";
        return res;
    }

    std::wstring actual_sha, hash_err;
    if (!lexora_updater::detail::sha256_file(src_path, actual_sha, hash_err) || actual_sha.size() != 64) {
        res.message = L"计算 SHA-256 失败：" + hash_err;
        return res;
    }

    const std::wstring dir = detail::user_models_dir();
    if (!detail::ensure_dir(dir)) {
        res.message = L"无法创建本机模型目录：" + dir;
        return res;
    }
    const std::wstring dst_model = dir + L"\\personal-adapter.lxmd";
    const std::wstring dst_sha = dir + L"\\personal-adapter.sha256";
    const std::string sha_utf8 = to_utf8(actual_sha);
    if (!detail::write_file_atomic(dst_model, buf.data(), buf.size()) ||
        !detail::write_file_atomic(dst_sha, sha_utf8.data(), sha_utf8.size())) {
        res.message = L"写入本机模型目录失败，请检查磁盘空间或权限。";
        return res;
    }

    detail::bump_adapter_generation();
    wchar_t kb_buf[32]{};
    std::swprintf(kb_buf, sizeof(kb_buf) / sizeof(kb_buf[0]), L"%.1f KiB", static_cast<double>(buf.size()) / 1024.0);
    res.ok = true;
    res.message = L"已导入个人习惯模型（" + version + L"，" + kb_buf +
                  L"），正在运行的应用会在下一次切换或按键时自动热加载。";
    return res;
}

// Removes the installed personal adapter and triggers immediate hot fallback to pure base model.
inline OperationResult remove_adapter() {
    OperationResult res{};
    const std::wstring dir = detail::user_models_dir();
    if (!dir.empty()) {
        DeleteFileW((dir + L"\\personal-adapter.lxmd").c_str());
        DeleteFileW((dir + L"\\personal-adapter.sha256").c_str());
        DeleteFileW((dir + L"\\personal-adapter.sig.json").c_str());
    }
    detail::bump_adapter_generation();
    res.ok = true;
    res.message = L"已移除个人习惯模型，输入法已自动回退到纯通用基座模型。";
    return res;
}

// Exports local DPAPI-decrypted learned entries as clean JSONL ready for lexora-personal-trainer ingest.
inline OperationResult export_habits_jsonl(const std::wstring& dst_path, const lexora_learning::Summary& summary) {
    OperationResult res{};
    if (!summary.storage_available) {
        res.message = L"本机学习记录暂不可读，未能导出。";
        return res;
    }
    if (summary.entries.empty()) {
        res.message = L"本机暂无已学词条可导出。";
        return res;
    }

    std::string out;
    out.reserve(summary.entries.size() * 160);
    size_t lines = 0;
    for (const auto& e : summary.entries) {
        const std::string word = to_utf8(e.word);
        const std::string code = to_utf8(e.code);
        if (word.empty() || code.empty()) continue;
        const uint64_t ts_sec = e.last_seen_ms / 1000ULL;
        const uint32_t reps = e.count == 0 ? 1U : (e.count > 10U ? 10U : e.count);
        for (uint32_t i = 0; i < reps; ++i) {
            const bool is_corr = i < e.corrections;
            out += "{\"prefix\":\"\",\"committed\":\"";
            out += detail::json_escape(word);
            out += "\",\"code\":\"";
            out += detail::json_escape(code);
            out += "\",\"prev_word\":null,\"domain\":\"local\",\"was_correction\":";
            out += is_corr ? "true" : "false";
            out += ",\"timestamp_sec\":";
            out += std::to_string(ts_sec);
            out += "}\n";
            ++lines;
        }
    }
    if (lines == 0) {
        res.message = L"没有可导出的有效习惯词条。";
        return res;
    }
    if (!detail::write_file_atomic(dst_path, out.data(), out.size())) {
        res.message = L"写入导出文件失败，请检查目标路径权限。";
        return res;
    }
    res.ok = true;
    res.message = L"已导出 " + std::to_wstring(summary.entries.size()) + L" 个已学词条（" + std::to_wstring(lines) +
                  L" 条训练事件），可直接放入 VPS inbox 目录训练。";
    return res;
}

// Opens a standard Win32 file-open dialog via dynamically loaded comdlg32.dll.
inline bool pick_adapter_open_path(HWND owner, std::wstring& out_path) {
    static HMODULE mod = LoadLibraryExW(L"comdlg32.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!mod) return false;
    using GetOpenFn = BOOL(WINAPI*)(LPOPENFILENAMEW);
    static const auto pGetOpen =
        reinterpret_cast<GetOpenFn>(reinterpret_cast<void*>(GetProcAddress(mod, "GetOpenFileNameW")));
    if (!pGetOpen) return false;

    wchar_t file_buf[4096]{};
    OPENFILENAMEW ofn{};
    ofn.lStructSize = sizeof(ofn);
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = L"Lexora 个人习惯模型 (*.lxmd)\0*.lxmd\0所有文件 (*.*)\0*.*\0";
    ofn.lpstrFile = file_buf;
    ofn.nMaxFile = static_cast<DWORD>(sizeof(file_buf) / sizeof(file_buf[0]));
    ofn.lpstrTitle = L"选择要导入的 Lexora 个人习惯模型 (.lxmd)";
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR;
    if (!pGetOpen(&ofn)) return false;
    out_path = file_buf;
    return !out_path.empty();
}

// Opens a standard Win32 file-save dialog via dynamically loaded comdlg32.dll.
inline bool pick_habits_save_path(HWND owner, std::wstring& out_path) {
    static HMODULE mod = LoadLibraryExW(L"comdlg32.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!mod) return false;
    using GetSaveFn = BOOL(WINAPI*)(LPOPENFILENAMEW);
    static const auto pGetSave =
        reinterpret_cast<GetSaveFn>(reinterpret_cast<void*>(GetProcAddress(mod, "GetSaveFileNameW")));
    if (!pGetSave) return false;

    wchar_t file_buf[4096] = L"lexora-habits.jsonl";
    OPENFILENAMEW ofn{};
    ofn.lStructSize = sizeof(ofn);
    ofn.hwndOwner = owner;
    ofn.lpstrFilter = L"JSONL 习惯文件 (*.jsonl)\0*.jsonl\0所有文件 (*.*)\0*.*\0";
    ofn.lpstrDefExt = L"jsonl";
    ofn.lpstrFile = file_buf;
    ofn.nMaxFile = static_cast<DWORD>(sizeof(file_buf) / sizeof(file_buf[0]));
    ofn.lpstrTitle = L"导出本机已学词条（供自托管 VPS 训练）";
    ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if (!pGetSave(&ofn)) return false;
    out_path = file_buf;
    return !out_path.empty();
}

}  // namespace lexora_adapter
