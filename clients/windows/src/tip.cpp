#include "common.h"
#include "candidate_window.h"
#include "langbar.h"
#include "learning_log.h"
#include "runtime.h"

#include <initguid.h>
#include <inputscope.h>
#include <oleauto.h>
#include <algorithm>
#include <functional>
#include <new>
#include <utility>

namespace {
struct Key {
    uint32_t kind = 0;
    uint32_t value = 0;
};

bool is_modifier_key(WPARAM key) {
    switch (key) {
        case VK_SHIFT: case VK_LSHIFT: case VK_RSHIFT:
        case VK_CONTROL: case VK_LCONTROL: case VK_RCONTROL:
        case VK_MENU: case VK_LMENU: case VK_RMENU:
        case VK_LWIN: case VK_RWIN: case VK_CAPITAL:
            return true;
        default:
            return false;
    }
}

bool is_english_punctuation_key(WPARAM key) {
    const auto down = [](int vk) { return GetKeyState(vk) < 0; };
    if (down(VK_CONTROL) || down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN)) return false;
    if (down(VK_SHIFT) && key >= '0' && key <= '9') return true;
    switch (key) {
        case VK_OEM_1:
        case VK_OEM_PLUS:
        case VK_OEM_COMMA:
        case VK_OEM_MINUS:
        case VK_OEM_PERIOD:
        case VK_OEM_2:
        case VK_OEM_3:
        case VK_OEM_4:
        case VK_OEM_5:
        case VK_OEM_6:
        case VK_OEM_7:
        case VK_OEM_8:
        case VK_OEM_102:
            return true;
        default:
            return false;
    }
}

bool is_paging_key(const Key& key) {
    return key.kind == LEXORA_PREVIOUS || key.kind == LEXORA_NEXT;
}

Key map_key(WPARAM key) {
    const auto down = [](int vk) { return GetKeyState(vk) < 0; };
    if (down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN)) return {};
    if (down(VK_CONTROL)) {
        return key == VK_SPACE && !down(VK_SHIFT) ? Key{LEXORA_TOGGLE, 0} : Key{};
    }
    if (down(VK_SHIFT)) return {};
    if (key >= 'A' && key <= 'Z') {
        if ((GetKeyState(VK_CAPITAL) & 1) != 0) return {};
        return {LEXORA_LETTER, static_cast<uint32_t>(key - 'A' + 'a')};
    }
    if (key >= '1' && key <= '5') return {LEXORA_CHOOSE, static_cast<uint32_t>(key - '1')};
    switch (key) {
        case VK_OEM_7: return {LEXORA_LETTER, '\''};
        case VK_BACK: return {LEXORA_BACKSPACE, 0};
        case VK_ESCAPE: return {LEXORA_ESCAPE, 0};
        case VK_SPACE: return {LEXORA_SPACE, 0};
        case VK_RETURN: return {LEXORA_ENTER, 0};
        case VK_PRIOR:
        case VK_UP:
        case VK_LEFT: return {LEXORA_PREVIOUS, 0};
        case VK_NEXT:
        case VK_DOWN:
        case VK_RIGHT: return {LEXORA_NEXT, 0};
        default: return {};
    }
}

std::wstring read_text(const DesktopApi& api, uint64_t session, uint32_t kind, uint32_t index = 0) {
    uint32_t count = 0;
    if (api.lexora_text(session, kind, index, nullptr, 0, &count) != LEXORA_BUFFER) return {};
    std::string text(count, '\0');
    if (api.lexora_text(session, kind, index, reinterpret_cast<uint8_t*>(text.data()),
                    count, &count) != LEXORA_OK) return {};
    return from_utf8(text);
}

class Edit final : public ITfEditSession {
public:
    explicit Edit(std::function<HRESULT(TfEditCookie)> fn) : fn_(std::move(fn)) { ++g_objects; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** out) override {
        if (!out) return E_POINTER;
        *out = nullptr;
        if (iid != IID_IUnknown && iid != __uuidof(ITfEditSession)) return E_NOINTERFACE;
        *out = static_cast<ITfEditSession*>(this);
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++refs_; }
    ULONG STDMETHODCALLTYPE Release() override {
        const ULONG count = --refs_;
        if (!count) delete this;
        return count;
    }
    HRESULT STDMETHODCALLTYPE DoEditSession(TfEditCookie cookie) override {
        try { return fn_(cookie); } catch (...) { return E_FAIL; }
    }
private:
    ~Edit() { --g_objects; }
    std::atomic<ULONG> refs_{1};
    std::function<HRESULT(TfEditCookie)> fn_;
};

HRESULT request(ITfContext* context, TfClientId client, DWORD flags,
                std::function<HRESULT(TfEditCookie)> fn) {
    ComPtr<ITfEditSession> edit;
    edit.Attach(new (std::nothrow) Edit(std::move(fn)));
    if (!edit) return E_OUTOFMEMORY;
    HRESULT result = E_FAIL;
    const auto hr = context->RequestEditSession(client, edit.Get(), flags, &result);
    return FAILED(hr) ? hr : result;
}

