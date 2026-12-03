#include "common.h"

#include <new>
#include <iterator>

HINSTANCE g_module = nullptr;
std::atomic<long> g_objects{0};
std::atomic<long> g_locks{0};

HRESULT create_tip(REFIID iid, void** out);

namespace {
class Factory final : public IClassFactory {
public:
    Factory() { ++g_objects; }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** out) override {
        if (!out) return E_POINTER;
        *out = nullptr;
        if (iid != IID_IUnknown && iid != IID_IClassFactory) return E_NOINTERFACE;
        *out = static_cast<IClassFactory*>(this);
        AddRef();
        return S_OK;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++refs_; }
    ULONG STDMETHODCALLTYPE Release() override {
        const auto count = --refs_;
        if (!count) delete this;
        return count;
    }
    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown* outer, REFIID iid, void** out) override {
        if (outer) return CLASS_E_NOAGGREGATION;
        return create_tip(iid, out);
    }
    HRESULT STDMETHODCALLTYPE LockServer(BOOL lock) override {
        if (lock) ++g_locks;
        else --g_locks;
        return S_OK;
    }
private:
    ~Factory() { --g_objects; }
    std::atomic<ULONG> refs_{1};
};

std::wstring registry_path() {
    wchar_t clsid[39]{};
    StringFromGUID2(kLexoraClsid, clsid, 39);
    return std::wstring(L"SOFTWARE\\Classes\\CLSID\\") + clsid;
}

HRESULT register_com(const std::wstring& dll) {
    HKEY key = nullptr;
    const auto path = registry_path() + L"\\InProcServer32";
    auto result = RegCreateKeyExW(HKEY_LOCAL_MACHINE, path.c_str(), 0, nullptr,
                                 REG_OPTION_NON_VOLATILE, KEY_SET_VALUE | KEY_WOW64_64KEY,
                                 nullptr, &key, nullptr);
    if (result != ERROR_SUCCESS) return HRESULT_FROM_WIN32(result);
    result = RegSetValueExW(key, nullptr, 0, REG_SZ, reinterpret_cast<const BYTE*>(dll.c_str()),
                           static_cast<DWORD>((dll.size() + 1) * sizeof(wchar_t)));
    const wchar_t model[] = L"Apartment";
    if (result == ERROR_SUCCESS)
        result = RegSetValueExW(key, L"ThreadingModel", 0, REG_SZ,
                               reinterpret_cast<const BYTE*>(model), sizeof(model));
    RegCloseKey(key);
    return HRESULT_FROM_WIN32(result);
}

HRESULT unregister_com() {
    const auto status = RegDeleteTreeW(HKEY_LOCAL_MACHINE, registry_path().c_str());
    return status == ERROR_FILE_NOT_FOUND ? S_OK : HRESULT_FROM_WIN32(status);
}

struct ComInitialize {
    HRESULT result = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    ~ComInitialize() { if (SUCCEEDED(result)) CoUninitialize(); }
    bool ready() const { return SUCCEEDED(result) || result == RPC_E_CHANGED_MODE; }
};

HRESULT unregister_tsf() {
    ComInitialize com;
    if (!com.ready()) return com.result;
    ComPtr<ITfInputProcessorProfiles> profiles;
    HRESULT result = CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                                      IID_PPV_ARGS(&profiles));
    if (SUCCEEDED(result)) {
        profiles->EnableLanguageProfile(kLexoraClsid, kLexoraLanguage, kLexoraProfile, FALSE);
        profiles->RemoveLanguageProfile(kLexoraClsid, kLexoraLanguage, kLexoraProfile);
        result = profiles->Unregister(kLexoraClsid);
        if (result == S_FALSE) result = S_OK;
    }
    ComPtr<ITfCategoryMgr> categories;
    if (SUCCEEDED(CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                                   IID_PPV_ARGS(&categories)))) {
        const GUID tip_categories[] = {
            GUID_TFCAT_TIP_KEYBOARD,
            GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
            GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
        };
        for (const auto& category : tip_categories) {
            categories->UnregisterCategory(kLexoraClsid, category, kLexoraClsid);
        }
    }
    return result;
}

HRESULT register_tsf(const std::wstring& dll) {
    ComInitialize com;
    if (!com.ready()) return com.result;
    ComPtr<ITfInputProcessorProfiles> profiles;
    ComPtr<ITfCategoryMgr> categories;
    auto hr = CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                               IID_PPV_ARGS(&profiles));
    if (FAILED(hr)) return hr;
    hr = CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                          IID_PPV_ARGS(&categories));
    if (FAILED(hr)) return hr;
    hr = profiles->Register(kLexoraClsid);
    if (FAILED(hr)) return hr;
    const GUID tip_categories[] = {
        GUID_TFCAT_TIP_KEYBOARD,
        GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
        GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
    };
    for (const auto& category : tip_categories) {
        hr = categories->RegisterCategory(kLexoraClsid, category, kLexoraClsid);
        if (FAILED(hr)) return hr;
    }
    hr = profiles->AddLanguageProfile(kLexoraClsid, kLexoraLanguage, kLexoraProfile, kDisplayName,
                                      static_cast<ULONG>(std::size(kDisplayName) - 1), dll.c_str(),
                                      static_cast<ULONG>(dll.size()), 0);
    if (SUCCEEDED(hr))
        profiles->EnableLanguageProfile(kLexoraClsid, kLexoraLanguage, kLexoraProfile, TRUE);
    return hr;
}
}  // namespace

BOOL APIENTRY DllMain(HMODULE module, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        g_module = module;
        DisableThreadLibraryCalls(module);
    }
    return TRUE;
}
extern "C" HRESULT WINAPI DllCanUnloadNow() {
    return g_objects == 0 && g_locks == 0 ? S_OK : S_FALSE;
}
extern "C" HRESULT WINAPI DllGetClassObject(REFCLSID clsid, REFIID iid, void** out) {
    if (!out) return E_POINTER;
    *out = nullptr;
    if (clsid != kLexoraClsid) return CLASS_E_CLASSNOTAVAILABLE;
    auto* factory = new (std::nothrow) Factory;
    if (!factory) return E_OUTOFMEMORY;
    auto result = factory->QueryInterface(iid, out);
    factory->Release();
    return result;
}
extern "C" HRESULT WINAPI DllRegisterServer() {
    try {
        const auto dll = module_path(g_module);
        if (dll.empty()) return E_FAIL;
        auto hr = register_com(dll);
        if (SUCCEEDED(hr)) hr = register_tsf(dll);
        if (FAILED(hr)) {
            unregister_tsf();
            unregister_com();
        }
        return hr;
    } catch (...) { return E_FAIL; }
}
extern "C" HRESULT WINAPI DllUnregisterServer() {
    try {
        const auto profile = unregister_tsf();
        const auto registry = unregister_com();
        return FAILED(registry) ? registry : profile;
    } catch (...) { return E_FAIL; }
}
