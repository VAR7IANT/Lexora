#include "learning_log.h"
#include "learning_scope.h"
#include "pending_learning.h"
#include <algorithm>
#include <cstdio>

int failures = 0;
void check(bool ok, const char* message) { if (!ok) { std::printf("FAIL %s\n", message); ++failures; } }
void check_field_learning_policy() {
    using namespace lexora_learning;
    check(app_property_status(S_FALSE, false) == ScopeRead::Absent,
          "documented unsupported property should be considered unlabeled");
    check(app_property_status(E_FAIL, false) == ScopeRead::Unavailable &&
          app_property_status(E_NOTIMPL, false) == ScopeRead::Unavailable &&
          app_property_status(S_OK, false) == ScopeRead::Unavailable,
          "failed property read or missing expected object must be distinguished from absent labels");
    check(app_property_status(S_OK, true) == ScopeRead::Present, "property object rejected");
    VARIANT scope_value{};
    check(scope_value_status(S_FALSE, scope_value, true) == ScopeRead::Absent,
          "unlabeled caret rejected");
    check(scope_value_status(E_FAIL, scope_value, true) == ScopeRead::Unavailable &&
          scope_value_status(S_FALSE, scope_value, false) == ScopeRead::Unavailable,
          "failed or ambiguous range read must be distinguished from absent labels");
    scope_value.vt = VT_UNKNOWN;
    check(scope_value_status(S_OK, scope_value, true) == ScopeRead::Unavailable,
          "null scope object must be distinguished from absent labels");
    InputScopePolicy chat;
    chat.add(IS_DEFAULT);
    chat.add(IS_CHAT);
    check(chat.kind() == FieldKind::ChatOrSearch, "chat label lost to ordinary text");
    check(field_learning(chat.kind(), false) == FieldLearning::Blocked, "extension disabled did not preserve default");
    check(field_learning(chat.kind(), true) == FieldLearning::Normal, "chat does not learn with extension enabled");
    InputScopePolicy search;
    search.add(IS_SEARCH_INCREMENTAL);
    check(field_learning(search.kind(), true) == FieldLearning::Normal, "search not enabled");
    InputScopePolicy private_text;
    private_text.add(IS_TEXT);
    private_text.add(IS_CHAT_WITHOUT_EMOJI);
    private_text.add(IS_PRIVATE);
    check(core_scope(private_text.kind(), field_learning(private_text.kind(), true)) == LEXORA_UNKNOWN,
          "private fields must compose but never use personal ranking");
    private_text.add(IS_NUMERIC_PASSWORD);
    check(private_text.password && core_scope(private_text.kind(), field_learning(private_text.kind(), true))
          == LEXORA_SENSITIVE, "password label must win over every positive label");
    InputScopePolicy unsupported;
    unsupported.add(IS_DIGITS);
    check(field_learning(unsupported.kind(), true) == FieldLearning::Blocked, "digits may contain verification codes");
    for (const auto kind : {FieldKind::Unclassified, FieldKind::Unavailable}) {
        check(field_learning(kind, false) == FieldLearning::Blocked, "default behavior widened");
        const auto policy = field_learning(kind, true);
        check(policy == FieldLearning::Normal, "explicitly enabled fallback must behave like regular text");
        check(permits_learning(policy, true, false, true), "fallback rejected a normal learnable word");
        check(!permits_learning(policy, true, false, false), "fallback admitted an unsupported word");
        check(!permits_learning(policy, false, false, true), "master switch bypassed");
        check(!permits_learning(policy, true, true, true), "privacy switch bypassed");
    }
}

std::vector<uint8_t> legacy_snapshot() {
    using namespace lexora_learning;
    std::vector<uint8_t> bytes;
    detail::write_pod(bytes, kMagic);
    detail::write_pod(bytes, uint32_t{1});
    detail::write_pod(bytes, uint32_t{1});
    detail::write_pod(bytes, uint64_t{0});
    const auto append = [&](const std::string& field) {
        detail::write_pod(bytes, static_cast<uint16_t>(field.size()));
        bytes.insert(bytes.end(), field.begin(), field.end());
    };
    append("nihao");
    append(to_utf8(L"你好"));
    detail::write_pod(bytes, uint32_t{7});
    detail::write_pod(bytes, uint64_t{11});
    detail::write_pod(bytes, uint64_t{12});
    return bytes;
}

