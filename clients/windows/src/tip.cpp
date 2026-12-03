#include "common.h"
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

UINT monitor_dpi(HMONITOR monitor, HDC fallback_dc) {
    using GetDpiForMonitorFn = HRESULT(WINAPI*)(HMONITOR, int, UINT*, UINT*);
    static const auto get_dpi = []() -> GetDpiForMonitorFn {
        // Shcore.dll is a Windows system DLL; load only from System32.
        if (auto shcore = LoadLibraryExW(L"shcore.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
            return reinterpret_cast<GetDpiForMonitorFn>(GetProcAddress(shcore, "GetDpiForMonitor"));
        }
        return nullptr;
    }();
    if (get_dpi && monitor) {
        UINT x = 0;
        UINT y = 0;
        if (SUCCEEDED(get_dpi(monitor, 0 /* MDT_EFFECTIVE_DPI */, &x, &y)) && y >= 72) {
            return y;
        }
    }
    const int fallback = fallback_dc ? GetDeviceCaps(fallback_dc, LOGPIXELSY) : 96;
    return fallback >= 72 ? static_cast<UINT>(fallback) : 96U;
}

Key map_key(WPARAM key) {
    const auto down = [](int vk) { return GetKeyState(vk) < 0; };
    if (down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN)) return {};
    if (down(VK_CONTROL)) {
        return key == VK_SPACE && !down(VK_SHIFT) ? Key{LEXORA_TOGGLE, 0} : Key{};
    }
    if (down(VK_SHIFT)) return {};
    if (key >= 'A' && key <= 'Z') return {LEXORA_LETTER, static_cast<uint32_t>(key - 'A' + 'a')};
    if (key >= '1' && key <= '5') return {LEXORA_CHOOSE, static_cast<uint32_t>(key - '1')};
    switch (key) {
        case VK_OEM_7: return {LEXORA_LETTER, '\''};
        case VK_BACK: return {LEXORA_BACKSPACE, 0};
        case VK_ESCAPE: return {LEXORA_ESCAPE, 0};
        case VK_SPACE: return {LEXORA_SPACE, 0};
        case VK_RETURN: return {LEXORA_ENTER, 0};
        case VK_PRIOR: return {LEXORA_PREVIOUS, 0};
        case VK_NEXT: return {LEXORA_NEXT, 0};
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

uint32_t input_scope(ITfContext* context, TfEditCookie ec) {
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
            if (FAILED(hr)) Deactivate();
            return hr;
        } catch (...) {
            Deactivate();
            return E_FAIL;
        }
    }
    HRESULT STDMETHODCALLTYPE Deactivate() override {
        cancel_focus();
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
        if (!foreground) cancel_focus();
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnTestKeyDown(ITfContext* context, WPARAM vk, LPARAM, BOOL* eaten) override {
        if (!eaten) return E_POINTER;
        *eaten = FALSE;
        if (!session_ || !context) return S_OK;
        if (input_disabled(context)) {
            *eaten = composition_ != nullptr;
            return S_OK;
        }
        const auto key = map_key(vk);
        if (key.kind) {
            *eaten = api_.lexora_would_handle(session_, key.kind, key.value) > 0;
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
                              [&](TfEditCookie ec) { return edit_key(context, ec, key, &accepted); });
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
        cancel_focus();
        probe_focus_scope(focus);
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
            context_.Get() == context && popup_ && !popup_label_.empty()) {
            try {
                ComPtr<ITfTextInputProcessorEx> guard(this);
                ComPtr<ITfContext> target(context);
                request(context, client_, TF_ES_ASYNC | TF_ES_READ,
                        [this, guard, target](TfEditCookie ec) {
                            if (composition_ && context_.Get() == target.Get() && !popup_label_.empty()) {
                                position_popup(target.Get(), ec);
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
        if (popup_) DestroyWindow(popup_);
        if (popup_font_) DeleteObject(popup_font_);
        if (session_) api_.lexora_close(session_);
        --g_objects;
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
                        scope_ = input_scope(top.Get(), ec);
                        api_.lexora_set_scope(session_, scope_);
                        return S_OK;
                    });
        } catch (...) {}
    }

    void hide() {
        popup_label_.clear();
        has_caret_ = false;
        if (popup_) {
            SetWindowTextW(popup_, L"");
            ShowWindow(popup_, SW_HIDE);
        }
    }

    void cancel_focus() noexcept {
        if (session_) api_.lexora_reset(session_);
        scope_ = LEXORA_UNKNOWN;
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

    HRESULT edit_key(ITfContext* context, TfEditCookie ec, Key key, BOOL* eaten) {
        if (context_ && context_.Get() != context) cancel_focus();
        const auto field = input_scope(context, ec);
        const bool privacy = read_setting(L"Private") != 0;
        const DWORD clear = read_setting(L"ClearGeneration");
        if (field != scope_ || privacy != private_ || clear != clear_generation_) clear_here(ec);
        if (clear != clear_generation_) api_.lexora_clear_learning(session_);
        clear_generation_ = clear;
        scope_ = field;
        private_ = privacy;
        api_.lexora_set_scope(session_, scope_);
        api_.lexora_option(session_, LEXORA_PRIVATE, private_);
        api_.lexora_option(session_, LEXORA_LEARNING, read_setting(L"Learning") != 0);
        if (!key.kind || field == LEXORA_SENSITIVE) {
            if (composition_) {
                api_.lexora_reset(session_);
                clear_here(ec);
            }
            return S_OK;
        }
        lexora_state state{};
        if (api_.lexora_event(session_, key.kind, key.value, &state) != LEXORA_OK) {
            clear_here(ec);
            return S_OK;
        }
        if (!(state.flags & LEXORA_HANDLED)) {
            if (composition_) {
                api_.lexora_reset(session_);
                clear_here(ec);
            }
            return S_OK;
        }
        if (state.flags & LEXORA_HAS_COMMIT) {
            const auto text = read_text(api_, session_, LEXORA_COMMIT);
            const auto hr = text.empty() ? E_FAIL : replace(context, ec, text);
            if (SUCCEEDED(hr)) {
                unadvise_layout();
                auto composition = std::move(composition_);
                context_.Reset();
                if (composition) composition->EndComposition(ec);
                hide();
                api_.lexora_finish_commit(session_, 1);
                *eaten = TRUE;
            } else {
                api_.lexora_finish_commit(session_, 0);
                clear_here(ec);
            }
        } else if (state.flags & LEXORA_COMPOSING) {
            const auto text = read_text(api_, session_, LEXORA_PREEDIT);
            if (text.empty() || FAILED(replace(context, ec, text))) {
                api_.lexora_reset(session_);
                clear_here(ec);
                return S_OK;
            }
            show_candidates(context, ec, state);
            *eaten = TRUE;
        } else {
            clear_here(ec);
            *eaten = TRUE;
        }
        return S_OK;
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
        BOOL clipped = FALSE;
        ComPtr<ITfRange> end_range;
        if (SUCCEEDED(range->Clone(&end_range)) &&
            SUCCEEDED(end_range->Collapse(ec, TF_ANCHOR_END)) &&
            SUCCEEDED(view->GetTextExt(ec, end_range.Get(), &caret, &clipped)) && !clipped) {
            last_caret_ = caret;
            has_caret_ = true;
            return true;
        }
        clipped = FALSE;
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

    HFONT apply_font_for_dpi(UINT dpi) {
        if (popup_font_ && popup_dpi_ == dpi) {
            SendMessageW(popup_, WM_SETFONT, reinterpret_cast<WPARAM>(popup_font_), FALSE);
            return popup_font_;
        }
        HFONT next = CreateFontW(-MulDiv(10, static_cast<int>(dpi), 72), 0, 0, 0, FW_NORMAL,
                                 FALSE, FALSE, FALSE, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
                                 CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_PITCH | FF_DONTCARE,
                                 L"Microsoft YaHei UI");
        if (!next) {
            HFONT fallback = static_cast<HFONT>(GetStockObject(DEFAULT_GUI_FONT));
            SendMessageW(popup_, WM_SETFONT, reinterpret_cast<WPARAM>(fallback), FALSE);
            return fallback;
        }
        SendMessageW(popup_, WM_SETFONT, reinterpret_cast<WPARAM>(next), FALSE);
        if (popup_font_) DeleteObject(popup_font_);
        popup_font_ = next;
        popup_dpi_ = dpi;
        return popup_font_;
    }

    void position_popup(ITfContext* context, TfEditCookie ec) {
        if (!popup_ || popup_label_.empty() || !composition_) return;
        RECT caret{};
        if (!resolve_caret(context, ec, caret)) return;
        HMONITOR mon = MonitorFromRect(&caret, MONITOR_DEFAULTTONEAREST);
        MONITORINFO monitor{};
        monitor.cbSize = sizeof(monitor);
        if (!GetMonitorInfoW(mon, &monitor)) return;
        auto dc = GetDC(popup_);
        if (!dc) return;
        const UINT dpi = monitor_dpi(mon, dc);
        HFONT font = apply_font_for_dpi(dpi);
        const auto previous = SelectObject(dc, font);
        RECT measured{};
        DrawTextW(dc, popup_label_.c_str(), -1, &measured, DT_CALCRECT | DT_NOPREFIX);
        SelectObject(dc, previous);
        ReleaseDC(popup_, dc);
        const auto& area = monitor.rcWork;
        const LONG pad_x = MulDiv(16, static_cast<int>(dpi), 96);
        const LONG pad_y = MulDiv(8, static_cast<int>(dpi), 96);
        const LONG width = std::min(measured.right + pad_x, area.right - area.left);
        const LONG height = std::min(measured.bottom + pad_y, area.bottom - area.top);
        const LONG x = std::clamp(caret.left, area.left, area.right - width);
        const LONG y = std::clamp(caret.bottom + height <= area.bottom ? caret.bottom : caret.top - height,
                                  area.top, area.bottom - height);
        SetWindowPos(popup_, HWND_TOPMOST, x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        InvalidateRect(popup_, nullptr, TRUE);
    }

    void show_candidates(ITfContext* context, TfEditCookie ec, const lexora_state& state) {
        if (!state.candidate_count || !composition_) {
            hide();
            return;
        }
        if (!popup_) {
            popup_ = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST, L"STATIC", L"",
                                     WS_POPUP | WS_BORDER | SS_NOPREFIX, 0, 0, 0, 0,
                                     nullptr, nullptr, g_module, nullptr);
        }
        if (!popup_) return;
        std::wstring label;
        for (uint32_t i = 0; i < state.candidate_count; ++i) {
            if (i > 0) label += L"\r\n";
            label += L" " + std::to_wstring(i + 1) + L". " + read_text(api_, session_, LEXORA_CANDIDATE, i) + L" ";
        }
        popup_label_ = std::move(label);
        SetWindowTextW(popup_, popup_label_.c_str());
        position_popup(context, ec);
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
    HWND popup_ = nullptr;
    HFONT popup_font_ = nullptr;
    UINT popup_dpi_ = 0;
    std::wstring popup_label_;
    RECT last_caret_{};
    bool has_caret_ = false;
    DesktopApi api_;
    uint64_t session_ = 0;
    uint32_t scope_ = LEXORA_UNKNOWN;
    bool keys_advised_ = false;
    bool private_ = false;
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
