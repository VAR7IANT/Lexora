#include "learning_log.h"
#include "pending_learning.h"
#include <cstdio>

int failures = 0;
void check(bool ok, const char* message) { if (!ok) { std::printf("FAIL %s\n", message); ++failures; } }
int wmain(int argc, wchar_t** argv) {
    using namespace lexora_learning;
    check(is_learnable_english(L"hello"), "common English word rejected");
    check(!is_learnable_english(L"qwertyuiopasdf"), "random ASCII token accepted for automatic learning");
    check(!is_learnable_english(L"MySecretPassword"), "mixed-case secret accepted");
    check(!is_learnable_english(L"alice@example.com"), "email accepted");
    std::vector<Entry> entries{{L"nihao", L"你好", 1, 1, 1}, {L"shijie", L"世界", 1, 1, 1}};
    auto plain = detail::serialize_entries(entries);
    plain.pop_back();
    check(!detail::parse_entries(plain, entries), "truncated record accepted");
    check(entries.empty(), "partial records exposed after corruption");
    entries = {{L"nihao", L"你好", 1, 1, 1}};
    plain = detail::serialize_entries(entries);
    plain.push_back(0);
    check(!detail::parse_entries(plain, entries) && entries.empty(), "trailing plaintext accepted");
    if (argc == 2) {
        // Caller supplies a fresh isolated directory. Never touch the user's store.
        check(CreateDirectoryW(argv[1], nullptr) != 0, "isolated test directory already exists");
        check(SetEnvironmentVariableW(L"LOCALAPPDATA", argv[1]) != 0, "cannot isolate store");
        check(record_word(L"hello", L"hello"), "encrypted record write failed");
        check(!record_word(L"world", L"world", MAXDWORD), "stale generation accepted");
        auto summary = load_summary();
        check(summary.entries.size() == 1 && summary.total_commits == 1, "encrypted roundtrip failed");
        std::vector<uint8_t> cipher;
        check(detail::read_file_bytes(detail::store_path(), cipher), "cipher file missing");
        const std::string bytes(cipher.begin(), cipher.end());
        check(bytes.find("hello") == std::string::npos, "plaintext persisted");
        auto corrupt = cipher;
        corrupt[corrupt.size() / 2] ^= 0xff;
        check(detail::write_file_atomic(detail::store_dir(), detail::store_path(), corrupt), "cannot inject corruption");
        check(!record_word(L"world", L"world"), "corrupt store treated as empty");
        std::vector<uint8_t> after;
        check(detail::read_file_bytes(detail::store_path(), after) && after == corrupt, "corrupt ciphertext overwritten");
        check(detail::write_file_atomic(detail::store_dir(), detail::store_path(), cipher), "cannot restore backup");
        check(load_summary().total_commits == 1, "backup restore lost count");
        check(clear_all(), "isolated store cleanup failed");
        RemoveDirectoryW(detail::store_dir().c_str());
        RemoveDirectoryW(argv[1]);
    }
    PendingLearning pending;
    for (const auto* suffix : {L"", L"@", L"_", L"123", L"  ", L"\t", L".com"}) {
        pending.stage(L"hello", L"hello");
        check(!pending.confirm(L"hello", suffix), "English identifier fragment learned");
    }
    pending.stage(L"hello", L"hello");
    check(pending.confirm(L"hello", L" ").has_value(), "confirmed English word lost");
    check(!pending.confirm(L"hello", L" "), "commit learned twice");
    for (const auto* replacement : {L"hell", L"", L"world", L"helloworld"}) {
        pending.stage(L"hello", L"hello");
        check(!pending.confirm(replacement, L" "), "deleted/replaced commit learned");
    }
    pending.stage(L"nihao", L"你好");
    check(pending.confirm(L"你好", L"").has_value(), "adjacent Chinese word rejected");
    pending.stage(L"hello", L"hello");
    pending.discard(); // focus, shutdown, privacy or a clear-generation change
    check(!pending.confirm(L"hello", L" "), "discarded word resurrected");
    std::puts(failures ? "FAIL learning privacy" : "PASS learning privacy");
    return failures ? 1 : 0;
}
