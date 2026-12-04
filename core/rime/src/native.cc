// Keeps versioned librime structs on the C++ side of the bridge.
#include <cstring>
#include <rime_api.h>

namespace {
constexpr char schema_id[] = "lexora_pinyin";
RimeApi* api;

using CandidateVisitor = int (*)(void*, const char*, const char*);
using TextVisitor = int (*)(void*, const char*);

struct CandidateIterator {
    RimeCandidateListIterator value{};
    bool started = false;
    ~CandidateIterator() {
        if (started) {
            api->candidate_list_end(&value);
        }
    }
};

struct Commit {
    RimeCommit value{};
    Commit() { RIME_STRUCT_INIT(RimeCommit, value); }
    ~Commit() { api->free_commit(&value); }
};

struct Context {
    RimeContext value{};
    Context() { RIME_STRUCT_INIT(RimeContext, value); }
    ~Context() { api->free_context(&value); }
};
}  // namespace

extern "C" const char* lexora_rime_start(const char* bundle, const char* disabled_dir) noexcept {
    try {
        api = rime_get_api();
        if (!api || !RIME_API_AVAILABLE(api, set_input)) {
            return nullptr;
        }
        const char* modules[] = {"core", "dict", "gears", nullptr};
        RimeTraits traits{};
        RIME_STRUCT_INIT(RimeTraits, traits);
        traits.app_name = "rime.lexora";
        traits.shared_data_dir = bundle;
        traits.prebuilt_data_dir = bundle;
        traits.user_data_dir = disabled_dir;
        traits.staging_dir = disabled_dir;
        traits.modules = modules;
        traits.log_dir = "";
        traits.min_log_level = 3;
        api->setup(&traits);
        api->initialize(&traits);

        RimeConfig defaults{};
        char default_schema[sizeof(schema_id) + 1]{};
        if (!api->config_open("default", &defaults)) {
            api->finalize();
            return nullptr;
        }
        const bool valid_default =
            api->config_get_string(&defaults, "schema_list/@0/schema",
                                   default_schema, sizeof(default_schema) - 1)
            && std::strcmp(default_schema, schema_id) == 0;
        api->config_close(&defaults);
        if (!valid_default) {
            api->finalize();
            return nullptr;
        }

        RimeConfig config{};
        if (!api->schema_open(schema_id, &config)) {
            api->finalize();
            return nullptr;
        }
        Bool learn = True;
        const bool valid = api->config_get_bool(&config, "translator/enable_user_dict", &learn)
                           && !learn;
        api->config_close(&config);
        if (!valid) {
            api->finalize();
            return nullptr;
        }
        return api->get_version();
    } catch (...) {
        return nullptr;
    }
}

extern "C" RimeSessionId lexora_rime_open_session() noexcept {
    RimeSessionId session = 0;
    try {
        session = api->create_session();
        char schema[sizeof(schema_id) + 1]{};
        if (session && api->get_current_schema(session, schema, sizeof(schema) - 1)
            && std::strcmp(schema, schema_id) == 0) {
            api->set_option(session, "_auto_commit", True);
            return session;
        }
    } catch (...) {
    }
    if (session) {
        try {
            api->destroy_session(session);
        } catch (...) {
        }
    }
    return 0;
}

extern "C" void lexora_rime_close_session(RimeSessionId session) noexcept {
    try {
        api->destroy_session(session);
    } catch (...) {
    }
}

extern "C" int lexora_rime_input(RimeSessionId session, const char* input, int reset) noexcept {
    try {
        if (reset) {
            api->clear_composition(session);
        }
        return api->set_input(session, input);
    } catch (...) {
        return 0;
    }
}

extern "C" int lexora_rime_preedit(RimeSessionId session, TextVisitor visit, void* output) noexcept {
    try {
        Context context;
        if (!api->get_context(session, &context.value)) {
            return 0;
        }
        const auto* text = context.value.composition.preedit;
        return !text || visit(output, text);
    } catch (...) {
        return 0;
    }
}

extern "C" int lexora_rime_candidates(RimeSessionId session, int offset, size_t limit,
                                     CandidateVisitor visit, void* output) noexcept {
    try {
        CandidateIterator it;
        it.started = api->candidate_list_from_index(session, &it.value, offset);
        if (!it.started) {
            return 1;
        }
        while (limit-- && api->candidate_list_next(&it.value)) {
            const auto& candidate = it.value.candidate;
            if (!candidate.text || !visit(output, candidate.text, candidate.comment)) {
                return 0;
            }
        }
        return 1;
    } catch (...) {
        return 0;
    }
}

extern "C" int lexora_rime_select(RimeSessionId session, size_t index, TextVisitor visit,
                                 void* output) noexcept {
    try {
        if (!api->select_candidate(session, index)) {
            return 0;
        }
        Commit commit;
        if (!api->get_commit(session, &commit.value)) {
            return 1;
        }
        return commit.value.text && visit(output, commit.value.text) ? 2 : 0;
    } catch (...) {
        return 0;
    }
}