bool input_disabled(ITfContext* context) {
    ComPtr<ITfCompartmentMgr> mgr;
    ComPtr<ITfCompartment> compartment;
    if (FAILED(context->QueryInterface(IID_PPV_ARGS(&mgr))) ||
        FAILED(mgr->GetCompartment(GUID_COMPARTMENT_KEYBOARD_DISABLED, &compartment))) return false;
    VARIANT value{};
    const bool disabled = SUCCEEDED(compartment->GetValue(&value)) &&
                          value.vt == VT_I4 && value.lVal != 0;
    VariantClear(&value);
    return disabled;
}

ComPtr<ITfRange> selection(ITfContext* context, TfEditCookie ec) {
    TF_SELECTION selection{};
    ULONG count = 0;
    ComPtr<ITfRange> range;
    if (SUCCEEDED(context->GetSelection(ec, TF_DEFAULT_SELECTION, 1, &selection, &count)) && count)
        range.Attach(selection.range);
    return range;
}

bool is_password_scope(InputScope scope) {
    switch (scope) {
        case IS_PASSWORD:
        case IS_NUMERIC_PASSWORD:
        case IS_NUMERIC_PIN:
        case IS_ALPHANUMERIC_PIN:
        case IS_ALPHANUMERIC_PIN_SET:
            return true;
        default:
            return false;
    }
}

// `password` is set only when the app marks the field as a password or PIN box;
// such fields are always treated as sensitive.
uint32_t input_scope(ITfContext* context, TfEditCookie ec, bool* password = nullptr) {
    if (password) *password = false;
    if (input_disabled(context)) return LEXORA_SENSITIVE;
    ComPtr<ITfReadOnlyProperty> property;
    auto range = selection(context, ec);
    if (!range || FAILED(context->GetAppProperty(GUID_PROP_INPUTSCOPE, &property)))
        return LEXORA_UNKNOWN;
    VARIANT value{};
    ComPtr<ITfInputScope> scopes;
    if (SUCCEEDED(property->GetValue(ec, range.Get(), &value)) &&
        value.vt == VT_UNKNOWN && value.punkVal)
        value.punkVal->QueryInterface(IID_PPV_ARGS(&scopes));
    VariantClear(&value);
    if (!scopes) return LEXORA_UNKNOWN;
    InputScope* list = nullptr;
    UINT count = 0;
    bool saw_text = false;
    bool saw_no_learn = false;
    bool saw_sensitive = false;
    if (SUCCEEDED(scopes->GetInputScopes(&list, &count)) && list) {
        for (UINT i = 0; i < count; ++i) {
            switch (list[i]) {
                case IS_DEFAULT:
                case IS_TEXT:
                case IS_CHINESE_HALFWIDTH:
                case IS_CHINESE_FULLWIDTH:
                    saw_text = true;
                    break;
                case IS_SEARCH:
                case IS_SEARCH_INCREMENTAL:
                case IS_CHAT:
                case IS_CHAT_WITHOUT_EMOJI:
                case IS_PRIVATE:
                    saw_no_learn = true;
                    break;
                default:
                    saw_sensitive = true;
                    if (password && is_password_scope(list[i])) *password = true;
                    break;
            }
            if (saw_sensitive) break;
        }
    }
    CoTaskMemFree(list);
    if (saw_sensitive) return LEXORA_SENSITIVE;
    return (saw_text && !saw_no_learn) ? LEXORA_TEXT_FIELD : LEXORA_UNKNOWN;
}

HRESULT clear_composition(ITfComposition* composition, TfEditCookie ec) {
    ComPtr<ITfRange> range;
    const auto hr = composition->GetRange(&range);
    if (SUCCEEDED(hr) && range) range->SetText(ec, 0, L"", 0);
    return composition->EndComposition(ec);
}

