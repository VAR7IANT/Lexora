#include "common.h"

namespace {
constexpr int kLearning = 101;
constexpr int kPrivacy = 102;
constexpr int kClear = 103;

bool save(const wchar_t* name, DWORD value) {
    HKEY key = nullptr;
    if (RegCreateKeyExW(HKEY_CURRENT_USER, kSettingsKey, 0, nullptr, REG_OPTION_NON_VOLATILE,
                       KEY_SET_VALUE, nullptr, &key, nullptr) != ERROR_SUCCESS) return false;
    const auto status = RegSetValueExW(key, name, 0, REG_DWORD,
                                       reinterpret_cast<const BYTE*>(&value), sizeof(value));
    RegCloseKey(key);
    return status == ERROR_SUCCESS;
}

HWND add(HWND parent, const wchar_t* kind, const wchar_t* label, DWORD style,
         int y, int width, int height, int id = 0) {
    HWND control = CreateWindowW(kind, label, WS_CHILD | WS_VISIBLE | style, 18, y, width, height,
                                 parent, reinterpret_cast<HMENU>(static_cast<INT_PTR>(id)),
                                 GetModuleHandleW(nullptr), nullptr);
    SendMessageW(control, WM_SETFONT, reinterpret_cast<WPARAM>(GetStockObject(DEFAULT_GUI_FONT)), TRUE);
    return control;
}

void failed(HWND parent) {
    MessageBoxW(parent, L"无法保存当前用户的设置。", L"Lexora 设置", MB_OK | MB_ICONERROR);
}

LRESULT CALLBACK settings_proc(HWND window, UINT msg, WPARAM wp, LPARAM lp) {
    switch (msg) {
        case WM_CREATE: {
            auto learning = add(window, L"BUTTON", L"允许在明确标记的普通输入框学习词频",
                                BS_AUTOCHECKBOX | WS_TABSTOP, 14, 355, 28, kLearning);
            auto privacy = add(window, L"BUTTON", L"隐私模式", BS_AUTOCHECKBOX | WS_TABSTOP,
                               49, 355, 28, kPrivacy);
            add(window, L"BUTTON", L"清除学习数据", BS_PUSHBUTTON | WS_TABSTOP, 86, 140, 30, kClear);
            add(window, L"STATIC", L"Ctrl+空格切换中英文。词频保存在当前输入法会话内。",
                SS_LEFT, 135, 350, 42);
            SendMessageW(learning, BM_SETCHECK, read_setting(L"Learning") ? BST_CHECKED : BST_UNCHECKED, 0);
            SendMessageW(privacy, BM_SETCHECK, read_setting(L"Private") ? BST_CHECKED : BST_UNCHECKED, 0);
            return 0;
        }
        case WM_COMMAND: {
            const auto command = LOWORD(wp);
            if (HIWORD(wp) != BN_CLICKED) break;
            if (command == kClear) {
                if (!save(L"ClearGeneration", read_setting(L"ClearGeneration") + 1)) failed(window);
                else MessageBoxW(window, L"活动会话会在收到下一次按键时清除词频。",
                                 L"Lexora 设置", MB_OK | MB_ICONINFORMATION);
                return 0;
            }
            if (command == kLearning || command == kPrivacy) {
                const auto control = reinterpret_cast<HWND>(lp);
                const auto name = command == kLearning ? L"Learning" : L"Private";
                const bool checked = SendMessageW(control, BM_GETCHECK, 0, 0) == BST_CHECKED;
                if (!save(name, checked)) {
                    SendMessageW(control, BM_SETCHECK, checked ? BST_UNCHECKED : BST_CHECKED, 0);
                    failed(window);
                }
                return 0;
            }
            break;
        }
        case WM_DESTROY:
            PostQuitMessage(0);
            return 0;
    }
    return DefWindowProcW(window, msg, wp, lp);
}
}  // namespace

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int show) {
    WNDCLASSW klass{};
    klass.hInstance = instance;
    klass.lpszClassName = L"LexoraAlphaSettings";
    klass.lpfnWndProc = settings_proc;
    klass.hbrBackground = GetSysColorBrush(COLOR_WINDOW);
    klass.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    if (!RegisterClassW(&klass)) return 1;
    auto window = CreateWindowExW(WS_EX_CONTROLPARENT, klass.lpszClassName, L"Lexora 设置",
                                  WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                                  CW_USEDEFAULT, CW_USEDEFAULT, 405, 230,
                                  nullptr, nullptr, instance, nullptr);
    if (!window) return 1;
    ShowWindow(window, show);
    MSG message{};
    while (GetMessageW(&message, nullptr, 0, 0) > 0) {
        if (IsDialogMessageW(window, &message)) continue;
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    return 0;
}