int wmain(int argc, wchar_t** argv) {
    check_field_learning_policy();
    using namespace lexora_learning;
    check(is_learnable_english(L"hello"), "common English word rejected");
    check(is_learnable_english(L"nodeseek"), "custom English word rejected");
    check(is_learnable_english(L"lexoraword"), "arbitrary custom word rejected");
    check(!is_learnable_english(L"hello123"), "alphanumeric identifier accepted");
    check(!is_learnable_english(L"MySecretPassword"), "mixed-case secret accepted");
    check(!is_learnable_english(L"alice@example.com"), "email accepted");
    check(is_learnable_cjk(L"欢迎参与软件测试"), "long phrase rejected");
    check(is_learnable_cjk(std::wstring(kMaxCjkChars, L'词')), "maximum phrase rejected");
    check(!is_learnable_cjk(std::wstring(kMaxCjkChars + 1, L'词')), "over-limit phrase accepted");
    std::wstring raw = L"ni";
    append_learning_code_key(raw, '\'');
    check(raw == L"ni'", "accepted pinyin separator lost from editable code");
    backspace_learning_code(raw);
    check(raw == L"ni" && compact_code(raw) == L"ni", "separator backspace removed a preceding letter");
    raw = std::wstring(kMaxCompositionAscii, L'a');
    append_learning_code_key(raw, 'b');
    check(raw.size() == kMaxCompositionAscii && raw.back() == L'a', "ignored capped input mutated code");
    backspace_learning_code(raw);
    append_learning_code_key(raw, '\'');
    check(raw.size() == kMaxCompositionAscii && raw.back() == L'\'' &&
          compact_code(raw).size() == kMaxCompositionAscii - 1 &&
          compact_code(raw).size() > kMaxFieldBytes, "long code truncated into a different persisted key");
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
        check(record_word(L"nodeseek", L"nodeseek"), "encrypted record write failed");
        check(!record_word(L"world", L"world", MAXDWORD), "stale generation accepted");
        auto summary = load_summary();
        check(summary.storage_available && summary.entries.size() == 1 && summary.total_commits == 1,
              "encrypted roundtrip failed");
        std::vector<uint8_t> cipher;
        check(detail::read_file_bytes(detail::store_path(), cipher), "cipher file missing");
        const std::string bytes(cipher.begin(), cipher.end());
        check(bytes.find("nodeseek") == std::string::npos, "plaintext persisted");
        auto corrupt = cipher;
        corrupt[corrupt.size() / 2] ^= 0xff;
        check(detail::write_file_atomic(detail::store_dir(), detail::store_path(), corrupt), "cannot inject corruption");
        check(!record_word(L"world", L"world"), "corrupt store treated as empty");
        check(!load_summary().storage_available, "unreadable store displayed as empty");
        std::vector<uint8_t> after;
        check(detail::read_file_bytes(detail::store_path(), after) && after == corrupt, "corrupt ciphertext overwritten");
        check(detail::write_file_atomic(detail::store_dir(), detail::store_path(), cipher), "cannot restore backup");
        check(load_summary().total_commits == 1, "backup restore lost count");

        // A sharing violation is transient. A decryptable but invalid payload
        // is proven corrupt; neither may be overwritten with empty learning.
        StoreRevision fault_revision{};
        const auto path = detail::store_path();
        HANDLE locked = CreateFileW(path.c_str(), GENERIC_READ, 0, nullptr, OPEN_EXISTING,
                                    FILE_ATTRIBUTE_NORMAL, nullptr);
        check(locked != INVALID_HANDLE_VALUE, "cannot open exclusive read fixture");
        if (locked != INVALID_HANDLE_VALUE) {
            check(load_snapshot_since(std::nullopt, entries, fault_revision) == SnapshotResult::Unavailable,
                  "transient sharing violation classified as corruption");
            check(!load_summary().storage_available, "sharing violation displayed as empty store");
            CloseHandle(locked);
        }
        std::vector<uint8_t> invalid_cipher;
        const std::vector<uint8_t> invalid_plain{0};
        check(detail::dpapi_protect(invalid_plain, invalid_cipher) &&
              detail::write_file_atomic(detail::store_dir(), path, invalid_cipher),
              "cannot write authenticated corrupt fixture");
        check(load_snapshot_since(std::nullopt, entries, fault_revision) == SnapshotResult::Corrupt,
              "invalid authenticated payload not classified as corruption");
        check(!record_word(L"world", L"world") && !load_summary().storage_available,
              "authenticated invalid data did not block writes and read status");
        after.clear();
        check(detail::read_file_bytes(path, after) && after == invalid_cipher, "invalid data overwritten");
        check(clear_all(), "isolated store cleanup failed");
        check(load_summary().storage_available && load_summary().entries.empty(),
              "valid empty store was reported inaccessible");

        // Reproduce an existing encrypted V1 store, then upgrade in place on
        // a confirmed new record. No test relies on clearing an existing user store.
        std::vector<uint8_t> legacy_cipher;
        const auto legacy = legacy_snapshot();
        check(detail::dpapi_protect(legacy, legacy_cipher) &&
              detail::write_file_atomic(detail::store_dir(), detail::store_path(), legacy_cipher),
              "cannot install V1 migration fixture");
        StoreRevision rev{};
        std::optional<StoreRevision> known;
        check(load_snapshot_since(known, entries, rev) == SnapshotResult::Changed && entries.size() == 1 &&
              entries[0].count == 7 && entries[0].first_seen_ms == 11 && entries[0].last_seen_ms == 12 &&
              entries[0].corrections == 0, "V1 records not restored intact");
        known = rev;
        check(load_snapshot_since(known, entries, rev) == SnapshotResult::Unchanged,
              "unchanged snapshot was reloaded");
        RecordResult corrected;
        check(record_word(L"nihao", L"你好", std::nullopt, true, &corrected) &&
              corrected.previous == *known && corrected.revision && *corrected.revision != *known &&
              corrected.entry.count == 8 && corrected.entry.corrections == 1 &&
              corrected.entry.first_seen_ms == 11 && corrected.entry.last_seen_ms > 12,
              "first confirmed correction was not returned from the store");
        check(load_snapshot_since(known, entries, rev) == SnapshotResult::Changed &&
              entries.size() == 1 && entries[0].count == 8 && entries[0].corrections == 1,
              "V2 correction or revision absent from a new session");
        check(record_word(L"huanyingcanyuruanjianceshi", L"欢迎参与软件测试"),
              "valid long phrase failed to store");

        // Fill all slots with old data in one encrypted write; a new phrase
        // evicts a stale entry rather than losing itself or resetting history.
        entries.clear();
        const uint64_t now = now_epoch_ms();
        for (size_t i = 0; i < kMaxEntries; ++i) {
            size_t index = i;
            std::wstring code = L"oldaaa";
            for (size_t pos = 3; pos < code.size(); ++pos) {
                code[pos] = static_cast<wchar_t>(L'a' + (index % 26));
                index /= 26;
            }
            entries.push_back({code, L"旧词", 99, 1, i == 0 ? 1 : now, 8});
        }
        check(detail::save_unlocked(entries), "cannot create full-capacity fixture");
        RecordResult aged;
        check(record_word(L"xincii", L"新词", std::nullopt, false, &aged) && aged.evicted,
              "capacity did not evict one entry");
        const auto full = load_summary();
        check(full.entries.size() == kMaxEntries &&
              std::none_of(full.entries.begin(), full.entries.end(),
                           [](const Entry& e) { return e.code == L"oldaaa"; }) &&
              std::any_of(full.entries.begin(), full.entries.end(),
                          [](const Entry& e) { return e.word == L"新词"; }),
              "older high-count entry was not evicted at the exact bound");

        check(clear_all(), "isolated migration fixture cleanup failed");
        RemoveDirectoryW(detail::store_dir().c_str());
        RemoveDirectoryW(argv[1]);
    }
    // Custom words survive serialization and DPAPI reload instead of being filtered.
    entries = {{L"nodeseek", L"nodeseek", 5, 1, 1}};
    plain = detail::serialize_entries(entries);
    entries.clear();
    check(detail::parse_entries(plain, entries) && entries.size() == 1 &&
          entries[0].word == L"nodeseek" && entries[0].count == 5,
          "persisted custom word filtered on reload");
    PendingLearning custom;
    custom.stage(L"nodeseek", L"nodeseek");
    check(custom.confirm(L"nodeseek", L" ").has_value(), "confirmed custom word lost");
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
    pending.stage(L"huanyingcanyuruanjianceshi", L"欢迎参与软件测试", true);
    auto long_pick = pending.confirm(L"欢迎参与软件测试", L"");
    check(long_pick && long_pick->correction && long_pick->text.size() > 4,
          "correction metadata or full selected phrase lost");
    pending.stage(L"nihao", L"你好", true);
    check(pending.confirm(L"你好", L"，").has_value(), "valid CJK punctuation boundary lost");
    pending.stage(L"nihao", L"你好", true);
    check(pending.confirm(L"你好", L"， ").has_value(), "valid two-char CJK punctuation+space boundary lost");
    pending.stage(L"nihao", L"你好", true);
    check(pending.confirm(L"你好", L"……").has_value(), "valid CJK ellipsis boundary lost");
    pending.stage(L"nihao", L"你好", true);
    check(!pending.confirm(L"你好", L"..."), "over-long three-char boundary accepted");
    pending.stage(L"nihao", L"你好", true);
    check(!pending.confirm(L"你好", L".a"), "continued identifier-like boundary accepted");
    check(is_correction_pick(true, false, false), "segmented pick must count as a correction");
    check(is_correction_pick(false, false, true), "non-top1 pick must count as a correction");
    check(!is_correction_pick(false, false, false), "plain top1 pick misclassified as correction");
    pending.stage(L"nihao", L"你好", true);
    pending.discard(); // same-context real backspace, delete or undo
    check(!pending.confirm(L"你好", L""), "undone explicit correction was learned");
    pending.stage(L"hello", L"hello");
    pending.discard(); // focus, shutdown, privacy or a clear-generation change
    check(!pending.confirm(L"hello", L" "), "discarded word resurrected");
    std::puts(failures ? "FAIL learning privacy" : "PASS learning privacy");
    return failures ? 1 : 0;
}