class Tip final : public ITfTextInputProcessorEx, public ITfKeyEventSink,
                  public ITfCompositionSink, public ITfThreadMgrEventSink,
                  public ITfTextLayoutSink {
public:
    Tip() { ++g_objects; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** out) override {
        if (!out) return E_POINTER;
        *out = nullptr;
        if (iid == IID_IUnknown || iid == __uuidof(ITfTextInputProcessor) ||
            iid == __uuidof(ITfTextInputProcessorEx))
            *out = static_cast<ITfTextInputProcessorEx*>(this);
        else if (iid == __uuidof(ITfKeyEventSink)) *out = static_cast<ITfKeyEventSink*>(this);
        else if (iid == __uuidof(ITfCompositionSink)) *out = static_cast<ITfCompositionSink*>(this);
        else if (iid == __uuidof(ITfThreadMgrEventSink)) *out = static_cast<ITfThreadMgrEventSink*>(this);
        else if (iid == __uuidof(ITfTextLayoutSink)) *out = static_cast<ITfTextLayoutSink*>(this);
        else return E_NOINTERFACE;
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++refs_; }
    ULONG STDMETHODCALLTYPE Release() override {
        const ULONG count = --refs_;
        if (!count) delete this;
        return count;
    }

    HRESULT STDMETHODCALLTYPE Activate(ITfThreadMgr* mgr, TfClientId client) override {
        return ActivateEx(mgr, client, 0);
    }
    HRESULT STDMETHODCALLTYPE ActivateEx(ITfThreadMgr* mgr, TfClientId client, DWORD flags) override {
        if (!mgr) return E_INVALIDARG;
        // UI-less, secure, and COM-less host modes need a separate adapter.
        if (flags & (TF_TMF_UIELEMENTENABLEDONLY | TF_TMF_SECUREMODE | TF_TMF_COMLESS))
            return E_NOTIMPL;
        if (session_) return E_UNEXPECTED;
        try {
            auto path = module_path(g_module);
            if (path.empty()) return E_FAIL;
            path.resize(path.find_last_of(L"\\/") + 1);
            const auto assets = to_utf8(path + L"rime");
            if (!api_.load(path) ||
                api_.lexora_open(reinterpret_cast<const uint8_t*>(assets.data()),
                            static_cast<uint32_t>(assets.size()), &session_) != LEXORA_OK)
                return E_FAIL;
            client_ = client;
            mgr_ = mgr;
            auto hr = mgr_->QueryInterface(IID_PPV_ARGS(&keys_));
            if (SUCCEEDED(hr)) {
                hr = keys_->AdviseKeyEventSink(client_, this, TRUE);
                keys_advised_ = SUCCEEDED(hr);
            }
            if (SUCCEEDED(hr)) hr = mgr_->QueryInterface(IID_PPV_ARGS(&source_));
            if (SUCCEEDED(hr)) {
                hr = source_->AdviseSink(__uuidof(ITfThreadMgrEventSink),
                                         static_cast<ITfThreadMgrEventSink*>(this), &cookie_);
            }
            if (FAILED(hr)) {
                Deactivate();
                return hr;
            }
            add_langbar_button();
            clear_generation_ = read_setting(L"ClearGeneration");
            private_ = read_setting(L"Private") != 0;
            hydrate_learned_if_needed();
            return hr;
        } catch (...) {
            Deactivate();
            return E_FAIL;
        }
    }
    HRESULT STDMETHODCALLTYPE Deactivate() override {
        confirm_pending_learn();
        cancel_focus();
        if (langbar_items_ && langbar_) langbar_items_->RemoveItem(langbar_.Get());
        langbar_items_.Reset();
        langbar_.Reset();
        if (source_ && cookie_ != TF_INVALID_COOKIE) source_->UnadviseSink(cookie_);
        if (keys_ && keys_advised_) keys_->UnadviseKeyEventSink(client_);
        cookie_ = TF_INVALID_COOKIE;
        keys_advised_ = false;
        source_.Reset();
        keys_.Reset();
        mgr_.Reset();
        if (session_) api_.lexora_close(std::exchange(session_, 0));
        return S_OK;
    }

    HRESULT STDMETHODCALLTYPE OnSetFocus(BOOL foreground) override {
        if (!foreground) {
            confirm_pending_learn();
            cancel_focus();
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnTestKeyDown(ITfContext* context, WPARAM vk, LPARAM, BOOL* eaten) override {
        if (!eaten) return E_POINTER;
        *eaten = FALSE;
        if (!session_ || !context) return S_OK;
        if (pending_learn_.active && !composition_) {
            observe_post_commit_key(vk);
        }
        if (input_disabled(context)) {
            *eaten = composition_ != nullptr;
            return S_OK;
        }
        const auto key = map_key(vk);
        if (key.kind) {
            *eaten = api_.lexora_would_handle(session_, key.kind, key.value) > 0 ||
                     (composition_ != nullptr && is_paging_key(key));
        } else if (composition_ && !is_modifier_key(vk)) {
            // Let OnKeyDown clear the active composition before the host receives the key.
            *eaten = TRUE;
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnKeyDown(ITfContext* context, WPARAM vk, LPARAM, BOOL* eaten) override {
        if (!eaten) return E_POINTER;
        *eaten = FALSE;
        if (!session_ || !context) return S_OK;
        const auto key = map_key(vk);
        if (!key.kind && !composition_) return S_OK;
        try {
            BOOL accepted = FALSE;
            auto hr = request(context, client_, TF_ES_SYNC | TF_ES_READWRITE,
                              [&](TfEditCookie ec) { return edit_key(context, ec, vk, key, &accepted); });
            if (SUCCEEDED(hr)) *eaten = accepted;
        } catch (...) {
            cancel_focus();
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnTestKeyUp(ITfContext*, WPARAM, LPARAM, BOOL* eaten) override {
        if (!eaten) return E_POINTER;
        *eaten = FALSE;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnKeyUp(ITfContext* context, WPARAM key, LPARAM lparam, BOOL* eaten) override {
        return OnTestKeyUp(context, key, lparam, eaten);
    }
    HRESULT STDMETHODCALLTYPE OnPreservedKey(ITfContext*, REFGUID, BOOL* eaten) override {
        if (!eaten) return E_POINTER;
        *eaten = FALSE;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnCompositionTerminated(TfEditCookie, ITfComposition* comp) override {
        if (composition_.Get() == comp) {
            unadvise_layout();
            composition_.Reset();
            context_.Reset();
            api_.lexora_reset(session_);
            hide();
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnInitDocumentMgr(ITfDocumentMgr*) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE OnUninitDocumentMgr(ITfDocumentMgr*) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE OnSetFocus(ITfDocumentMgr* focus, ITfDocumentMgr*) override {
        confirm_pending_learn();
        cancel_focus();
        probe_focus_scope(focus);
        // Pick up a taskbar theme change the next time focus moves.
        if (langbar_) langbar_->refresh();
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnPushContext(ITfContext*) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE OnPopContext(ITfContext* context) override {
        if (context_.Get() == context) cancel_focus();
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnLayoutChange(ITfContext* context, TfLayoutCode lcode,
                                             ITfContextView* view) override {
        if (lcode == TF_LC_CHANGE && context && view && composition_ &&
            context_.Get() == context && popup_.has_content()) {
            try {
                ComPtr<ITfTextInputProcessorEx> guard(this);
                ComPtr<ITfContext> target(context);
                request(context, client_, TF_ES_ASYNC | TF_ES_READ,
                        [this, guard, target](TfEditCookie ec) {
                            if (composition_ && context_.Get() == target.Get() && popup_.has_content()) {
                                RECT caret{};
                                if (resolve_caret(target.Get(), ec, caret)) {
                                    popup_.reposition(caret, MonitorFromRect(&caret, MONITOR_DEFAULTTONEAREST));
                                }
                            }
                            return S_OK;
                        });
            } catch (...) {}
        }
        return S_OK;
    }

private:
    ~Tip() {
        unadvise_layout();
        popup_.destroy();
        hint_.destroy();
        if (session_) api_.lexora_close(session_);
        --g_objects;
    }

    // The taskbar input indicator shows this button's icon. Without it the
    // indicator falls back to the colour profile icon, so a failure here is
    // not a reason to refuse activation.
    void add_langbar_button() noexcept {
        ComPtr<ITfLangBarItemMgr> items;
        if (FAILED(mgr_->QueryInterface(IID_PPV_ARGS(&items)))) return;
        ComPtr<lexora_langbar::Button> button;
        button.Attach(new (std::nothrow) lexora_langbar::Button);
        if (!button || FAILED(items->AddItem(button.Get()))) return;
        langbar_items_ = std::move(items);
        langbar_ = std::move(button);
    }

    void advise_layout(ITfContext* context) noexcept {
        unadvise_layout();
        if (!context) return;
        ComPtr<ITfSource> source;
        DWORD cookie = TF_INVALID_COOKIE;
        if (SUCCEEDED(context->QueryInterface(IID_PPV_ARGS(&source))) &&
            SUCCEEDED(source->AdviseSink(__uuidof(ITfTextLayoutSink),
                                         static_cast<ITfTextLayoutSink*>(this), &cookie))) {
            layout_source_ = std::move(source);
            layout_cookie_ = cookie;
        }
    }

    void unadvise_layout() noexcept {
        if (layout_source_ && layout_cookie_ != TF_INVALID_COOKIE) {
            layout_source_->UnadviseSink(layout_cookie_);
        }
        layout_cookie_ = TF_INVALID_COOKIE;
        layout_source_.Reset();
    }

    void probe_focus_scope(ITfDocumentMgr* focus) noexcept {
        if (!focus || !session_) return;
        ComPtr<ITfContext> top;
        if (FAILED(focus->GetTop(&top)) || !top) return;
        if (input_disabled(top.Get())) {
            scope_ = LEXORA_SENSITIVE;
            api_.lexora_set_scope(session_, scope_);
            return;
        }
        try {
            ComPtr<ITfTextInputProcessorEx> guard(this);
            request(top.Get(), client_, TF_ES_ASYNC | TF_ES_READ,
                    [this, guard, top](TfEditCookie ec) {
                        if (!session_ || composition_) return S_OK;
                        bool password = false;
                        scope_ = input_scope(top.Get(), ec, &password);
                        api_.lexora_set_scope(session_, scope_);
                        note_password_field(top.Get(), ec, password);
                        return S_OK;
                    });
        } catch (...) {}
    }

    void hide() {
        has_caret_ = false;
        raw_code_.clear();
        segment_selected_ = false;
        popup_.hide();
    }

    void cancel_focus() noexcept {
        if (session_) api_.lexora_reset(session_);
        scope_ = LEXORA_UNKNOWN;
        in_password_ = false;
        hint_.hide();
        if (session_) api_.lexora_set_scope(session_, scope_);
        unadvise_layout();
        hide();
        auto composition = std::move(composition_);
        auto context = std::move(context_);
        if (composition && context) {
            try {
                request(context.Get(), client_, TF_ES_ASYNC | TF_ES_READWRITE,
                        [composition](TfEditCookie ec) { return clear_composition(composition.Get(), ec); });
            } catch (...) {}
        }
    }

    void clear_here(TfEditCookie ec) {
        unadvise_layout();
        hide();
        auto composition = std::move(composition_);
        context_.Reset();
        if (composition) clear_composition(composition.Get(), ec);
    }

    void discard_pending_learn() noexcept {
        pending_learn_ = {};
    }

    void seed_session_entry(const std::wstring& code, const std::wstring& word, uint32_t delta) noexcept {
        if (!session_ || !api_.lexora_record_learned || delta == 0) return;
        const std::string c = to_utf8(code);
        const std::string w = to_utf8(word);
        if (c.empty() || w.empty()) return;
        api_.lexora_record_learned(session_, reinterpret_cast<const uint8_t*>(c.data()),
                                   static_cast<uint32_t>(c.size()),
                                   reinterpret_cast<const uint8_t*>(w.data()),
                                   static_cast<uint32_t>(w.size()), delta);
    }

    void hydrate_learned_if_needed() noexcept {
        if (hydrated_ || !session_ || !api_.lexora_record_learned) return;
        if (read_setting(L"Learning") == 0 || read_setting(L"Private") != 0) return;
        try {
            const auto summary = lexora_learning::load_summary();
            for (const auto& entry : summary.entries) {
                seed_session_entry(entry.code, entry.word, entry.count);
            }
            hydrated_ = true;
        } catch (...) {}
    }

    void queue_pending_learn(const std::wstring& code, const std::wstring& word) noexcept {
        if (!lexora_learning::is_learnable_word(word)) return;
        const std::wstring norm_word = lexora_learning::normalize_word(word);
        const std::wstring norm_code =
            lexora_learning::is_learnable_english(norm_word) ? norm_word : lexora_learning::compact_code(code);
        if (norm_code.empty()) return;
        pending_learn_.active = true;
        pending_learn_.code = norm_code;
        pending_learn_.word = norm_word;
        pending_learn_.extra_spaces = 0;
        pending_learn_.cursor_moved = false;
        pending_learn_.selected_all = false;
    }

    void confirm_pending_learn() noexcept {
        if (!pending_learn_.active) return;
        auto item = std::move(pending_learn_);
        pending_learn_ = {};
        if (item.selected_all) return;
        if (read_setting(L"Learning") == 0 || read_setting(L"Private") != 0) return;
        if (read_setting(L"ClearGeneration") != clear_generation_) return;
        try {
            seed_session_entry(item.code, item.word, 1);
            lexora_learning::record_word(item.code, item.word);
        } catch (...) {}
    }

    // Watches keystrokes right after a commit: if the user immediately deletes or
    // undoes the word (Backspace, Delete, Ctrl+Z, Ctrl+X, or Ctrl+A + overwrite),
    // discard it so typos and wrong picks are never learned.
    void observe_post_commit_key(WPARAM vk) noexcept {
        if (!pending_learn_.active || is_modifier_key(vk)) return;
        const bool ctrl = GetKeyState(VK_CONTROL) < 0;
        const bool alt = GetKeyState(VK_MENU) < 0;
        if (pending_learn_.selected_all) {
            discard_pending_learn();
            return;
        }
        if (vk == VK_BACK) {
            if (pending_learn_.extra_spaces > 0 && !pending_learn_.cursor_moved) {
                --pending_learn_.extra_spaces;
            } else {
                discard_pending_learn();
            }
            return;
        }
        if (vk == VK_DELETE || (ctrl && (vk == 'Z' || vk == 'X'))) {
            discard_pending_learn();
            return;
        }
        if (ctrl && vk == 'A') {
            pending_learn_.selected_all = true;
            return;
        }
        if (vk == VK_LEFT || vk == VK_HOME) {
            pending_learn_.cursor_moved = true;
            return;
        }
        if (vk == VK_SPACE && !ctrl && !alt) {
            if (pending_learn_.extra_spaces < 1 && !pending_learn_.cursor_moved) {
                ++pending_learn_.extra_spaces;
            } else {
                confirm_pending_learn();
            }
            return;
        }
        confirm_pending_learn();
    }

    void commit_for_english_punctuation(ITfContext* context, TfEditCookie ec, bool learning) {
        std::wstring committed;
        int steps = 0;
        for (int step = 0; step < 8; ++step) {
            lexora_state state{};
            if (api_.lexora_event(session_, LEXORA_SPACE, 0, &state) != LEXORA_OK) break;
            steps = step + 1;
            if (state.flags & LEXORA_HAS_COMMIT) {
                committed = read_text(api_, session_, LEXORA_COMMIT);
                break;
            }
            if (!(state.flags & LEXORA_COMPOSING)) break;
        }
        const bool should_log = learning && !private_ && scope_ == LEXORA_TEXT_FIELD &&
                                !segment_selected_ && steps == 1 && !raw_code_.empty() &&
                                lexora_learning::is_learnable_word(committed);
        const std::wstring learned_code = should_log ? raw_code_ : std::wstring{};
        if (!committed.empty() && SUCCEEDED(replace(context, ec, committed))) {
            unadvise_layout();
            auto composition = std::move(composition_);
            context_.Reset();
            if (composition) composition->EndComposition(ec);
            hide();
            if (should_log && api_.lexora_record_learned) {
                api_.lexora_finish_commit(session_, 0);
                queue_pending_learn(learned_code, committed);
            } else {
                api_.lexora_finish_commit(session_, 1);
                if (should_log) lexora_learning::record_word(learned_code, committed);
            }
        } else {
            api_.lexora_finish_commit(session_, 0);
            api_.lexora_reset(session_);
            clear_here(ec);
        }
    }

    HRESULT edit_key(ITfContext* context, TfEditCookie ec, WPARAM vk, Key key, BOOL* eaten) {
        if (context_ && context_.Get() != context) cancel_focus();
        bool password = false;
        const auto field = input_scope(context, ec, &password);
        note_password_field(context, ec, password);
        const bool privacy = read_setting(L"Private") != 0;
        const DWORD clear = read_setting(L"ClearGeneration");
        if (field != scope_ || privacy != private_ || clear != clear_generation_) {
            if (privacy || clear != clear_generation_) discard_pending_learn();
            clear_here(ec);
        }
        if (clear != clear_generation_) {
            api_.lexora_clear_learning(session_);
            hydrated_ = false;
        }
        clear_generation_ = clear;
        scope_ = field;
        private_ = privacy;
        const bool learning = read_setting(L"Learning") != 0;
        if (!learning) discard_pending_learn();
        api_.lexora_set_scope(session_, scope_);
        api_.lexora_option(session_, LEXORA_PRIVATE, private_);
        api_.lexora_option(session_, LEXORA_LEARNING, learning);
        hydrate_learned_if_needed();
        if (!key.kind || field == LEXORA_SENSITIVE) {
            if (composition_) {
                if (!key.kind && field != LEXORA_SENSITIVE && is_english_punctuation_key(vk)) {
                    // Commit current top candidate, then let host receive pure ASCII English punctuation.
                    commit_for_english_punctuation(context, ec, learning);
                } else {
                    api_.lexora_reset(session_);
                    clear_here(ec);
                }
            }
            return S_OK;
        }
        lexora_state state{};
        if (api_.lexora_event(session_, key.kind, key.value, &state) != LEXORA_OK) {
            clear_here(ec);
            return S_OK;
        }
        if (!(state.flags & LEXORA_HANDLED)) {
            if (composition_ && is_paging_key(key)) {
                // Already on the first or last page: keep the composition open cleanly.
                *eaten = TRUE;
                return S_OK;
            }
            if (composition_) {
                api_.lexora_reset(session_);
                clear_here(ec);
            }
            return S_OK;
        }
        if (key.kind == LEXORA_LETTER) {
            if (key.value >= 'a' && key.value <= 'z' && raw_code_.size() < lexora_learning::kMaxFieldBytes) {
                raw_code_.push_back(static_cast<wchar_t>(key.value));
            }
        } else if (key.kind == LEXORA_BACKSPACE) {
            if (!raw_code_.empty()) raw_code_.pop_back();
            segment_selected_ = false;
        }
        if (state.flags & LEXORA_HAS_COMMIT) {
            const auto text = read_text(api_, session_, LEXORA_COMMIT);
            const bool cjk_pick = (key.kind == LEXORA_SPACE || key.kind == LEXORA_CHOOSE) &&
                                  !raw_code_.empty() && lexora_learning::is_learnable_cjk(text);
            const bool eng_pick = (key.kind == LEXORA_ENTER || key.kind == LEXORA_SPACE ||
                                   key.kind == LEXORA_CHOOSE) &&
                                  lexora_learning::is_learnable_english(text);
            const bool should_log = learning && !private_ && scope_ == LEXORA_TEXT_FIELD &&
                                    !segment_selected_ && (cjk_pick || eng_pick);
            const std::wstring learned_code = should_log ? (eng_pick ? text : raw_code_) : std::wstring{};
            const auto hr = text.empty() ? E_FAIL : replace(context, ec, text);
            if (SUCCEEDED(hr)) {
                unadvise_layout();
                auto composition = std::move(composition_);
                context_.Reset();
                if (composition) composition->EndComposition(ec);
                hide();
                if (should_log && api_.lexora_record_learned) {
                    // Defer learning until post-commit keys confirm the user didn't delete it.
                    api_.lexora_finish_commit(session_, 0);
                    queue_pending_learn(learned_code, text);
                } else {
                    api_.lexora_finish_commit(session_, 1);
                    if (should_log) lexora_learning::record_word(learned_code, text);
                }
                *eaten = TRUE;
            } else {
                api_.lexora_finish_commit(session_, 0);
                clear_here(ec);
            }
        } else if (state.flags & LEXORA_COMPOSING) {
            if (key.kind == LEXORA_SPACE || key.kind == LEXORA_CHOOSE) segment_selected_ = true;
            const auto text = read_text(api_, session_, LEXORA_PREEDIT);
            if (text.empty() || FAILED(replace(context, ec, text))) {
                api_.lexora_reset(session_);
                clear_here(ec);
                return S_OK;
            }
            show_candidates(context, ec, state, text);
            *eaten = TRUE;
        } else {
            clear_here(ec);
            *eaten = TRUE;
        }
        if (key.kind == LEXORA_TOGGLE && read_setting(L"ModeHint") != 0) {
            RECT caret{};
            if (selection_rect(context, ec, caret)) {
                hint_.show_mode((state.flags & LEXORA_CHINESE) != 0, caret, read_setting(L"Theme"));
            }
        }
        return S_OK;
    }

    // Screen rectangle of the insertion point, for hints shown outside a composition.
    static bool selection_rect(ITfContext* context, TfEditCookie ec, RECT& out) {
        ComPtr<ITfContextView> view;
        auto range = selection(context, ec);
        if (!range || FAILED(context->GetActiveView(&view)) || !view) return false;
        BOOL clipped = FALSE;
        RECT rc{};
        if (SUCCEEDED(range->Collapse(ec, TF_ANCHOR_END)) &&
            SUCCEEDED(view->GetTextExt(ec, range.Get(), &rc, &clipped)) && !clipped &&
            (rc.right > rc.left || rc.bottom > rc.top)) {
            out = rc;
            return true;
        }
        return false;
    }

    // Shows "安全输入框" once when focus lands in a field the app marks as a
    // password or PIN box. Nothing typed there is composed or recorded.
    void note_password_field(ITfContext* context, TfEditCookie ec, bool password) {
        if (!password) {
            in_password_ = false;
            return;
        }
        if (in_password_) return;
        in_password_ = true;
        RECT caret{};
        if (selection_rect(context, ec, caret)) {
            hint_.show_notice(L"安全输入框 · 已暂停中文，直接输入英文", caret, read_setting(L"Theme"));
        }
    }

    HRESULT replace(ITfContext* context, TfEditCookie ec, const std::wstring& text) {
        if (!composition_) {
            ComPtr<ITfContextComposition> owner;
            if (FAILED(context->QueryInterface(IID_PPV_ARGS(&owner)))) return E_NOINTERFACE;
            auto at = selection(context, ec);
            if (!at) return E_FAIL;
            // Keep the host's selected content intact when a composition is cancelled.
            if (FAILED(at->Collapse(ec, TF_ANCHOR_END))) return E_FAIL;
            auto hr = owner->StartComposition(ec, at.Get(), this, &composition_);
            if (FAILED(hr) || !composition_) return E_FAIL;
            context_ = context;
            advise_layout(context);
        }
        ComPtr<ITfRange> range;
        auto hr = composition_->GetRange(&range);
        if (FAILED(hr)) return hr;
        hr = range->SetText(ec, 0, text.data(), static_cast<LONG>(text.size()));
        if (FAILED(hr)) return hr;
        if (SUCCEEDED(range->Collapse(ec, TF_ANCHOR_END))) {
            TF_SELECTION cursor{};
            cursor.range = range.Get();
            cursor.style.ase = TF_AE_NONE;
            context->SetSelection(ec, 1, &cursor);
        }
        return S_OK;
    }

    bool resolve_caret(ITfContext* context, TfEditCookie ec, RECT& caret) {
        ComPtr<ITfContextView> view;
        ComPtr<ITfRange> range;
        if (FAILED(context->GetActiveView(&view)) || FAILED(composition_->GetRange(&range)))
            return has_caret_ ? (caret = last_caret_, true) : false;

        // Anchor to the start of the active composition on a single line so the popup
        // stays horizontally steady while typing; fall back to the end if it wraps to
        // a new line.
        BOOL start_clipped = FALSE;
        RECT start_rc{};
        ComPtr<ITfRange> start_range;
        const bool have_start = SUCCEEDED(range->Clone(&start_range)) &&
                                SUCCEEDED(start_range->Collapse(ec, TF_ANCHOR_START)) &&
                                SUCCEEDED(view->GetTextExt(ec, start_range.Get(), &start_rc, &start_clipped)) &&
                                !start_clipped;

        BOOL end_clipped = FALSE;
        RECT end_rc{};
        ComPtr<ITfRange> end_range;
        const bool have_end = SUCCEEDED(range->Clone(&end_range)) &&
                              SUCCEEDED(end_range->Collapse(ec, TF_ANCHOR_END)) &&
                              SUCCEEDED(view->GetTextExt(ec, end_range.Get(), &end_rc, &end_clipped)) &&
                              !end_clipped;

        if (have_start && have_end) {
            caret = (end_rc.top >= start_rc.bottom) ? end_rc : start_rc;
            last_caret_ = caret;
            has_caret_ = true;
            return true;
        }
        if (have_start) {
            caret = start_rc;
            last_caret_ = caret;
            has_caret_ = true;
            return true;
        }
        if (have_end) {
            caret = end_rc;
            last_caret_ = caret;
            has_caret_ = true;
            return true;
        }
        BOOL clipped = FALSE;
        if (SUCCEEDED(view->GetTextExt(ec, range.Get(), &caret, &clipped)) && !clipped) {
            last_caret_ = caret;
            has_caret_ = true;
            return true;
        }
        if (has_caret_) {
            caret = last_caret_;
            return true;
        }
        RECT screen{};
        if (SUCCEEDED(view->GetScreenExt(&screen)) && screen.right > screen.left &&
            screen.bottom > screen.top) {
            caret = {screen.left, screen.top, screen.left, screen.top};
            return true;
        }
        return false;
    }

    void show_candidates(ITfContext* context, TfEditCookie ec, const lexora_state& state,
                         const std::wstring& preedit) {
        if (!state.candidate_count || !composition_) {
            hide();
            return;
        }
        RECT caret{};
        if (!resolve_caret(context, ec, caret)) return;
        lexora_ui::CandidateModel model{};
        model.preedit = preedit;
        model.page = state.page;
        model.has_prev = api_.lexora_would_handle(session_, LEXORA_PREVIOUS, 0) > 0;
        model.has_next = api_.lexora_would_handle(session_, LEXORA_NEXT, 0) > 0;
        model.is_private = private_;
        model.vertical = read_setting(L"Layout") == 1;
        model.theme = read_setting(L"Theme");
        model.key_hint = read_setting(L"KeyHintOff") == 0;
        switch (read_setting(L"FontScale")) {
            case 1: model.font_percent = 90; break;
            case 2: model.font_percent = 120; break;
            default: model.font_percent = 100; break;
        }
        model.candidates.reserve(state.candidate_count);
        for (uint32_t i = 0; i < state.candidate_count; ++i) {
            model.candidates.push_back(read_text(api_, session_, LEXORA_CANDIDATE, i));
        }
        popup_.update(model, caret, MonitorFromRect(&caret, MONITOR_DEFAULTTONEAREST));
    }

    std::atomic<ULONG> refs_{1};
    TfClientId client_ = TF_CLIENTID_NULL;
    DWORD cookie_ = TF_INVALID_COOKIE;
    DWORD layout_cookie_ = TF_INVALID_COOKIE;
    ComPtr<ITfThreadMgr> mgr_;
    ComPtr<ITfKeystrokeMgr> keys_;
    ComPtr<ITfSource> source_;
    ComPtr<ITfSource> layout_source_;
    ComPtr<ITfContext> context_;
    ComPtr<ITfComposition> composition_;
    ComPtr<ITfLangBarItemMgr> langbar_items_;
    ComPtr<lexora_langbar::Button> langbar_;
    lexora_ui::CandidateWindow popup_;
    lexora_ui::HintWindow hint_;
    RECT last_caret_{};
    bool has_caret_ = false;
    DesktopApi api_;
    uint64_t session_ = 0;
    uint32_t scope_ = LEXORA_UNKNOWN;
    bool keys_advised_ = false;
    struct PendingLearn {
        bool active = false;
        std::wstring code;
        std::wstring word;
        int extra_spaces = 0;
        bool cursor_moved = false;
        bool selected_all = false;
    };

    bool private_ = false;
    bool in_password_ = false;
    bool segment_selected_ = false;
    bool hydrated_ = false;
    std::wstring raw_code_;
    PendingLearn pending_learn_;
    DWORD clear_generation_ = 0;
};
}  // namespace

HRESULT create_tip(REFIID iid, void** out) {
    if (!out) return E_POINTER;
    *out = nullptr;
    auto* tip = new (std::nothrow) Tip;
    if (!tip) return E_OUTOFMEMORY;
    const auto hr = tip->QueryInterface(iid, out);
    tip->Release();
    return hr;
}
