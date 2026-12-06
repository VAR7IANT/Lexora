#include "common.h"
#include "candidate_window.h"
#include "langbar.h"
#include "learning_log.h"
#include "pending_learning.h"
#include "runtime.h"
#include "version.h"

#include <initguid.h>
#include "learning_scope.h"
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

enum class LearnState { Ready, Disabled, Pending, Confirmed, Unsupported, Cancelled, Unverified, StoreUnavailable };

const wchar_t* learning_label(LearnState state) {
    switch (state) {
        case LearnState::Ready: return L"学习：等待选词";
        case LearnState::Disabled: return L"未学习：学习开关已关";
        case LearnState::Pending: return L"学习：等待同一输入框继续输入";
        case LearnState::Confirmed: return L"学习：已确认并入库";
        case LearnState::Unsupported: return L"未学习：词形不支持";
        case LearnState::Cancelled: return L"未学习：已取消或切换输入框";
        case LearnState::Unverified: return L"未学习：无法核实上屏文本或词边界";
        case LearnState::StoreUnavailable: return L"未学习：本机词库暂不可用";
    }
    return L"";
}

// Give the host its undo/edit keystroke unchanged; only our staged suggestion
// is discarded. Never learn or mutate the store in the TSF key probe.
bool invalidates_pending_learning(WPARAM vk) {
    if (vk == VK_BACK || vk == VK_DELETE || vk == VK_ESCAPE || vk == VK_TAB)
        return true;
    return GetKeyState(VK_CONTROL) < 0 &&
           (vk == 'Z' || vk == 'Y' || vk == 'A' || vk == 'X' || vk == 'V');
}

// Pressing Enter outside a composition (sending a chat message, submitting a
// search, or ending a line) confirms the intact staged word before the host
// receives the keystroke and clears/submits the field.
bool confirms_pending_learning_on_enter(WPARAM vk) {
    return vk == VK_RETURN && GetKeyState(VK_MENU) >= 0 &&
           GetKeyState(VK_LWIN) >= 0 && GetKeyState(VK_RWIN) >= 0;
}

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

using lexora_learning::FieldKind;
using lexora_learning::FieldLearning;

FieldKind input_scope(ITfContext* context, TfEditCookie ec, bool* password = nullptr) {
    if (password) *password = false;
    if (input_disabled(context)) return FieldKind::Sensitive;
    ComPtr<ITfReadOnlyProperty> property;
    auto range = selection(context, ec);
    if (!range) return FieldKind::Unavailable;
    const HRESULT property_hr = context->GetAppProperty(GUID_PROP_INPUTSCOPE, &property);
    const auto property_status = lexora_learning::app_property_status(property_hr, !!property);
    if (property_status == lexora_learning::ScopeRead::Absent) return FieldKind::Unclassified;
    if (property_status != lexora_learning::ScopeRead::Present) return FieldKind::Unavailable;
    VARIANT value{};
    const HRESULT hr = property->GetValue(ec, range.Get(), &value);
    BOOL collapsed = FALSE;
    const bool known_caret = value.vt == VT_EMPTY && SUCCEEDED(range->IsEmpty(ec, &collapsed)) && collapsed;
    const auto value_status = lexora_learning::scope_value_status(hr, value, known_caret);
    ComPtr<ITfInputScope> scopes;
    if (value_status == lexora_learning::ScopeRead::Present)
        value.punkVal->QueryInterface(IID_PPV_ARGS(&scopes));
    VariantClear(&value);
    if (value_status == lexora_learning::ScopeRead::Absent) return FieldKind::Unclassified;
    if (!scopes) return FieldKind::Unavailable;

    InputScope* list = nullptr;
    UINT count = 0;
    lexora_learning::InputScopePolicy policy;
    const HRESULT scope_hr = scopes->GetInputScopes(&list, &count);
    if (SUCCEEDED(scope_hr) && list) {
        for (UINT i = 0; i < count; ++i) policy.add(list[i]);
    }
    const bool invalid = FAILED(scope_hr) || (count != 0 && !list);
    CoTaskMemFree(list);
    if (invalid) return FieldKind::Unavailable;
    if (password) *password = policy.password;
    return policy.kind();
}

