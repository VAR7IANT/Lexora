#pragma once

#include "common.h"

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <iterator>
#include <utility>
#include <string>
#include <string_view>
#include <optional>
#include <vector>

namespace lexora_learning {

constexpr uint32_t kMagic = 0x474C584Cu;  // "LXLG"
constexpr uint32_t kLegacyVersion = 1;
constexpr uint32_t kVersion = 2;
constexpr size_t kLegacyMaxEntries = 2048;
constexpr size_t kMaxEntries = 4096;
constexpr size_t kMaxCjkChars = 16;
constexpr size_t kMaxEnglishChars = 24;
constexpr size_t kMaxFieldBytes = 64;
constexpr size_t kMaxBlobBytes = 1024 * 1024;

enum class Mastery : int {
    Beginner = 0,     // 1 time: 初识
    Familiar = 1,     // 2-4 times: 熟悉
    Frequent = 2,     // 5-9 times: 常用
    Mastered = 3,     // 10+ times: 精通
};

struct Entry {
    std::wstring code;
    std::wstring word;
    uint32_t count = 0;
    uint64_t first_seen_ms = 0;
    uint64_t last_seen_ms = 0;
    uint32_t corrections = 0;
};

struct StoreRevision {
    DWORD volume = 0;
    uint64_t file_index = 0;
    uint64_t last_write = 0;
    uint64_t size = 0;
    bool exists = false;

