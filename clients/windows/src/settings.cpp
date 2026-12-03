#include "common.h"

#include <string>

#pragma comment(linker, \
    "\"/manifestdependency:type='win32' name='Microsoft.Windows.Common-Controls' " \
    "version='6.0.0.0' processorArchitecture='amd64' publicKeyToken='6595b64144ccf1df' language='*'\"")

namespace {
constexpr int kLayoutHorizontal = 101;
constexpr int kLayoutVertical = 102;
constexpr int kThemeCombo = 103;
constexpr int kLearning = 104;
constexpr int kPrivacy = 105;
constexpr int kClear = 106;
constexpr int kStatus = 107;

struct SettingsUi {
    UINT dpi = 96;
    HFONT title_font = nullptr;
    HFONT section_font = nullptr;
    HFONT body_font = nullptr;
    HFONT caption_font = nullptr;
    HBRUSH bg_brush = nullptr;
    COLORREF bg_color = RGB(248, 249, 251);
    COLORREF text_color = RGB(26, 29, 33);
    COLORREF muted_color = RGB(96, 106, 118);
    HWND status_label = nullptr;
    HWND theme_combo = nullptr;
};

int spx(int px, UINT dpi) {
    return MulDiv(px, static_cast<int>(dpi), 96);
}

void enable_dpi_awareness() {
    using SetDpiCtxFn = BOOL(WINAPI*)(HANDLE);
    if (auto user32 = GetModuleHandleW(L"user32.dll")) {
        if (auto fn = reinterpret_cast<SetDpiCtxFn>(
                GetProcAddress(user32, "SetProcessDpiAwarenessContext"))) {
            // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 == (HANDLE)-4
            fn(reinterpret_cast<HANDLE>(static_cast<INT_PTR>(-4)));
        }
    }
}

UINT window_dpi(HWND hwnd) {
    using GetDpiForWindowFn = UINT(WINAPI*)(HWND);
    if (auto user32 = GetModuleHandleW(L"user32.dll")) {
        if (auto fn = reinterpret_cast<GetDpiForWindowFn>(
                GetProcAddress(user32, "GetDpiForWindow"))) {
            const UINT dpi = fn(hwnd);
            if (dpi >= 72) return dpi;
        }
    }
    HDC dc = GetDC(hwnd);
    const int dpi = dc ? GetDeviceCaps(dc, LOGPIXELSY) : 96;
    if (dc) ReleaseDC(hwnd, dc);
    return dpi >= 72 ? static_cast<UINT>(dpi) : 96U;
}

HFONT make_font(UINT dpi, int pt_tenths, int weight) {
    return CreateFontW(-MulDiv(pt_tenths, static_cast<int>(dpi), 720), 0, 0, 0, weight,
                       FALSE, FALSE, FALSE, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
                       CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_PITCH | FF_DONTCARE,
                       L"Microsoft YaHei UI");
}

bool save(const wchar_t* name, DWORD value) {
    HKEY key = nullptr;
    if (RegCreateKeyExW(HKEY_CURRENT_USER, kSettingsKey, 0, nullptr, REG_OPTION_NON_VOLATILE,
                       KEY_SET_VALUE, nullptr, &key, nullptr) != ERROR_SUCCESS) return false;
    const auto status = RegSetValueExW(key, name, 0, REG_DWORD,
                                       reinterpret_cast<const BYTE*>(&value), sizeof(value));
    RegCloseKey(key);
    return status == ERROR_SUCCESS;
}

HWND add_ctrl(HWND parent, const wchar_t* kind, const wchar_t* label, DWORD style,
              int x, int y, int w, int h, HFONT font, int id = 0) {
    HWND ctrl = CreateWindowW(kind, label, WS_CHILD | WS_VISIBLE | style, x, y, w, h,
                              parent, reinterpret_cast<HMENU>(static_cast<INT_PTR>(id)),
                              GetModuleHandleW(nullptr), nullptr);
    if (ctrl && font) {
        SendMessageW(ctrl, WM_SETFONT, reinterpret_cast<WPARAM>(font), TRUE);
    }
    return ctrl;
}

void set_status(SettingsUi* ui, const wchar_t* text) {
    if (ui && ui->status_label) {
        SetWindowTextW(ui->status_label, text);
    }
}

void failed(HWND parent) {
    MessageBoxW(parent, L"无法保存当前用户的设置。", L"Lexora 设置", MB_OK | MB_ICONERROR);
}

LRESULT CALLBACK settings_proc(HWND window, UINT msg, WPARAM wp, LPARAM lp) {
    auto* ui = reinterpret_cast<SettingsUi*>(GetWindowLongPtrW(window, GWLP_USERDATA));
    switch (msg) {
        case WM_NCCREATE: {
            const auto* cs = reinterpret_cast<const CREATESTRUCTW*>(lp);
            SetWindowLongPtrW(window, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(cs->lpCreateParams));
            return TRUE;
        }
        case WM_CREATE: {
            if (!ui) return -1;
            ui->dpi = window_dpi(window);
            ui->title_font = make_font(ui->dpi, 135, FW_SEMIBOLD);
            ui->section_font = make_font(ui->dpi, 95, FW_SEMIBOLD);
            ui->body_font = make_font(ui->dpi, 95, FW_NORMAL);
            ui->caption_font = make_font(ui->dpi, 85, FW_NORMAL);
            ui->bg_brush = CreateSolidBrush(ui->bg_color);

            const int m = spx(24, ui->dpi);
            const int cw = spx(412, ui->dpi);
            int y = spx(18, ui->dpi);

            add_ctrl(window, L"STATIC", L"Lexora 拼音设置", SS_LEFT,
                     m, y, cw, spx(28, ui->dpi), ui->title_font);
            y += spx(28, ui->dpi);
            add_ctrl(window, L"STATIC", L"立即生效 · 标点始终为英文半角 · Ctrl+空格 切中英文",
                     SS_LEFT, m, y, cw, spx(20, ui->dpi), ui->caption_font, kStatus);
            y += spx(30, ui->dpi);

            // Section 1: Appearance & Candidate Window
            add_ctrl(window, L"STATIC", L"候选窗外观", SS_LEFT,
                     m, y, cw, spx(20, ui->dpi), ui->section_font);
            y += spx(26, ui->dpi);

            add_ctrl(window, L"STATIC", L"排布方向", SS_LEFT | SS_CENTERIMAGE,
                     m, y, spx(82, ui->dpi), spx(24, ui->dpi), ui->body_font);
            auto horiz = add_ctrl(window, L"BUTTON", L"横排（默认）",
                                  BS_AUTORADIOBUTTON | WS_GROUP | WS_TABSTOP,
                                  m + spx(90, ui->dpi), y, spx(118, ui->dpi), spx(24, ui->dpi),
                                  ui->body_font, kLayoutHorizontal);
            auto vert = add_ctrl(window, L"BUTTON", L"竖排",
                                 BS_AUTORADIOBUTTON | WS_TABSTOP,
                                 m + spx(218, ui->dpi), y, spx(90, ui->dpi), spx(24, ui->dpi),
                                 ui->body_font, kLayoutVertical);
            const bool vertical = read_setting(L"Layout") == 1;
            SendMessageW(vertical ? vert : horiz, BM_SETCHECK, BST_CHECKED, 0);
            y += spx(34, ui->dpi);

            add_ctrl(window, L"STATIC", L"配色主题", SS_LEFT | SS_CENTERIMAGE,
                     m, y, spx(82, ui->dpi), spx(26, ui->dpi), ui->body_font);
            ui->theme_combo = add_ctrl(window, L"COMBOBOX", L"",
                                       CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP,
                                       m + spx(90, ui->dpi), y, spx(180, ui->dpi), spx(120, ui->dpi),
                                       ui->body_font, kThemeCombo);
            SendMessageW(ui->theme_combo, CB_ADDSTRING, 0, reinterpret_cast<LPARAM>(L"跟随系统（默认）"));
            SendMessageW(ui->theme_combo, CB_ADDSTRING, 0, reinterpret_cast<LPARAM>(L"浅色"));
            SendMessageW(ui->theme_combo, CB_ADDSTRING, 0, reinterpret_cast<LPARAM>(L"深色"));
            DWORD theme = read_setting(L"Theme");
            if (theme > 2) theme = 0;
            SendMessageW(ui->theme_combo, CB_SETCURSEL, theme, 0);
            y += spx(44, ui->dpi);

            // Section 2: Privacy & Learning
            add_ctrl(window, L"STATIC", L"隐私与词频学习", SS_LEFT,
                     m, y, cw, spx(20, ui->dpi), ui->section_font);
            y += spx(26, ui->dpi);

            auto learning = add_ctrl(window, L"BUTTON", L"允许在明确标记的普通输入框学习词频",
                                     BS_AUTOCHECKBOX | WS_TABSTOP,
                                     m, y, cw, spx(24, ui->dpi), ui->body_font, kLearning);
            y += spx(30, ui->dpi);
            auto privacy = add_ctrl(window, L"BUTTON", L"隐私模式（暂停学习与个性化排序）",
                                    BS_AUTOCHECKBOX | WS_TABSTOP,
                                    m, y, cw, spx(24, ui->dpi), ui->body_font, kPrivacy);
            y += spx(36, ui->dpi);

            add_ctrl(window, L"BUTTON", L"清除学习数据", BS_PUSHBUTTON | WS_TABSTOP,
                     m, y, spx(126, ui->dpi), spx(32, ui->dpi), ui->body_font, kClear);
            ui->status_label = add_ctrl(window, L"STATIC", L"词频仅保存在当前输入法会话内存",
                                        SS_LEFT | SS_CENTERIMAGE,
                                        m + spx(138, ui->dpi), y, cw - spx(138, ui->dpi),
                                        spx(32, ui->dpi), ui->caption_font, kStatus);

            SendMessageW(learning, BM_SETCHECK, read_setting(L"Learning") ? BST_CHECKED : BST_UNCHECKED, 0);
            SendMessageW(privacy, BM_SETCHECK, read_setting(L"Private") ? BST_CHECKED : BST_UNCHECKED, 0);

            // Fit client area cleanly to DPI-scaled content
            RECT target{0, 0, m * 2 + cw, y + spx(54, ui->dpi)};
            AdjustWindowRectEx(&target, GetWindowLongW(window, GWL_STYLE), FALSE,
                               GetWindowLongW(window, GWL_EXSTYLE));
            SetWindowPos(window, nullptr, 0, 0, target.right - target.left,
                         target.bottom - target.top, SWP_NOMOVE | SWP_NOZORDER);
            return 0;
        }
        case WM_CTLCOLORSTATIC:
        case WM_CTLCOLORBTN: {
            if (!ui || !ui->bg_brush) break;
            auto dc = reinterpret_cast<HDC>(wp);
            const auto ctrl = reinterpret_cast<HWND>(lp);
            const int id = GetDlgCtrlID(ctrl);
            SetBkColor(dc, ui->bg_color);
            SetTextColor(dc, id == kStatus ? ui->muted_color : ui->text_color);
            return reinterpret_cast<LRESULT>(ui->bg_brush);
        }
        case WM_ERASEBKGND: {
            if (!ui || !ui->bg_brush) break;
            RECT rc{};
            GetClientRect(window, &rc);
            FillRect(reinterpret_cast<HDC>(wp), &rc, ui->bg_brush);
            return 1;
        }
        case WM_COMMAND: {
            const auto command = LOWORD(wp);
            const auto code = HIWORD(wp);
            if (command == kThemeCombo && code == CBN_SELCHANGE && ui && ui->theme_combo) {
                const LRESULT sel = SendMessageW(ui->theme_combo, CB_GETCURSEL, 0, 0);
                if (sel >= 0 && sel <= 2) {
                    if (!save(L"Theme", static_cast<DWORD>(sel))) failed(window);
                    else set_status(ui, L"已保存配色主题，下次打字生效");
                }
                return 0;
            }
            if (code != BN_CLICKED) break;
            if (command == kLayoutHorizontal || command == kLayoutVertical) {
                const DWORD vertical = (command == kLayoutVertical) ? 1U : 0U;
                if (!save(L"Layout", vertical)) failed(window);
                else set_status(ui, vertical ? L"已切换为竖排候选窗" : L"已切换为横排候选窗");
                return 0;
            }
            if (command == kClear) {
                if (!save(L"ClearGeneration", read_setting(L"ClearGeneration") + 1)) failed(window);
                else set_status(ui, L"已请求清除，活动会话下次按键时清空");
                return 0;
            }
            if (command == kLearning || command == kPrivacy) {
                const auto control = reinterpret_cast<HWND>(lp);
                const auto name = command == kLearning ? L"Learning" : L"Private";
                const bool checked = SendMessageW(control, BM_GETCHECK, 0, 0) == BST_CHECKED;
                if (!save(name, checked)) {
                    SendMessageW(control, BM_SETCHECK, checked ? BST_UNCHECKED : BST_CHECKED, 0);
                    failed(window);
                } else {
                    set_status(ui, L"设置已保存");
                }
                return 0;
            }
            break;
        }
        case WM_DESTROY:
            if (ui) {
                if (ui->title_font) DeleteObject(ui->title_font);
                if (ui->section_font) DeleteObject(ui->section_font);
                if (ui->body_font) DeleteObject(ui->body_font);
                if (ui->caption_font) DeleteObject(ui->caption_font);
                if (ui->bg_brush) DeleteObject(ui->bg_brush);
            }
            PostQuitMessage(0);
            return 0;
    }
    return DefWindowProcW(window, msg, wp, lp);
}
}  // namespace

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int show) {
    enable_dpi_awareness();
    SettingsUi ui{};
    WNDCLASSW klass{};
    klass.hInstance = instance;
    klass.lpszClassName = L"LexoraAlphaSettings";
    klass.lpfnWndProc = settings_proc;
    klass.hbrBackground = nullptr;
    klass.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    klass.hIcon = LoadIconW(instance, MAKEINTRESOURCEW(1));
    if (!RegisterClassW(&klass)) return 1;
    auto window = CreateWindowExW(WS_EX_CONTROLPARENT, klass.lpszClassName, L"Lexora 设置",
                                  WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                                  CW_USEDEFAULT, CW_USEDEFAULT, 460, 340,
                                  nullptr, nullptr, instance, &ui);
    if (!window) return 1;
    ShowWindow(window, show);
    UpdateWindow(window);
    MSG message{};
    while (GetMessageW(&message, nullptr, 0, 0) > 0) {
        if (IsDialogMessageW(window, &message)) continue;
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    return 0;
}
