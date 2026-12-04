#pragma once

#include "common.h"

#include <oleauto.h>
#include <olectl.h>

// The input-mode button that the taskbar input indicator shows for Lexora.
// The indicator draws whatever icon the button returns and does not recolour
// it, so the button picks the black or white glyph from the taskbar theme.
namespace lexora_langbar {

// GUID_LBI_INPUTMODE, spelled out so the build does not depend on which SDK
// library defines it.
inline constexpr GUID kInputModeItem =
    {0x2c77a81e, 0x41cc, 0x4178, {0xa3, 0xa7, 0x5f, 0x8a, 0x98, 0x75, 0x68, 0xe6}};

// Icon resource IDs in res/lexora.rc.
inline constexpr WORD kTrayIconForLightTaskbar = 2;  // dark glyph
inline constexpr WORD kTrayIconForDarkTaskbar = 3;   // white glyph

inline bool taskbar_uses_light_theme() {
    DWORD value = 0;
    DWORD size = sizeof(value);
    if (RegGetValueW(HKEY_CURRENT_USER,
                     L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
                     L"SystemUsesLightTheme", RRF_RT_REG_DWORD, nullptr, &value,
                     &size) != ERROR_SUCCESS)
        return false;  // A missing value means the dark taskbar default.
    return value != 0;
}

class Button final : public ITfLangBarItemButton, public ITfSource {
public:
    Button() { ++g_objects; }
    Button(const Button&) = delete;
    Button& operator=(const Button&) = delete;

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** out) override {
        if (!out) return E_POINTER;
        *out = nullptr;
        if (iid == IID_IUnknown || iid == __uuidof(ITfLangBarItem) ||
            iid == __uuidof(ITfLangBarItemButton))
            *out = static_cast<ITfLangBarItemButton*>(this);
        else if (iid == __uuidof(ITfSource))
            *out = static_cast<ITfSource*>(this);
        else
            return E_NOINTERFACE;
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++refs_; }
    ULONG STDMETHODCALLTYPE Release() override {
        const ULONG count = --refs_;
        if (!count) delete this;
        return count;
    }

    // ITfLangBarItem
    HRESULT STDMETHODCALLTYPE GetInfo(TF_LANGBARITEMINFO* info) override {
        if (!info) return E_INVALIDARG;
        *info = {};
        info->clsidService = kLexoraClsid;
        info->guidItem = kInputModeItem;
        info->dwStyle = TF_LBI_STYLE_BTN_BUTTON | TF_LBI_STYLE_SHOWNINTRAY;
        info->ulSort = 0;
        lstrcpynW(info->szDescription, kDisplayName, TF_LBI_DESC_MAXLEN);
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetStatus(DWORD* status) override {
        if (!status) return E_INVALIDARG;
        *status = 0;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE Show(BOOL) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE GetTooltipString(BSTR* out) override { return name(out); }

    // ITfLangBarItemButton
    HRESULT STDMETHODCALLTYPE OnClick(TfLBIClick, POINT, const RECT*) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE InitMenu(ITfMenu*) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE OnMenuSelect(UINT) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE GetIcon(HICON* out) override {
        if (!out) return E_INVALIDARG;
        const WORD id = taskbar_uses_light_theme() ? kTrayIconForLightTaskbar
                                                   : kTrayIconForDarkTaskbar;
        // The caller destroys the icon, so it must not be a shared one.
        *out = static_cast<HICON>(LoadImageW(g_module, MAKEINTRESOURCEW(id), IMAGE_ICON,
                                             GetSystemMetrics(SM_CXSMICON),
                                             GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR));
        return *out ? S_OK : E_FAIL;
    }
    HRESULT STDMETHODCALLTYPE GetText(BSTR* out) override { return name(out); }

    // ITfSource: the language bar advises one ITfLangBarItemSink.
    HRESULT STDMETHODCALLTYPE AdviseSink(REFIID iid, IUnknown* sink, DWORD* cookie) override {
        if (!sink || !cookie) return E_INVALIDARG;
        if (iid != __uuidof(ITfLangBarItemSink)) return CONNECT_E_CANNOTCONNECT;
        if (sink_) return CONNECT_E_ADVISELIMIT;
        if (FAILED(sink->QueryInterface(IID_PPV_ARGS(&sink_)))) return E_NOINTERFACE;
        *cookie = kSinkCookie;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE UnadviseSink(DWORD cookie) override {
        if (cookie != kSinkCookie || !sink_) return CONNECT_E_NOCONNECTION;
        sink_.Reset();
        return S_OK;
    }

    // Asks the indicator to fetch the icon again, for example after the
    // taskbar switched between light and dark.
    void refresh() noexcept {
        if (sink_) sink_->OnUpdate(TF_LBI_ICON);
    }

private:
    ~Button() { --g_objects; }
    static HRESULT name(BSTR* out) {
        if (!out) return E_INVALIDARG;
        *out = SysAllocString(kDisplayName);
        return *out ? S_OK : E_OUTOFMEMORY;
    }

    static constexpr DWORD kSinkCookie = 0x4c584231;  // "LXB1"
    std::atomic<ULONG> refs_{1};
    ComPtr<ITfLangBarItemSink> sink_;
};

}  // namespace lexora_langbar