    bool operator==(const StoreRevision& rhs) const {
        return exists == rhs.exists && volume == rhs.volume && file_index == rhs.file_index &&
               last_write == rhs.last_write && size == rhs.size;
    }
    bool operator!=(const StoreRevision& rhs) const { return !(*this == rhs); }
};

// Process-local receipt for one acknowledged delta. Never restore a whole snapshot on undo.
struct UndoReceipt {
    Entry applied;
    std::optional<Entry> before;
    std::optional<DWORD> generation;
    uint32_t count_delta = 0;
    uint32_t correction_delta = 0;
    bool active = false;
};

struct RecordResult {
    Entry entry;
    StoreRevision previous;
    std::optional<StoreRevision> revision;
    bool evicted = false;
    UndoReceipt undo;
};

enum class SnapshotResult { Unchanged, Changed, Unavailable, Corrupt };

struct Summary {
    std::vector<Entry> entries;  // sorted by last_seen_ms desc
    uint64_t total_commits = 0;
    uint32_t tier_counts[4]{0, 0, 0, 0};
    int avg_mastery_percent = 0;
    std::optional<StoreRevision> revision;
    bool storage_available = false;  // A missing file is a valid empty store.
};

inline Mastery mastery_of(uint32_t count) {
    if (count >= 10) return Mastery::Mastered;
    if (count >= 5) return Mastery::Frequent;
    if (count >= 2) return Mastery::Familiar;
    return Mastery::Beginner;
}

inline const wchar_t* mastery_label(Mastery level) {
    switch (level) {
        case Mastery::Mastered: return L"精通";
        case Mastery::Frequent: return L"常用";
        case Mastery::Familiar: return L"熟悉";
        case Mastery::Beginner:
        default: return L"初识";
    }
}

inline int mastery_percent(uint32_t count) {
    if (count == 0) return 0;
    if (count == 1) return 20;
    if (count == 2) return 38;
    if (count == 3) return 52;
    if (count == 4) return 64;
    if (count < 10) return 72 + static_cast<int>((count - 5) * 5);
    return 100;
}

inline bool is_learnable_cjk(const std::wstring& text) {
    if (text.empty() || text.size() > kMaxCjkChars) return false;
    for (wchar_t ch : text) {
        if (ch < 0x4E00 || ch > 0x9FFF) return false;
    }
    return true;
}

inline bool is_learnable_english(const std::wstring& text) {
    if (text.size() < 3 || text.size() > kMaxEnglishChars) return false;
    for (wchar_t ch : text) {
        if (ch < L'a' || ch > L'z') return false;
    }
    // Match Rust shape validation, including custom words absent from the lexicon.
    // Scope, edit confirmation and word boundaries are enforced by the TSF host.
    return true;
}

inline bool is_learnable_word(const std::wstring& text) {
    return is_learnable_cjk(text) || is_learnable_english(text);
}

inline std::wstring normalize_word(const std::wstring& text) {
    if (!is_learnable_english(text)) return text;
    std::wstring out = text;
    for (wchar_t& ch : out) {
        if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
    }
    return out;
}

inline std::wstring compact_code(const std::wstring& raw) {
    std::wstring out;
    out.reserve(raw.size());
    for (wchar_t ch : raw) {
        if (ch >= L'a' && ch <= L'z') out.push_back(ch);
        else if (ch >= L'A' && ch <= L'Z') out.push_back(static_cast<wchar_t>(ch - L'A' + L'a'));
    }
    return out;
}

inline uint64_t now_epoch_ms() {
    FILETIME ft{};
    GetSystemTimeAsFileTime(&ft);
    ULARGE_INTEGER ui{};
    ui.LowPart = ft.dwLowDateTime;
    ui.HighPart = ft.dwHighDateTime;
    constexpr uint64_t kEpochDiff100ns = 116444736000000000ULL;
    if (ui.QuadPart < kEpochDiff100ns) return 0;
    return (ui.QuadPart - kEpochDiff100ns) / 10000ULL;
}

inline std::wstring format_time_ago(uint64_t seen_ms, uint64_t now_ms) {
    if (seen_ms == 0) return L"";
    if (now_ms >= seen_ms) {
        const uint64_t diff_sec = (now_ms - seen_ms) / 1000ULL;
        if (diff_sec < 60) return L"刚刚";
        if (diff_sec < 3600) return std::to_wstring(diff_sec / 60ULL) + L" 分钟前";
        if (diff_sec < 86400) return std::to_wstring(diff_sec / 3600ULL) + L" 小时前";
    }
    constexpr uint64_t kEpochDiff100ns = 116444736000000000ULL;
    ULARGE_INTEGER ui{};
    ui.QuadPart = seen_ms * 10000ULL + kEpochDiff100ns;
    FILETIME utc{ui.LowPart, ui.HighPart};
    FILETIME local{};
    SYSTEMTIME st{};
    if (FileTimeToLocalFileTime(&utc, &local) && FileTimeToSystemTime(&local, &st)) {
        wchar_t buf[32]{};
        std::swprintf(buf, 32, L"%02u-%02u %02u:%02u",
                      static_cast<unsigned>(st.wMonth), static_cast<unsigned>(st.wDay),
                      static_cast<unsigned>(st.wHour), static_cast<unsigned>(st.wMinute));
        return buf;
    }
    return L"";
}

namespace detail {

struct CryptoBlob {
    DWORD cbData;
    BYTE* pbData;
};

using CryptProtectDataFn = BOOL(WINAPI*)(CryptoBlob*, LPCWSTR, CryptoBlob*, PVOID, PVOID, DWORD, CryptoBlob*);
using CryptUnprotectDataFn = BOOL(WINAPI*)(CryptoBlob*, LPWSTR*, CryptoBlob*, PVOID, PVOID, DWORD, CryptoBlob*);

constexpr DWORD kCryptProtectUiForbidden = 0x1;

inline HMODULE crypt32() {
    static HMODULE mod = LoadLibraryExW(L"crypt32.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    return mod;
}

inline bool dpapi_protect(const std::vector<uint8_t>& plain, std::vector<uint8_t>& out) {
    HMODULE mod = crypt32();
    if (!mod) return false;
    static const auto fn = reinterpret_cast<CryptProtectDataFn>(
        reinterpret_cast<void*>(GetProcAddress(mod, "CryptProtectData")));
    if (!fn) return false;
    static const uint8_t kEntropy[] = "Lexora.LearningLog.v1";
    CryptoBlob in{static_cast<DWORD>(plain.size()), const_cast<BYTE*>(plain.data())};
    CryptoBlob ent{static_cast<DWORD>(sizeof(kEntropy) - 1), const_cast<BYTE*>(kEntropy)};
    CryptoBlob enc{};
    if (!fn(&in, L"Lexora Learning Log", &ent, nullptr, nullptr, kCryptProtectUiForbidden, &enc) ||
        !enc.pbData || enc.cbData == 0) {
        return false;
    }
    out.assign(enc.pbData, enc.pbData + enc.cbData);
    LocalFree(enc.pbData);
    return true;
}

enum class StoreRead { Ok, Unavailable, Corrupt };

inline StoreRead dpapi_unprotect(const std::vector<uint8_t>& cipher, std::vector<uint8_t>& plain) {
    HMODULE mod = crypt32();
    if (!mod) return StoreRead::Unavailable;
    static const auto fn = reinterpret_cast<CryptUnprotectDataFn>(
        reinterpret_cast<void*>(GetProcAddress(mod, "CryptUnprotectData")));
    if (!fn) return StoreRead::Unavailable;
    static const uint8_t kEntropy[] = "Lexora.LearningLog.v1";
    CryptoBlob in{static_cast<DWORD>(cipher.size()), const_cast<BYTE*>(cipher.data())};
    CryptoBlob ent{static_cast<DWORD>(sizeof(kEntropy) - 1), const_cast<BYTE*>(kEntropy)};
    struct Decoded {
        CryptoBlob value{};
        ~Decoded() {
            if (!value.pbData) return;
            SecureZeroMemory(value.pbData, value.cbData);
            LocalFree(value.pbData);
        }
    } dec;
    if (!fn(&in, nullptr, &ent, nullptr, nullptr, kCryptProtectUiForbidden, &dec.value)) {
        const DWORD error = GetLastError();
        if (error == ERROR_INVALID_DATA || error == static_cast<DWORD>(NTE_BAD_DATA))
            return StoreRead::Corrupt;
        return StoreRead::Unavailable;
    }
    if (!dec.value.pbData || !dec.value.cbData || dec.value.cbData > kMaxBlobBytes)
        return StoreRead::Corrupt;
    plain.assign(dec.value.pbData, dec.value.pbData + dec.value.cbData);
    return StoreRead::Ok;
}

inline std::wstring store_dir() {
    wchar_t buf[MAX_PATH]{};
    const DWORD len = GetEnvironmentVariableW(L"LOCALAPPDATA", buf, MAX_PATH);
    if (len == 0 || len >= MAX_PATH - 16) return {};
    return std::wstring(buf, len) + L"\\Lexora";
}

inline std::wstring store_path() {
    const auto dir = store_dir();
    if (dir.empty()) return {};
    return dir + L"\\learning_log.dat";
}

struct ScopedMutex {
    HANDLE handle = nullptr;
    bool locked = false;
    explicit ScopedMutex(DWORD timeout_ms = 200) {
        handle = CreateMutexW(nullptr, FALSE, L"Local\\LexoraLearningLogMutex");
        if (handle) {
            const DWORD w = WaitForSingleObject(handle, timeout_ms);
            locked = (w == WAIT_OBJECT_0 || w == WAIT_ABANDONED);
        }
    }
    ~ScopedMutex() {
        if (handle) {
            if (locked) ReleaseMutex(handle);
            CloseHandle(handle);
        }
    }
};

template <typename T>
void write_pod(std::vector<uint8_t>& dst, const T& v) {
    const auto* p = reinterpret_cast<const uint8_t*>(&v);
    dst.insert(dst.end(), p, p + sizeof(T));
}

template <typename T>
bool read_pod(const std::vector<uint8_t>& src, size_t& pos, T& v) {
    if (pos + sizeof(T) > src.size()) return false;
    std::memcpy(&v, src.data() + pos, sizeof(T));
    pos += sizeof(T);
    return true;
}

inline uint64_t join_words(DWORD hi, DWORD lo) {
    return (static_cast<uint64_t>(hi) << 32) | lo;
}

inline bool file_revision(HANDLE file, StoreRevision& rev) {
    BY_HANDLE_FILE_INFORMATION info{};
    if (!GetFileInformationByHandle(file, &info)) return false;
    rev = {info.dwVolumeSerialNumber, join_words(info.nFileIndexHigh, info.nFileIndexLow),
           join_words(info.ftLastWriteTime.dwHighDateTime, info.ftLastWriteTime.dwLowDateTime),
           join_words(info.nFileSizeHigh, info.nFileSizeLow), true};
    return true;
}

inline bool absent(DWORD error) {
    return error == ERROR_FILE_NOT_FOUND || error == ERROR_PATH_NOT_FOUND;
}

inline std::optional<StoreRevision> query_revision() {
    const auto path = store_path();
    if (path.empty()) return std::nullopt;
    HANDLE f = CreateFileW(path.c_str(), FILE_READ_ATTRIBUTES,
                           FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                           nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (f == INVALID_HANDLE_VALUE) return absent(GetLastError())
        ? std::optional<StoreRevision>(StoreRevision{}) : std::nullopt;
    StoreRevision rev{};
    const bool ok = file_revision(f, rev);
    CloseHandle(f);
    if (!ok) return std::nullopt;
    return rev;
}

inline bool read_file_bytes(const std::wstring& path, std::vector<uint8_t>& out,
                            StoreRevision* revision = nullptr) {
    HANDLE f = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                           nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (f == INVALID_HANDLE_VALUE) return false;
    if (revision && !file_revision(f, *revision)) {
        CloseHandle(f);
        SetLastError(ERROR_READ_FAULT);
        return false;
    }
    LARGE_INTEGER sz{};
    if (!GetFileSizeEx(f, &sz)) {
        CloseHandle(f);
        SetLastError(ERROR_READ_FAULT);
        return false;
    }
    if (sz.QuadPart <= 0 || static_cast<uint64_t>(sz.QuadPart) > kMaxBlobBytes) {
        CloseHandle(f);
        SetLastError(ERROR_INVALID_DATA);
        return false;
    }
    out.resize(static_cast<size_t>(sz.QuadPart));
    DWORD got = 0;
    const BOOL ok = ReadFile(f, out.data(), static_cast<DWORD>(out.size()), &got, nullptr);
    CloseHandle(f);
    if (!ok || got != out.size()) {
        out.clear();
        SetLastError(ERROR_READ_FAULT);
        return false;
    }
    return true;
}

inline bool write_file_atomic(const std::wstring& dir, const std::wstring& path,
                              const std::vector<uint8_t>& data) {
    if (!CreateDirectoryW(dir.c_str(), nullptr) && GetLastError() != ERROR_ALREADY_EXISTS) return false;
    GUID unique{};
    if (FAILED(CoCreateGuid(&unique))) return false;
    wchar_t suffix[40]{};
    if (!StringFromGUID2(unique, suffix, 40)) return false;
    const std::wstring tmp = path + suffix + L".tmp";
    HANDLE f = CreateFileW(tmp.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW,
                           FILE_ATTRIBUTE_NORMAL, nullptr);
    if (f == INVALID_HANDLE_VALUE) return false;
    DWORD written = 0;
    const BOOL ok = WriteFile(f, data.data(), static_cast<DWORD>(data.size()), &written, nullptr);
    const BOOL flushed = ok && written == data.size() && FlushFileBuffers(f);
    CloseHandle(f);
    if (!flushed) {
        DeleteFileW(tmp.c_str());
        return false;
    }
    if (!MoveFileExW(tmp.c_str(), path.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
        DeleteFileW(tmp.c_str());
        return false;
    }
    return true;
}

inline bool parse_entries(const std::vector<uint8_t>& plain, std::vector<Entry>& entries) {
    entries.clear();
    size_t pos = 0;
    uint32_t magic = 0;
    uint32_t version = 0;
    uint32_t count = 0;
    uint64_t reserved = 0;
    if (!read_pod(plain, pos, magic) || magic != kMagic) return false;
    if (!read_pod(plain, pos, version) || (version != kLegacyVersion && version != kVersion))
        return false;
    const size_t limit = version == kLegacyVersion ? kLegacyMaxEntries : kMaxEntries;
    if (!read_pod(plain, pos, count) || count > limit) return false;
    if (!read_pod(plain, pos, reserved)) return false;

    std::vector<Entry> parsed;
    parsed.reserve(count);
    for (uint32_t i = 0; i < count; ++i) {
        uint16_t code_len = 0;
        uint16_t word_len = 0;
        if (!read_pod(plain, pos, code_len) || code_len == 0 || code_len > kMaxFieldBytes) return false;
        if (pos + code_len > plain.size()) return false;
        const std::string code_u8(reinterpret_cast<const char*>(plain.data() + pos), code_len);
        pos += code_len;

        if (!read_pod(plain, pos, word_len) || word_len == 0 || word_len > kMaxFieldBytes) return false;
        if (pos + word_len > plain.size()) return false;
        const std::string word_u8(reinterpret_cast<const char*>(plain.data() + pos), word_len);
        pos += word_len;

        Entry e{};
        e.code = from_utf8(code_u8);
        e.word = normalize_word(from_utf8(word_u8));
        if (!read_pod(plain, pos, e.count)) return false;
        if (!read_pod(plain, pos, e.first_seen_ms)) return false;
        if (!read_pod(plain, pos, e.last_seen_ms)) return false;
        if (version == kVersion && !read_pod(plain, pos, e.corrections)) return false;
        if (e.code.empty() || !is_learnable_word(e.word) || e.count == 0) continue;
        if (e.corrections > e.count) return false;
        parsed.push_back(std::move(e));
    }
    if (pos != plain.size() || reserved != 0) return false;
    entries = std::move(parsed);
    return true;
}

inline std::vector<uint8_t> serialize_entries(const std::vector<Entry>& entries) {
    struct Encoded {
        std::string code;
        std::string word;
        uint32_t count;
        uint64_t first_seen_ms;
        uint64_t last_seen_ms;
        uint32_t corrections;
    };
    std::vector<Encoded> valid;
    valid.reserve(std::min(entries.size(), kMaxEntries));
    for (const auto& e : entries) {
        if (valid.size() >= kMaxEntries) break;
        const std::string code_u8 = to_utf8(e.code);
        const std::string word_u8 = to_utf8(e.word);
        if (code_u8.empty() || code_u8.size() > kMaxFieldBytes ||
            word_u8.empty() || word_u8.size() > kMaxFieldBytes ||
            e.count == 0 || !is_learnable_word(e.word)) {
            continue;
        }
        valid.push_back(Encoded{code_u8, word_u8, e.count, e.first_seen_ms, e.last_seen_ms,
                                std::min(e.corrections, e.count)});
    }

    std::vector<uint8_t> plain;
    plain.reserve(24 + valid.size() * 40);
    write_pod(plain, kMagic);
    write_pod(plain, kVersion);
    write_pod(plain, static_cast<uint32_t>(valid.size()));
    const uint64_t reserved = 0;
    write_pod(plain, reserved);

    for (const auto& e : valid) {
        write_pod(plain, static_cast<uint16_t>(e.code.size()));
        plain.insert(plain.end(), e.code.begin(), e.code.end());
        write_pod(plain, static_cast<uint16_t>(e.word.size()));
        plain.insert(plain.end(), e.word.begin(), e.word.end());
        write_pod(plain, e.count);
        write_pod(plain, e.first_seen_ms);
        write_pod(plain, e.last_seen_ms);
        write_pod(plain, e.corrections);
    }
    return plain;
}

// Missing is empty; every other read/decryption/format failure must block writes.
inline StoreRead load_unlocked(std::vector<Entry>& entries, StoreRevision* revision = nullptr) {
    entries.clear();
    const auto path = store_path();
    if (path.empty()) return StoreRead::Unavailable;
    std::vector<uint8_t> cipher;
    if (!read_file_bytes(path, cipher, revision)) {
        const DWORD error = GetLastError();
        if (error == ERROR_INVALID_DATA) return StoreRead::Corrupt;
        if (!absent(error)) return StoreRead::Unavailable;
        if (revision) *revision = {};
        return StoreRead::Ok;
    }
    std::vector<uint8_t> plain;
    const auto decoded = dpapi_unprotect(cipher, plain);
    if (decoded != StoreRead::Ok) return decoded;
    struct ClearPlain {
        std::vector<uint8_t>& bytes;
        ~ClearPlain() { if (!bytes.empty()) SecureZeroMemory(bytes.data(), bytes.size()); }
    } clear{plain};
    return parse_entries(plain, entries) ? StoreRead::Ok : StoreRead::Corrupt;
}

inline bool save_unlocked(const std::vector<Entry>& entries) {
    const auto dir = store_dir();
    const auto path = store_path();
    if (dir.empty() || path.empty()) return false;
    std::vector<uint8_t> plain = serialize_entries(entries);
    std::vector<uint8_t> cipher;
    const bool enc_ok = dpapi_protect(plain, cipher);
    if (!plain.empty()) SecureZeroMemory(plain.data(), plain.size());
    if (!enc_ok) return false;
    return write_file_atomic(dir, path, cipher);
}

// Access only while holding ScopedMutex. A replaced file (including another
// process's commit) invalidates the decrypted snapshot before applying a delta.
struct CachedStore {
    std::optional<StoreRevision> revision;
    std::vector<Entry> entries;
};
inline CachedStore& cached_store() { static CachedStore cache; return cache; }

inline StoreRead load_cached(std::vector<Entry>& entries, StoreRevision* revision = nullptr) {
    auto& cache = cached_store();
    const auto current = query_revision();
    if (current && cache.revision && *current == *cache.revision) {
        entries = cache.entries;
        if (revision) *revision = *current;
        return StoreRead::Ok;
    }
    StoreRevision loaded{};
    const auto result = load_unlocked(entries, &loaded);
    if (result == StoreRead::Ok) {
        cache.entries = entries;
        cache.revision = loaded;
        if (revision) *revision = loaded;
    } else cache = {};
    return result;
}

inline void cache_saved(const std::vector<Entry>& entries, const std::optional<StoreRevision>& revision) {
    auto& cache = cached_store();
    cache.revision = revision;
    cache.entries = entries;
}

}  // namespace detail

// An unchanged file needs only a metadata read. On replacement, obtain the new
// revision from the same handle that supplied the committed DPAPI snapshot.
inline SnapshotResult load_snapshot_since(const std::optional<StoreRevision>& known,
                                           std::vector<Entry>& entries, StoreRevision& revision) {
    const auto observed = detail::query_revision();
    if (!observed.has_value()) return SnapshotResult::Unavailable;
    if (known && *known == *observed) return SnapshotResult::Unchanged;
    detail::ScopedMutex lock;
    if (!lock.locked) return SnapshotResult::Unavailable;
    const auto result = detail::load_cached(entries, &revision);
    if (result == detail::StoreRead::Corrupt) return SnapshotResult::Corrupt;
    if (result != detail::StoreRead::Ok) return SnapshotResult::Unavailable;
    return known && *known == revision ? SnapshotResult::Unchanged : SnapshotResult::Changed;
}

// Bounded historical uses and corrections lose their retention value over
// time. A recently confirmed low-frequency phrase can displace a stale one.
inline uint32_t retention_value(const Entry& e, uint64_t now_ms) {
    constexpr uint64_t kWeek = 7ULL * 24 * 60 * 60 * 1000;
    const auto age = now_ms > e.last_seen_ms ? (now_ms - e.last_seen_ms) / kWeek : 0;
    const auto shift = static_cast<unsigned>(std::min<uint64_t>(age, 10));
    const uint32_t weight = 16 + std::min(e.count, 32u) + 4 * std::min(e.corrections, 8u);
    return weight >> shift;
}

inline Summary load_summary() {
    Summary out{};
    detail::ScopedMutex lock;
    StoreRevision revision{};
    if (!lock.locked || detail::load_unlocked(out.entries, &revision) != detail::StoreRead::Ok) return out;
    out.revision = revision;
    out.storage_available = true;

    std::sort(out.entries.begin(), out.entries.end(), [](const Entry& a, const Entry& b) {
        if (a.last_seen_ms != b.last_seen_ms) return a.last_seen_ms > b.last_seen_ms;
        return a.count > b.count;
    });

    uint64_t pct_sum = 0;
    for (const auto& e : out.entries) {
        out.total_commits += e.count;
        const int tier = static_cast<int>(mastery_of(e.count));
        if (tier >= 0 && tier < 4) out.tier_counts[tier]++;
        pct_sum += static_cast<uint64_t>(mastery_percent(e.count));
    }
    if (!out.entries.empty()) {
        out.avg_mastery_percent = static_cast<int>((pct_sum + out.entries.size() / 2) / out.entries.size());
    }
    return out;
}

inline bool record_word(const std::wstring& raw_code, const std::wstring& raw_word,
                        std::optional<DWORD> expected_generation = std::nullopt,
                        bool correction = false, RecordResult* result = nullptr) {
    if (!is_learnable_word(raw_word)) return false;
    const std::wstring word = normalize_word(raw_word);
    const std::wstring code = is_learnable_english(word) ? word : compact_code(raw_code);
    if (code.empty() || code.size() > kMaxFieldBytes) return false;

    detail::ScopedMutex lock;
    if (!lock.locked) return false;

    // Serialize the policy/generation check with clear_all(true). An old process
    // cannot recreate records after settings has acknowledged a clear.
    if (expected_generation &&
        (read_setting(L"Learning") == 0 || read_setting(L"Private") != 0 ||
         read_setting(L"ClearGeneration") != *expected_generation)) return false;

    std::vector<Entry> entries;
    StoreRevision previous{};
    if (detail::load_cached(entries, &previous) != detail::StoreRead::Ok) return false;

    const uint64_t wall_ms = now_epoch_ms();
    uint64_t now = wall_ms;
    // Some hosts commit consecutive selections within one Windows timer tick.
    // Order them under the same store mutex; ignore large future timestamps
    // after a clock correction rather than let them permanently advance time.
    for (const auto& entry : entries) {
        if (entry.last_seen_ms >= now && entry.last_seen_ms - wall_ms < 1000)
            now = entry.last_seen_ms + 1;
    }
    auto found = std::find_if(entries.begin(), entries.end(),
                              [&](const Entry& e) { return e.code == code && e.word == word; });
    bool evicted = false;
    if (found == entries.end()) {
        if (entries.size() >= kMaxEntries) {
            const auto victim = std::min_element(entries.begin(), entries.end(), [&](const Entry& a, const Entry& b) {
                const auto a_value = retention_value(a, now);
                const auto b_value = retention_value(b, now);
                if (a_value != b_value) return a_value < b_value;
                if (a.last_seen_ms != b.last_seen_ms) return a.last_seen_ms < b.last_seen_ms;
                return a.first_seen_ms < b.first_seen_ms;
            });
            entries.erase(victim);
            evicted = true;
        }
        entries.push_back({code, word, 0, now, now, 0});
        found = std::prev(entries.end());
    }
    UndoReceipt undo;
    undo.before = found->count ? std::optional<Entry>(*found) : std::nullopt;
    undo.generation = expected_generation;
    const auto old_count = found->count;
    const auto old_corrections = found->corrections;
    if (found->count < UINT32_MAX) ++found->count;
    if (correction && found->corrections < found->count) ++found->corrections;
    found->last_seen_ms = now;

    // Construct the acknowledgement before replacement; no in-memory success
    // may be reported until the encrypted file has been atomically committed.
    Entry acknowledged;
    if (result) {
        acknowledged = *found;
        undo.applied = *found;
        undo.count_delta = found->count - old_count;
        undo.correction_delta = found->corrections - old_corrections;
        undo.active = true;
    }
    if (!detail::save_unlocked(entries)) return false;
    const auto revision = detail::query_revision();
    detail::cache_saved(entries, revision);
    if (result) *result = {std::move(acknowledged), previous, revision, evicted, std::move(undo)};
    return true;
}

// Subtract this receipt under the same cross-process lock as record_word. A later
// writer's counts and timestamp survive; clearing/eviction cannot revive a receipt.
inline bool rollback_word(UndoReceipt& receipt) {
    if (!receipt.active) return false;
    detail::ScopedMutex lock;
    if (!lock.locked) return false;
    if (receipt.generation && read_setting(L"ClearGeneration") != *receipt.generation) return false;
    std::vector<Entry> entries;
    if (detail::load_cached(entries) != detail::StoreRead::Ok) return false;
    const auto& applied = receipt.applied;
    auto found = std::find_if(entries.begin(), entries.end(), [&](const Entry& e) {
        return e.code == applied.code && e.word == applied.word && e.first_seen_ms == applied.first_seen_ms;
    });
    if (found == entries.end() || found->count < receipt.count_delta ||
        found->corrections < receipt.correction_delta) return false;
    found->count -= receipt.count_delta;
    found->corrections -= receipt.correction_delta;
    if (!found->count) entries.erase(found);
    else if (found->last_seen_ms == applied.last_seen_ms && receipt.before)
        found->last_seen_ms = receipt.before->last_seen_ms;
    if (!detail::save_unlocked(entries)) return false;
    detail::cache_saved(entries, detail::query_revision());
    receipt.active = false;
    return true;
}

inline bool clear_all(bool notify = false) {
    detail::ScopedMutex lock;
    if (!lock.locked) return false;
    if (notify) {
        const DWORD generation = read_setting(L"ClearGeneration");
        if (generation == MAXDWORD) return false;
        const DWORD next = generation + 1;
        if (RegSetKeyValueW(HKEY_CURRENT_USER, kSettingsKey, L"ClearGeneration", REG_DWORD,
                            &next, sizeof(next)) != ERROR_SUCCESS) return false;
    }
    const auto path = detail::store_path();
    if (path.empty()) return false;
    if (!DeleteFileW(path.c_str())) {
        const DWORD err = GetLastError();
        if (err != ERROR_FILE_NOT_FOUND && err != ERROR_PATH_NOT_FOUND) return false;
    }
    return true;
}

}  // namespace lexora_learning