FieldLearning read_field_learning(FieldKind kind) {
    const bool extended = read_setting(L"Learning") != 0 &&
                          read_setting(lexora_learning::kExtendedLearningSetting) != 0;
    return lexora_learning::field_learning(kind, extended);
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
            install_dir_ = path;
            clear_generation_ = read_setting(L"ClearGeneration");
            private_ = read_setting(L"Private") != 0;
            load_bundled_model_if_present();
            sync_algorithm_options();
            // Do not decrypt user words until a normal text field starts a real edit.
            learned_revision_.reset();
            return hr;
        } catch (...) {
            Deactivate();
            return E_FAIL;
        }
    }
    HRESULT STDMETHODCALLTYPE Deactivate() override {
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
            cancel_focus();
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnTestKeyDown(ITfContext* context, WPARAM vk, LPARAM, BOOL* eaten) override {
        if (!eaten) return E_POINTER;
        *eaten = FALSE;
        if (!session_ || !context) return S_OK;
        if (input_disabled(context)) {
            shift_tap_armed_ = false;
            *eaten = composition_ != nullptr;
            return S_OK;
        }
        if (vk == VK_SHIFT || vk == VK_LSHIFT || vk == VK_RSHIFT) {
            const auto down = [](int k) { return GetKeyState(k) < 0; };
            if (!down(VK_CONTROL) && !down(VK_MENU) && !down(VK_LWIN) && !down(VK_RWIN) &&
                read_setting(L"ShiftToggleOff") == 0) {
                shift_tap_armed_ = true;
            }
            return S_OK;
        }
        shift_tap_armed_ = false;
        if (pending_learn_.active() &&
            (invalidates_pending_learning(vk) ||
             (!composition_ && confirms_pending_learning_on_enter(vk)))) {
            *eaten = TRUE;  // Request the real event, which passes the key through.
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
        if (vk == VK_SHIFT || vk == VK_LSHIFT || vk == VK_RSHIFT) return S_OK;
        shift_tap_armed_ = false;
        if (pending_learn_.active() && invalidates_pending_learning(vk)) {
            discard_pending_learn();
            if (!composition_) return S_OK;
        }
        if (pending_learn_.active() && !composition_ && confirms_pending_learning_on_enter(vk)) {
            try {
                const auto hr = request(context, client_, TF_ES_SYNC | TF_ES_READ, [&](TfEditCookie ec) {
                    confirm_pending_on_enter(context, ec);
                    return S_OK;
                });
                if (FAILED(hr)) discard_pending_learn();
            } catch (...) {
                discard_pending_learn();
            }
            return S_OK;  // Always pass Enter through to the host unchanged.
        }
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
    HRESULT STDMETHODCALLTYPE OnTestKeyUp(ITfContext* context, WPARAM vk, LPARAM, BOOL* eaten) override {
        if (!eaten) return E_POINTER;
        *eaten = FALSE;
        if (shift_tap_armed_ && (vk == VK_SHIFT || vk == VK_LSHIFT || vk == VK_RSHIFT) &&
            session_ && context && !input_disabled(context) &&
            read_setting(L"ShiftToggleOff") == 0) {
            *eaten = TRUE;
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnKeyUp(ITfContext* context, WPARAM vk, LPARAM, BOOL* eaten) override {
        if (!eaten) return E_POINTER;
        *eaten = FALSE;
        if (!shift_tap_armed_ || (vk != VK_SHIFT && vk != VK_LSHIFT && vk != VK_RSHIFT)) return S_OK;
        shift_tap_armed_ = false;
        if (!session_ || !context || input_disabled(context) || read_setting(L"ShiftToggleOff") != 0)
            return S_OK;
        try {
            BOOL accepted = FALSE;
            const Key toggle_key{LEXORA_TOGGLE, 0};
            auto hr = request(context, client_, TF_ES_SYNC | TF_ES_READWRITE,
                              [&](TfEditCookie ec) { return edit_key(context, ec, vk, toggle_key, &accepted); });
            if (SUCCEEDED(hr)) *eaten = accepted;
        } catch (...) {
            cancel_focus();
        }
        return S_OK;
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
            discard_pending_learn();
            hide();
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnInitDocumentMgr(ITfDocumentMgr*) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE OnUninitDocumentMgr(ITfDocumentMgr*) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE OnSetFocus(ITfDocumentMgr* focus, ITfDocumentMgr*) override {
        cancel_focus();
        probe_focus_scope(focus);
        // Pick up a taskbar theme change the next time focus moves.
        if (langbar_) langbar_->refresh();
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnPushContext(ITfContext*) override {
        discard_pending_learn();
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnPopContext(ITfContext* context) override {
        if (pending_context_.Get() == context) discard_pending_learn();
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
            field_kind_ = FieldKind::Sensitive;
            field_learning_ = FieldLearning::Blocked;
            scope_ = LEXORA_SENSITIVE;
            api_.lexora_set_scope(session_, scope_);
            return;
        }
        try {
            ComPtr<ITfTextInputProcessorEx> guard(this);
            const uint64_t generation = focus_generation_;
            request(top.Get(), client_, TF_ES_ASYNC | TF_ES_READ,
                    [this, guard, top, generation](TfEditCookie ec) {
                        if (!session_ || composition_ || generation != focus_generation_) return S_OK;
                        bool password = false;
                        field_kind_ = input_scope(top.Get(), ec, &password);
                        field_learning_ = read_field_learning(field_kind_);
                        scope_ = lexora_learning::core_scope(field_kind_, field_learning_);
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
        segment_correction_ = false;
        shown_page_ = 0;
        popup_.hide();
    }

    void load_bundled_model_if_present() noexcept {
        if (!session_ || !api_.lexora_load_model || install_dir_.empty()) return;
        try {
            const std::wstring sha_path = install_dir_ + L"models\\lexora-context-lm.sha256";
            const std::wstring model_path = install_dir_ + L"models\\lexora-context-lm.lxmd";
            HANDLE fh = CreateFileW(sha_path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr,
                                    OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
            if (fh == INVALID_HANDLE_VALUE) return;
            char buf[128]{};
            DWORD read_bytes = 0;
            const BOOL ok = ReadFile(fh, buf, sizeof(buf) - 1, &read_bytes, nullptr);
            CloseHandle(fh);
            if (!ok || read_bytes < 64) return;
            std::string sha;
            for (DWORD i = 0; i < read_bytes && sha.size() < 64; ++i) {
                const char ch = buf[i];
                if ((ch >= '0' && ch <= '9') || (ch >= 'a' && ch <= 'f') || (ch >= 'A' && ch <= 'F')) {
                    sha.push_back(ch);
                } else if (!sha.empty()) {
                    break;
                }
            }
            if (sha.size() != 64) return;
            const std::string mp_utf8 = to_utf8(model_path);
            if (mp_utf8.empty()) return;
            // Mandatory 64-hex SHA-256 verification; failure leaves native Rime unaffected.
            api_.lexora_load_model(
                session_,
                reinterpret_cast<const uint8_t*>(mp_utf8.data()),
                static_cast<uint32_t>(mp_utf8.size()),
                reinterpret_cast<const uint8_t*>(sha.data()),
                static_cast<uint32_t>(sha.size()));
        } catch (...) {}
    }

    void sync_algorithm_options() noexcept {
        if (!session_) return;
        const uint32_t intel = read_setting(L"IntelligenceOff") == 0 ? 1u : 0u;
        const uint32_t fuzzy = read_setting(L"FuzzyPinyin") != 0 ? 1u : 0u;
        const uint32_t trad = read_setting(L"Traditional") != 0 ? 1u : 0u;
        const uint32_t nextw = read_setting(L"NextWordOff") == 0 ? 1u : 0u;
        const uint32_t neural = read_setting(L"NeuralModelOff") == 0 ? 1u : 0u;
        const DWORD sp = read_setting(L"Shuangpin");
        api_.lexora_option(session_, LEXORA_INTELLIGENCE, intel);
        api_.lexora_option(session_, LEXORA_FUZZY_PINYIN, fuzzy);
        api_.lexora_option(session_, LEXORA_TRADITIONAL, trad);
        api_.lexora_option(session_, LEXORA_NEXT_WORD, nextw);
        api_.lexora_option(session_, LEXORA_NEURAL_MODEL, neural);
        if (sp != shuangpin_scheme_) {
            shuangpin_scheme_ = sp;
            api_.lexora_option(session_, LEXORA_SHUANGPIN_XIAOHE, sp == 1 ? 1u : 0u);
            api_.lexora_option(session_, LEXORA_SHUANGPIN_MS, sp == 2 ? 1u : 0u);
        }
    }

    void cancel_focus() noexcept {
        ++focus_generation_;
        shift_tap_armed_ = false;
        const bool discarded = pending_learn_.active();
        discard_pending_learn();
        if (!discarded) learn_state_ = LearnState::Ready;
        if (session_) {
            api_.lexora_reset(session_);
            // Always clear volatile short-term context on focus/application switch so
            // App A text can never leak into App B or into a password field.
            if (api_.lexora_set_context) api_.lexora_set_context(session_, nullptr, 0);
        }
        field_kind_ = FieldKind::Unclassified;
        field_learning_ = FieldLearning::Blocked;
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
        discard_pending_learn();
        unadvise_layout();
        hide();
        auto composition = std::move(composition_);
        context_.Reset();
        if (composition) clear_composition(composition.Get(), ec);
    }

    void discard_pending_learn() noexcept {
        if (pending_learn_.active()) learn_state_ = LearnState::Cancelled;
        pending_learn_.discard();
        pending_context_.Reset();
        pending_range_.Reset();
        if (preview_staged_) {
            if (session_ && api_.lexora_cancel_learning_preview)
                api_.lexora_cancel_learning_preview(session_);
            preview_staged_ = false;
        }
    }

    bool seed_session_entry(const lexora_learning::Entry& entry) {
        if (!session_ || !api_.lexora_record_learned_v2 || entry.count == 0) return false;
        const std::string c = to_utf8(entry.code);
        const std::string w = to_utf8(entry.word);
        if (c.empty() || w.empty()) return false;
        return api_.lexora_record_learned_v2(session_, reinterpret_cast<const uint8_t*>(c.data()),
                                             static_cast<uint32_t>(c.size()),
                                             reinterpret_cast<const uint8_t*>(w.data()),
                                             static_cast<uint32_t>(w.size()), entry.count,
                                             entry.last_seen_ms, entry.corrections) == LEXORA_OK;
    }

    void hydrate_learned_if_needed() {
        if (!session_ || !api_.lexora_record_learned_v2 || !api_.lexora_replace_learning_snapshot) return;
        if (scope_ != LEXORA_TEXT_FIELD || private_ || read_setting(L"Learning") == 0) return;
        std::vector<lexora_learning::Entry> entries;
        lexora_learning::StoreRevision revision{};
        const auto loaded = lexora_learning::load_snapshot_since(learned_revision_, entries, revision);
        if (loaded == lexora_learning::SnapshotResult::Unchanged) {
            if (learn_state_ == LearnState::StoreUnavailable) learn_state_ = LearnState::Ready;
            return;
        }
        if (loaded == lexora_learning::SnapshotResult::Corrupt) {
            // A proven invalid store must not keep influencing ranking. Clear
            // only the in-memory durable snapshot; preserve disk and preview.
            if (api_.lexora_replace_learning_snapshot(session_) == LEXORA_OK)
                learned_revision_.reset();
            learn_state_ = LearnState::StoreUnavailable;
            return;
        }
        if (loaded == lexora_learning::SnapshotResult::Unavailable ||
            api_.lexora_replace_learning_snapshot(session_) != LEXORA_OK) {
            learn_state_ = LearnState::StoreUnavailable;
            return;
        }
        learned_revision_.reset();
        for (const auto& entry : entries) {
            if (!seed_session_entry(entry)) {
                api_.lexora_replace_learning_snapshot(session_);
                learn_state_ = LearnState::StoreUnavailable;
                return;
            }
        }
        learned_revision_ = revision;
        if (learn_state_ == LearnState::StoreUnavailable) learn_state_ = LearnState::Ready;
    }

    void queue_pending_learn(ITfContext* context, TfEditCookie ec, const std::wstring& code,
                             const std::wstring& word, bool correction) {
        discard_pending_learn();
        if (!composition_ || !lexora_learning::is_learnable_word(word)) {
            learn_state_ = LearnState::Unsupported;
            return;
        }
        ComPtr<ITfRange> range;
        if (FAILED(composition_->GetRange(&range)) ||
            FAILED(range->SetGravity(ec, TF_GRAVITY_FORWARD, TF_GRAVITY_BACKWARD))) {
            learn_state_ = LearnState::Unverified;
            return;
        }
        const std::wstring norm_word = lexora_learning::normalize_word(word);
        const std::wstring norm_code =
            lexora_learning::is_learnable_english(norm_word) ? norm_word : lexora_learning::compact_code(code);
        if (norm_code.empty() || norm_code.size() > lexora_learning::kMaxFieldBytes) {
            learn_state_ = LearnState::Unsupported;
            return;
        }
        pending_learn_.stage(norm_code, norm_word, correction);
        pending_context_ = context;
        pending_range_ = std::move(range);
        learn_state_ = LearnState::Pending;
    }

    void preview_pending_learn() {
        if (!pending_learn_.active() || !pending_learn_.word().correction ||
            !api_.lexora_preview_learned || !api_.lexora_cancel_learning_preview) return;
        const auto c = to_utf8(pending_learn_.word().code);
        const auto w = to_utf8(pending_learn_.word().text);
        preview_staged_ = api_.lexora_preview_learned(session_,
            reinterpret_cast<const uint8_t*>(c.data()), static_cast<uint32_t>(c.size()),
            reinterpret_cast<const uint8_t*>(w.data()), static_cast<uint32_t>(w.size()), 1) == LEXORA_OK;
    }

    // Called only in a real editing callback starting the next composition.
    // OnTestKeyDown is a repeatable probe and must never confirm learning.
    void confirm_pending_learn(ITfContext* context, TfEditCookie ec) {
        if (!pending_learn_.active()) return;
        auto pending = std::move(pending_learn_);
        auto previous_context = std::move(pending_context_);
        auto range = std::move(pending_range_);
        discard_pending_learn();
        learn_state_ = LearnState::Unverified;
        if (!range || previous_context.Get() != context || scope_ != LEXORA_TEXT_FIELD || private_) return;
        if (read_setting(L"Learning") == 0 || read_setting(L"Private") != 0 ||
            read_field_learning(field_kind_) != field_learning_ ||
            read_setting(L"ClearGeneration") != clear_generation_) return;
        auto caret = selection(context, ec);
        BOOL collapsed = FALSE;
        LONG order = 0;
        if (!caret || FAILED(caret->IsEmpty(ec, &collapsed)) || !collapsed ||
            FAILED(range->CompareEnd(ec, caret.Get(), TF_ANCHOR_START, &order)) || order > 0) return;
        // Read at most the longest valid word plus one character, and at most
        // three boundary characters (enough to reject gaps longer than two).
        // Never fetch surrounding text or history.
        constexpr ULONG kObservedLimit = static_cast<ULONG>(lexora_learning::kMaxEnglishChars + 1);
        wchar_t observed[kObservedLimit]{};
        ULONG length = 0;
        if (FAILED(range->GetText(ec, 0, observed, kObservedLimit, &length))) return;
        ComPtr<ITfRange> suffix;
        if (FAILED(range->Clone(&suffix)) || FAILED(suffix->Collapse(ec, TF_ANCHOR_END)) ||
            FAILED(suffix->ShiftEndToRange(ec, caret.Get(), TF_ANCHOR_START))) return;
        wchar_t boundary[3]{};
        ULONG boundary_length = 0;
        if (FAILED(suffix->GetText(ec, 0, boundary, 3, &boundary_length))) return;
        auto item = pending.confirm(std::wstring_view(observed, length),
                                    std::wstring_view(boundary, boundary_length));
        if (!item) return;

        lexora_learning::RecordResult saved;
        if (!lexora_learning::record_word(item->code, item->text, clear_generation_, item->correction, &saved)) {
            learn_state_ = LearnState::StoreUnavailable;
            return;
        }
        learn_state_ = LearnState::Confirmed;
        if (learned_revision_ && *learned_revision_ == saved.previous && !saved.evicted &&
            saved.revision && seed_session_entry(saved.entry)) {
            learned_revision_ = saved.revision;
        } else {
            // Replacing the durable snapshot is necessary after eviction or a
            // concurrent writer; otherwise an evicted word could still rank.
            hydrate_learned_if_needed();
        }
    }

    void confirm_pending_on_enter(ITfContext* context, TfEditCookie ec) {
        if (!pending_learn_.active()) return;
        const auto kind = input_scope(context, ec);
        const auto policy = read_field_learning(kind);
        const auto field = lexora_learning::core_scope(kind, policy);
        const bool privacy = read_setting(L"Private") != 0;
        const DWORD clear = read_setting(L"ClearGeneration");
        const bool learning = read_setting(L"Learning") != 0;
        if (field != scope_ || kind != field_kind_ || policy != field_learning_ ||
            privacy != private_ || clear != clear_generation_ ||
            !learning || privacy || field != LEXORA_TEXT_FIELD) {
            discard_pending_learn();
            return;
        }
        hydrate_learned_if_needed();
        confirm_pending_learn(context, ec);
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
        const bool should_log = learning && !private_ && field_learning_ == FieldLearning::Normal &&
                                !segment_selected_ && steps == 1 && !raw_code_.empty() &&
                                lexora_learning::is_learnable_word(committed);
        const std::wstring learned_code = should_log ? raw_code_ : std::wstring{};
        if (!committed.empty() && SUCCEEDED(replace(context, ec, committed))) {
            if (should_log && api_.lexora_record_learned_v2)
                queue_pending_learn(context, ec, learned_code, committed, false);
            unadvise_layout();
            auto composition = std::move(composition_);
            context_.Reset();
            if (composition && FAILED(composition->EndComposition(ec))) discard_pending_learn();
            hide();
            api_.lexora_finish_commit(session_, 0);
        } else {
            api_.lexora_finish_commit(session_, 0);
            api_.lexora_reset(session_);
            clear_here(ec);
        }
    }

    HRESULT edit_key(ITfContext* context, TfEditCookie ec, WPARAM vk, Key key, BOOL* eaten) {
        if (context_ && context_.Get() != context) cancel_focus();
        bool password = false;
        const auto kind = input_scope(context, ec, &password);
        const auto policy = read_field_learning(kind);
        const auto field = lexora_learning::core_scope(kind, policy);
        note_password_field(context, ec, password);
        const bool privacy = read_setting(L"Private") != 0;
        const DWORD clear = read_setting(L"ClearGeneration");
        if (field != scope_ || kind != field_kind_ || policy != field_learning_ ||
            privacy != private_ || clear != clear_generation_) {
            discard_pending_learn();
            clear_here(ec);
        }
        if (clear != clear_generation_) {
            api_.lexora_clear_learning(session_);
            learned_revision_.reset();
        }
        clear_generation_ = clear;
        field_kind_ = kind;
        field_learning_ = policy;
        scope_ = field;
        private_ = privacy;
        const bool learning = read_setting(L"Learning") != 0;
        if (!learning || private_ || scope_ != LEXORA_TEXT_FIELD || key.kind == LEXORA_TOGGLE)
            discard_pending_learn();
        if (!learning) learn_state_ = LearnState::Disabled;
        else if (learn_state_ == LearnState::Disabled) learn_state_ = LearnState::Ready;
        api_.lexora_set_scope(session_, scope_);
        api_.lexora_option(session_, LEXORA_PRIVATE, private_);
        api_.lexora_option(session_, LEXORA_LEARNING, learning);
        sync_algorithm_options();
        if (!composition_ && key.kind == LEXORA_LETTER && key.value != '\'' &&
            api_.lexora_would_handle(session_, key.kind, key.value) > 0) {
            hydrate_learned_if_needed();
            confirm_pending_learn(context, ec);
        }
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
        // Number keys select the displayed slot. The first slot on a later
        // page is not the overall first choice; keep corrections through segments.
        const bool corrected_pick = (key.kind == LEXORA_CHOOSE && key.value > 0) ||
            ((key.kind == LEXORA_CHOOSE || key.kind == LEXORA_SPACE) && shown_page_ > 0);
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
            lexora_learning::append_learning_code_key(raw_code_, key.value);
        } else if (key.kind == LEXORA_BACKSPACE) {
            lexora_learning::backspace_learning_code(raw_code_);
            segment_selected_ = false;
            segment_correction_ = false;
        }
        if (state.flags & LEXORA_HAS_COMMIT) {
            const auto text = read_text(api_, session_, LEXORA_COMMIT);
            const bool cjk_pick = (key.kind == LEXORA_SPACE || key.kind == LEXORA_CHOOSE) &&
                                  !raw_code_.empty() && lexora_learning::is_learnable_cjk(text);
            const bool eng_pick = (key.kind == LEXORA_ENTER || key.kind == LEXORA_SPACE ||
                                   key.kind == LEXORA_CHOOSE) &&
                                  lexora_learning::is_learnable_english(text);
            // A phrase finished piece by piece (e.g. 我也 then 是) is learned whole for the
            // full code, so the next time it comes back in one step.
            const bool should_log = lexora_learning::permits_learning(field_learning_, learning, private_,
                cjk_pick || (eng_pick && !segment_selected_));
            const std::wstring learned_code = should_log ? (eng_pick ? text : raw_code_) : std::wstring{};
            const auto hr = text.empty() ? E_FAIL : replace(context, ec, text);
            if (SUCCEEDED(hr)) {
                if (should_log && api_.lexora_record_learned_v2)
                    queue_pending_learn(context, ec, learned_code, text,
                                        lexora_learning::is_correction_pick(
                                            segment_selected_, segment_correction_, corrected_pick));
                else if (learning && !private_ && scope_ == LEXORA_TEXT_FIELD)
                    learn_state_ = LearnState::Unsupported;
                unadvise_layout();
                auto composition = std::move(composition_);
                context_.Reset();
                if (composition && FAILED(composition->EndComposition(ec))) discard_pending_learn();
                hide();
                // The TIP is the only writer; the ABI's own commit path is
                // rejected to avoid learning the same event twice. The volatile
                // preview is staged only after the host successfully ended the
                // edit, and is rolled back if the next edit fails confirmation.
                api_.lexora_finish_commit(session_, 0);
                preview_pending_learn();
                *eaten = TRUE;
            } else {
                api_.lexora_finish_commit(session_, 0);
                clear_here(ec);
            }
        } else if (state.flags & LEXORA_COMPOSING) {
            if (key.kind == LEXORA_SPACE || key.kind == LEXORA_CHOOSE) {
                segment_selected_ = true;
                segment_correction_ = segment_correction_ || corrected_pick;
            }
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
        if (!composition_) {
            hide();
            return;
        }
        if (!state.candidate_count) {
            // A valid composition may temporarily have no candidate. Hiding
            // its popup must not discard the earlier raw code or segments.
            shown_page_ = state.page;
            popup_.hide();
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
        if (!private_ && scope_ != LEXORA_SENSITIVE && read_setting(lexora_version::kDevModeSetting)) {
            model.dev_label = lexora_version::dev_label();
            if (scope_ == LEXORA_TEXT_FIELD) {
                if (field_learning_ == FieldLearning::Normal && api_.lexora_candidate_diagnostic) {
                    uint32_t count = 0;
                    if (api_.lexora_candidate_diagnostic(session_, 0, nullptr, 0, &count) == LEXORA_BUFFER &&
                        count && count <= 208) {
                        std::string score(count, '\0');
                        if (api_.lexora_candidate_diagnostic(session_, 0,
                                reinterpret_cast<uint8_t*>(score.data()), count, &count) == LEXORA_OK) {
                            model.dev_label += L"\n候选 1：";
                            model.dev_label += from_utf8(score);
                        }
                    }
                }
                model.dev_label += L"\n";
                model.dev_label += learning_label(learn_state_);
                if (field_kind_ != FieldKind::NormalText)
                    model.dev_label += L"\n扩展学习：按普通文本框处理";
            } else if (read_setting(L"Learning") == 0) {
                model.dev_label += L"\n未学习：学习开关已关";
            } else if (field_kind_ == FieldKind::PrivateText) {
                model.dev_label += L"\n未学习：应用已标记为私密";
            } else if (field_kind_ == FieldKind::Unavailable) {
                model.dev_label += L"\n未学习：暂时无法确认输入框类型";
            } else {
                model.dev_label += L"\n未学习：当前输入框需要开启扩展学习";
            }
        }
        shown_page_ = state.page;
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
    FieldKind field_kind_ = FieldKind::Unclassified;
    FieldLearning field_learning_ = FieldLearning::Blocked;
    uint32_t scope_ = LEXORA_UNKNOWN;
    bool keys_advised_ = false;
    bool private_ = false;
    bool in_password_ = false;
    bool segment_selected_ = false;
    bool segment_correction_ = false;
    bool preview_staged_ = false;
    uint32_t shown_page_ = 0;
    LearnState learn_state_ = LearnState::Ready;
    std::optional<lexora_learning::StoreRevision> learned_revision_;
    bool shift_tap_armed_ = false;
    DWORD shuangpin_scheme_ = 0;
    std::wstring install_dir_;
    std::wstring raw_code_;
    lexora_learning::PendingLearning pending_learn_;
    ComPtr<ITfContext> pending_context_;
    ComPtr<ITfRange> pending_range_;
    uint64_t focus_generation_ = 0;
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
