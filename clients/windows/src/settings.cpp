#include "common.h"
#include "candidate_window.h"
#include "learning_log.h"
#include "learning_scope.h"
#include "personal_adapter.h"
#include "updater.h"
#include "version.h"

#include <algorithm>
#include <atomic>
#include <cstdio>
#include <initializer_list>
#include <mutex>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#pragma comment(linker, \
    "\"/manifestdependency:type='win32' name='Microsoft.Windows.Common-Controls' " \
    "version='6.0.0.0' processorArchitecture='amd64' publicKeyToken='6595b64144ccf1df' language='*'\"")

// candidate_window.h refers to these; the settings app reuses its renderer for the preview.
HINSTANCE g_module = nullptr;
std::atomic<long> g_objects{0};

namespace {

using lexora_ui::draw_line_text;
using lexora_ui::fill_rounded_rect_aa;
using lexora_ui::make_ui_font;
using lexora_ui::measure_text;
using lexora_ui::to_pixel;

constexpr UINT kFirstId = 1000;
constexpr UINT kMsgUpdateState = WM_APP + 1;
constexpr wchar_t kAppTitle[] = L"Lexora 设置";
constexpr const wchar_t* kVersion = lexora_version::kVersion;

enum Page : int { kLook, kInput, kPrivacy, kLearning, kSync, kAbout, kPageCount };
const wchar_t* const kPageNames[kPageCount] = {L"外观", L"输入", L"隐私与学习", L"学习进度", L"词库与同步", L"关于"};

enum class Kind { Nav, Segment, Toggle, Push, Danger };
enum class Action { None, Clear, RefreshLog, CheckUpdate, InstallUpdate, ImportAdapter, RemoveAdapter, ExportHabits };

struct Control {
    HWND hwnd = nullptr;
    Kind kind = Kind::Push;
    int page = -1;                     // -1: always visible (navigation)
    const wchar_t* setting = nullptr;  // value name under HKCU\Software\Lexora\Alpha
    DWORD value = 0;                   // segment option value, or the page a nav item opens
    bool inverted = false;             // toggle stored as an "...Off" value
    Action action = Action::None;
    std::wstring label;
    std::wstring name;  // row title, for the accessible name
    bool enabled = true;
    int width = 0;  // at 96 dpi
    RECT rc{};
    bool applied = false;
    bool applied_visible = false;
    RECT applied_rc{};
};

enum class RowKind { Setting, Preview, Banner, Tags, Keys, LearnOverview, AdapterProgress, LearnLog };

struct Row {
    int page = 0;
    RowKind kind = RowKind::Setting;
    std::wstring title;
    std::wstring sub;
    std::vector<std::wstring> items;  // tags or key caps
    bool warn = false;                // banner tone
    std::vector<size_t> controls;
    RECT rc{};
};

struct Colors {
    bool dark;
    COLORREF bg, card, card_border, text, sub, nav_sel, accent, on_accent;
    COLORREF seg_track, seg_border, seg_sel, seg_sel_border, toggle_off, toggle_knob;
    COLORREF preview_bg, button_bg, button_border, disabled_text;
    COLORREF ok_bg, ok_border, ok_icon, ok_text, warn_bg, warn_border, warn_icon, warn_text;
    COLORREF danger_bg, danger_border, danger_text, chip_bg, chip_border, chip_text, dot_on, dot_off;
};

Colors make_colors(bool dark) {
    if (dark) {
        return Colors{
            true,
            RGB(32, 32, 32), RGB(43, 43, 43), RGB(54, 54, 54), RGB(243, 243, 243), RGB(171, 171, 171),
            RGB(45, 45, 45), RGB(96, 205, 255), RGB(0, 43, 64),
            RGB(51, 51, 51), RGB(68, 68, 68), RGB(69, 69, 69), RGB(84, 84, 84), RGB(154, 154, 154),
            RGB(207, 207, 207),
            RGB(26, 26, 26), RGB(51, 51, 51), RGB(78, 78, 78), RGB(120, 120, 120),
            RGB(31, 51, 38), RGB(46, 90, 61), RGB(108, 203, 143), RGB(201, 215, 206),
            RGB(58, 46, 20), RGB(107, 83, 32), RGB(241, 196, 106), RGB(241, 217, 168),
            RGB(58, 38, 38), RGB(122, 59, 59), RGB(255, 180, 180),
            RGB(51, 51, 51), RGB(68, 68, 68), RGB(226, 228, 231),
            RGB(108, 203, 143), RGB(138, 143, 150),
        };
    }
    return Colors{
        false,
        RGB(243, 244, 246), RGB(255, 255, 255), RGB(229, 231, 235), RGB(31, 35, 40), RGB(92, 99, 112),
        RGB(227, 230, 234), RGB(0, 103, 192), RGB(255, 255, 255),
        RGB(238, 240, 243), RGB(225, 228, 232), RGB(255, 255, 255), RGB(214, 218, 224), RGB(138, 146, 156),
        RGB(92, 99, 112),
        RGB(233, 237, 242), RGB(255, 255, 255), RGB(205, 210, 216), RGB(160, 166, 174),
        RGB(227, 243, 232), RGB(191, 227, 203), RGB(30, 122, 69), RGB(30, 77, 46),
        RGB(255, 244, 224), RGB(241, 210, 154), RGB(138, 90, 0), RGB(90, 58, 0),
        RGB(253, 236, 236), RGB(232, 180, 180), RGB(164, 38, 44),
        RGB(241, 243, 246), RGB(221, 225, 230), RGB(61, 68, 77),
        RGB(30, 122, 69), RGB(107, 116, 128),
    };
}

struct UpdateState {
    std::mutex mu;
    bool busy = false;
    bool has_update = false;
    bool launch_ready = false;
    lexora_updater::ReleaseInfo latest;
    std::wstring summary = L"仅在你手动点击时联网检查 GitHub Release，安装前自动校验 SHA-256";
    std::wstring downloaded_exe;
    std::atomic<bool> cancel{false};
    std::thread worker;
};

struct Ui {
    HWND hwnd = nullptr;
    UINT dpi = 96;
    int page = kLook;
    Colors c = make_colors(false);
    HFONT title = nullptr;
    HFONT heading = nullptr;
    HFONT body = nullptr;
    HFONT body_bold = nullptr;
    HFONT sub = nullptr;
    HFONT caption = nullptr;
    HFONT keycap = nullptr;
    HFONT icon = nullptr;
    HFONT icon_big = nullptr;
    std::vector<Control> controls;
    std::vector<Row> rows;
    RECT status_panel{};
    std::wstring status;
    int status_page = -1;
    RECT status_rc{};
    int content_height = 0;  // tallest page, used to size the window
    int page_height = 0;     // the open page, for scrolling
    int scroll = 0;          // content scroll offset in pixels
    bool in_layout = false;
    bool show_focus = false;  // only show keyboard focus ring on Tab / arrow navigation
    size_t update_row = static_cast<size_t>(-1);
    size_t check_btn = static_cast<size_t>(-1);
    size_t install_btn = static_cast<size_t>(-1);
    size_t adapter_row = static_cast<size_t>(-1);
    size_t adapter_remove_btn = static_cast<size_t>(-1);
    UpdateState updater;
    lexora_adapter::AdapterStatus adapter;
    lexora_learning::Summary learning;
    lexora_ui::CandidateWindow preview;
};

WNDPROC g_button_proc = nullptr;

void set_focus_cue(Ui& ui, bool visible) {
    const bool changed = ui.show_focus != visible;
    ui.show_focus = visible;
    if (ui.hwnd) {
        SendMessageW(ui.hwnd, WM_CHANGEUISTATE,
                     MAKEWPARAM(visible ? UIS_CLEAR : UIS_SET, UISF_HIDEFOCUS), 0);
    }
    if (changed && ui.hwnd) {
        HWND focused = GetFocus();
        if (focused && IsChild(ui.hwnd, focused)) {
            InvalidateRect(focused, nullptr, FALSE);
        }
    }
}

LRESULT CALLBACK button_subclass_proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    if (msg == WM_ERASEBKGND) return 1;
    if (msg == WM_LBUTTONDOWN || msg == WM_LBUTTONDBLCLK || msg == WM_RBUTTONDOWN) {
        HWND parent = GetParent(hwnd);
        if (parent) {
            if (auto* ui = reinterpret_cast<Ui*>(GetWindowLongPtrW(parent, GWLP_USERDATA))) {
                set_focus_cue(*ui, false);
            }
        }
    }
    return CallWindowProcW(g_button_proc, hwnd, msg, wp, lp);
}

int spx(int px, UINT dpi) {
    return MulDiv(px, static_cast<int>(dpi), 96);
}

void enable_dpi_awareness() {
    using SetDpiCtxFn = BOOL(WINAPI*)(HANDLE);
    if (auto user32 = GetModuleHandleW(L"user32.dll")) {
        if (auto fn = reinterpret_cast<SetDpiCtxFn>(
                reinterpret_cast<void*>(GetProcAddress(user32, "SetProcessDpiAwarenessContext")))) {
            // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 == (HANDLE)-4
            fn(reinterpret_cast<HANDLE>(static_cast<INT_PTR>(-4)));
        }
    }
}

UINT window_dpi(HWND hwnd) {
    using GetDpiForWindowFn = UINT(WINAPI*)(HWND);
    if (auto user32 = GetModuleHandleW(L"user32.dll")) {
        if (auto fn = reinterpret_cast<GetDpiForWindowFn>(
                reinterpret_cast<void*>(GetProcAddress(user32, "GetDpiForWindow")))) {
            const UINT dpi = fn(hwnd);
            if (dpi >= 72) return dpi;
        }
    }
    HDC dc = GetDC(hwnd);
    const int dpi = dc ? GetDeviceCaps(dc, LOGPIXELSY) : 96;
    if (dc) ReleaseDC(hwnd, dc);
    return dpi >= 72 ? static_cast<UINT>(dpi) : 96U;
}

void set_dark_title(HWND hwnd, bool dark) {
    using DwmSetWindowAttributeFn = HRESULT(WINAPI*)(HWND, DWORD, LPCVOID, DWORD);
    static const auto set_attr = []() -> DwmSetWindowAttributeFn {
        if (auto dwm = LoadLibraryExW(L"dwmapi.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
            return reinterpret_cast<DwmSetWindowAttributeFn>(
                reinterpret_cast<void*>(GetProcAddress(dwm, "DwmSetWindowAttribute")));
        }
        return nullptr;
    }();
    if (set_attr) {
        const BOOL value = dark ? TRUE : FALSE;
        set_attr(hwnd, 20 /* DWMWA_USE_IMMERSIVE_DARK_MODE */, &value, sizeof(value));
    }
    using SetWindowThemeFn = HRESULT(WINAPI*)(HWND, LPCWSTR, LPCWSTR);
    static const auto set_theme = []() -> SetWindowThemeFn {
        if (auto uxt = LoadLibraryExW(L"uxtheme.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
            return reinterpret_cast<SetWindowThemeFn>(
                reinterpret_cast<void*>(GetProcAddress(uxt, "SetWindowTheme")));
        }
        return nullptr;
    }();
    if (set_theme) set_theme(hwnd, dark ? L"DarkMode_Explorer" : L"Explorer", nullptr);
}

bool save(const wchar_t* name, DWORD value) {
    HKEY key = nullptr;
    if (RegCreateKeyExW(HKEY_CURRENT_USER, kSettingsKey, 0, nullptr, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE,
                        nullptr, &key, nullptr) != ERROR_SUCCESS)
        return false;
    const auto status =
        RegSetValueExW(key, name, 0, REG_DWORD, reinterpret_cast<const BYTE*>(&value), sizeof(value));
    RegCloseKey(key);
    return status == ERROR_SUCCESS;
}

bool toggle_on(const Control& ctl) {
    const DWORD stored = read_setting(ctl.setting);
    return ctl.inverted ? stored == 0 : stored != 0;
}

bool segment_selected(const Control& ctl) {
    DWORD stored = read_setting(ctl.setting);
    if (stored > 2) stored = 0;  // unknown values fall back to the default option
    return stored == ctl.value;
}

int font_percent(DWORD scale) {
    return scale == 1 ? 90 : (scale == 2 ? 120 : 100);
}

// ---- Page model -----------------------------------------------------------

constexpr size_t kNoRow = static_cast<size_t>(-1);

size_t add_row(Ui& ui, int page, RowKind kind, std::wstring title, std::wstring sub = {}) {
    Row row{};
    row.page = page;
    row.kind = kind;
    row.title = std::move(title);
    row.sub = std::move(sub);
    ui.rows.push_back(std::move(row));
    return ui.rows.size() - 1;
}

void add_control(Ui& ui, size_t row, Control ctl) {
    ctl.page = row == kNoRow ? -1 : ui.rows[row].page;
    if (row != kNoRow) ctl.name = ui.rows[row].title;
    ui.controls.push_back(std::move(ctl));
    if (row != kNoRow) ui.rows[row].controls.push_back(ui.controls.size() - 1);
}

void add_segments(Ui& ui, size_t row, const wchar_t* setting,
                  std::initializer_list<std::pair<const wchar_t*, DWORD>> options) {
    for (const auto& option : options) {
        Control ctl{};
        ctl.kind = Kind::Segment;
        ctl.setting = setting;
        ctl.value = option.second;
        ctl.label = option.first;
        ctl.width = 28 + 14 * static_cast<int>(wcslen(option.first));
        add_control(ui, row, std::move(ctl));
    }
}

void add_toggle(Ui& ui, size_t row, const wchar_t* setting, bool inverted = false) {
    Control ctl{};
    ctl.kind = Kind::Toggle;
    ctl.setting = setting;
    ctl.inverted = inverted;
    ctl.width = 84;
    add_control(ui, row, std::move(ctl));
}

void add_push(Ui& ui, size_t row, const wchar_t* label, Kind kind, Action action, bool enabled) {
    Control ctl{};
    ctl.kind = kind;
    ctl.label = label;
    ctl.action = action;
    ctl.enabled = enabled;
    ctl.width = 32 + 14 * static_cast<int>(wcslen(label));
    add_control(ui, row, std::move(ctl));
}

struct KeyRow {
    const wchar_t* title;
    const wchar_t* sub;
    const wchar_t* keys[2];
};

void build_model(Ui& ui) {
    for (int p = 0; p < kPageCount; ++p) {
        Control nav{};
        nav.kind = Kind::Nav;
        nav.value = static_cast<DWORD>(p);
        nav.label = kPageNames[p];
        nav.name = kPageNames[p];
        add_control(ui, kNoRow, std::move(nav));
    }

    // 外观
    add_row(ui, kLook, RowKind::Preview, L"实时预览 · 改动在下一次按键时生效");
    size_t r = add_row(ui, kLook, RowKind::Setting, L"排布方向", L"横排省空间，竖排适合长候选");
    add_segments(ui, r, L"Layout", {{L"横排", 0}, {L"竖排", 1}});
    r = add_row(ui, kLook, RowKind::Setting, L"配色", L"跟随系统会随 Windows 浅色/深色切换");
    add_segments(ui, r, L"Theme", {{L"跟随系统", 0}, {L"浅色", 1}, {L"深色", 2}});
    r = add_row(ui, kLook, RowKind::Setting, L"候选字号", L"高分屏或远距离阅读时调大");
    add_segments(ui, r, L"FontScale", {{L"小", 1}, {L"标准", 0}, {L"大", 2}});
    r = add_row(ui, kLook, RowKind::Setting, L"显示按键提示", L"首选是英文纠错或补全时，提示 Enter 原样上屏");
    add_toggle(ui, r, L"KeyHintOff", true);
    r = add_row(ui, kLook, RowKind::Setting, L"切换中英时在光标旁提示", L"Ctrl+空格后显示“中 / A”，0.8 秒后消失");
    add_toggle(ui, r, L"ModeHint");

    // 输入: algorithm switches + key reference
    r = add_row(ui, kInput, RowKind::Setting, L"拼音方案", L"支持全拼、小鹤双拼与微软双拼，改动后下一次按键生效");
    add_segments(ui, r, L"Shuangpin", {{L"全拼", 0}, {L"小鹤双拼", 1}, {L"微软双拼", 2}});
    r = add_row(ui, kInput, RowKind::Setting, L"智能输入增强", L"启用错拼纠正、简拼扩展、中英混输与上下文排序（关闭则回退原生 Rime）");
    add_toggle(ui, r, L"IntelligenceOff", true);
    r = add_row(ui, kInput, RowKind::Setting, L"离线神经上下文模型", L"本地 CPU 运行 INT8 语言模型消歧同音词，完全离线，异常自动回退");
    add_toggle(ui, r, L"NeuralModelOff", true);
    r = add_row(ui, kInput, RowKind::Setting, L"模糊音容错", L"兼容 zh/z、ch/c、sh/s、n/l、in/ing、en/eng 等常见模糊音");
    add_toggle(ui, r, L"FuzzyPinyin");
    r = add_row(ui, kInput, RowKind::Setting, L"繁体中文输出", L"自动按地区常用词映射输出繁体候选");
    add_toggle(ui, r, L"Traditional");
    r = add_row(ui, kInput, RowKind::Setting, L"上下文下一词联想", L"根据当前上下文预测下一词，密码框与隐私模式自动禁用");
    add_toggle(ui, r, L"NextWordOff", true);
    r = add_row(ui, kInput, RowKind::Setting, L"单击 Shift 切换中英文", L"轻按并松开 Shift 键切换中/英文模式，组合键输入大写不受影响");
    add_toggle(ui, r, L"ShiftToggleOff", true);

    static const KeyRow kKeys[] = {
        {L"切换中文 / 英文", L"任务栏的输入法图标同步切换；支持单击 Shift 或 Ctrl+空格", {L"Shift", L"Ctrl+空格"}},
        {L"选择候选", L"空格选首选，数字键选对应候选", {L"空格", L"1–5"}},
        {L"翻页", L"每页 5 个候选，支持方向键和 PgUp / PgDn", {L"↑↓←→", L"PgUp/PgDn"}},
        {L"原样上屏字母", L"不转成中文，直接输入打过的字母", {L"Enter", nullptr}},
        {L"删除 / 取消", L"退格删一个字母，Esc 取消本次输入", {L"Backspace", L"Esc"}},
        {L"拼音分隔", L"在有歧义的拼音之间切开，如 xi'an", {L"'", nullptr}},
        {L"标点", L"始终输出英文半角标点，先上屏当前首选", {nullptr, nullptr}},
    };
    for (const auto& k : kKeys) {
        r = add_row(ui, kInput, RowKind::Keys, k.title, k.sub);
        for (const wchar_t* key : k.keys) {
            if (key) ui.rows[r].items.emplace_back(key);
        }
    }

    // 隐私与学习
    add_row(ui, kPrivacy, RowKind::Banner, L"你输入的内容不会离开这台电脑",
            L"输入法核心不含任何联网代码。开启学习后，词频与学习日志仅以 Windows DPAPI 加密保存在本机，随时可一键清空。");
    r = add_row(ui, kPrivacy, RowKind::Setting, L"隐私模式", L"暂停词频学习和个性化排序，候选窗显示盾牌标记");
    add_toggle(ui, r, L"Private");
    r = add_row(ui, kPrivacy, RowKind::Setting, L"允许学习词频（全场景）",
                L"默认开启，所有非密码/PIN 输入框上屏即学，撤销时可回滚本次增量，仅以 DPAPI 加密存本机");
    add_toggle(ui, r, lexora_learning::kLearningOffSetting, true);
    r = add_row(ui, kPrivacy, RowKind::Tags, L"这些输入框里始终停用中文组字与学习",
                L"仅排除应用标记的密码与 PIN 框；需要临时暂停学习时请开启上方「隐私模式」。");
    static const wchar_t* const kTags[] = {L"密码", L"PIN"};
    for (const wchar_t* tag : kTags) ui.rows[r].items.emplace_back(tag);
    r = add_row(ui, kPrivacy, RowKind::Setting, L"清除学习数据", L"清空本机加密学习日志与已记录词频，无法撤销");
    add_push(ui, r, L"清除…", Kind::Danger, Action::Clear, true);

    // 学习进度与学习日志
    add_row(ui, kLearning, RowKind::LearnOverview, L"学习概览",
            L"全场景支持中文和自定义英文词（如 nodeseek），成功上屏立即学习，撤销时回滚本次增量 · DPAPI 加密");
    add_row(ui, kLearning, RowKind::AdapterProgress, L"神经个人习惯模型 · 实时演化进度",
            L"展示冻结基座上的 PersonalAdapter 训练步数、归档同步进度与后台自动同步状态");
    r = add_row(ui, kLearning, RowKind::Setting, L"学习日志", L"自动按最近学习时间排序，刚学过的词移到顶部");
    add_push(ui, r, L"刷新", Kind::Push, Action::RefreshLog, true);
    add_push(ui, r, L"清空…", Kind::Danger, Action::Clear, true);
    add_row(ui, kLearning, RowKind::LearnLog, L"最近学到的词条");

    // 词库与同步：已接入个人习惯模型导入与习惯导出；完整词库同步待后续版本接入
    add_row(ui, kSync, RowKind::Banner, L"个人习惯模型已支持本机导入与热切换",
            L"可在此导入自托管 VPS 训练的 PersonalAdapter (.lxmd) 或导出本机脱敏习惯 JSONL；端到端词库同步将在后续版本接入。");
    ui.adapter_row = add_row(ui, kSync, RowKind::Setting, L"个人习惯模型（PersonalAdapter）", ui.adapter.summary);
    add_push(ui, ui.adapter_row, L"导入模型…", Kind::Push, Action::ImportAdapter, true);
    add_push(ui, ui.adapter_row, L"移除", Kind::Danger, Action::RemoveAdapter, ui.adapter.installed);
    ui.adapter_remove_btn = ui.controls.size() - 1;
    r = add_row(ui, kSync, RowKind::Setting, L"导出本机习惯数据",
                L"将本机已确认学习词条导出为脱敏 JSONL，可直接放入自托管 1C2G VPS 归档训练");
    add_push(ui, r, L"导出 JSONL…", Kind::Push, Action::ExportHabits, true);
    r = add_row(ui, kSync, RowKind::Setting, L"本机加密词库", L"导入 TXT、CSV、JSON 或 Rime 词典（即将接入）");
    add_push(ui, r, L"导入…", Kind::Push, Action::None, false);
    add_push(ui, r, L"导出…", Kind::Push, Action::None, false);
    r = add_row(ui, kSync, RowKind::Setting, L"端到端加密同步", L"只同步词库，端到端加密，服务器由你自己部署（即将接入）");
    add_push(ui, r, L"连接服务器…", Kind::Push, Action::None, false);

    // 关于
    add_row(ui, kAbout, RowKind::Setting, L"Lexora 拼音",
            std::wstring(L"版本 ") + kVersion + L" · Windows 桌面 Alpha");
    ui.update_row = add_row(ui, kAbout, RowKind::Setting, L"软件更新", ui.updater.summary);
    add_push(ui, ui.update_row, L"检查更新", Kind::Push, Action::CheckUpdate, true);
    ui.check_btn = ui.controls.size() - 1;
    add_push(ui, ui.update_row, L"下载并安装", Kind::Push, Action::InstallUpdate, false);
    ui.install_btn = ui.controls.size() - 1;
    r = add_row(ui, kAbout, RowKind::Setting, L"开发者模式", L"在候选窗显示实际构建版本；普通输入框还可查看候选评分与学习状态，不写入诊断日志");
    add_toggle(ui, r, lexora_version::kDevModeSetting);
    add_row(ui, kAbout, RowKind::Setting, L"离线运行", L"输入法核心不含联网代码；仅在手动点击检查更新时访问 GitHub Release");
    add_row(ui, kAbout, RowKind::Setting, L"设置保存位置", L"当前用户注册表 HKCU\\Software\\Lexora\\Alpha");
}

void create_controls(Ui& ui) {
    for (size_t i = 0; i < ui.controls.size(); ++i) {
        auto& ctl = ui.controls[i];
        const auto id = static_cast<INT_PTR>(kFirstId + static_cast<UINT>(i));
        ctl.hwnd = CreateWindowExW(0, L"BUTTON", ctl.label.c_str(), WS_CHILD | WS_TABSTOP | BS_OWNERDRAW | BS_NOTIFY, 0, 0, 0, 0,
                                   ui.hwnd, reinterpret_cast<HMENU>(id), GetModuleHandleW(nullptr), nullptr);
        if (ctl.hwnd) {
            const auto prev = reinterpret_cast<WNDPROC>(
                SetWindowLongPtrW(ctl.hwnd, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(button_subclass_proc)));
            if (!g_button_proc && prev && prev != button_subclass_proc) g_button_proc = prev;
            if (!ctl.enabled) EnableWindow(ctl.hwnd, FALSE);
        }
    }
}

// Window text doubles as the accessible name, so it carries the state too.
void update_names(Ui& ui) {
    for (auto& ctl : ui.controls) {
        if (!ctl.hwnd) continue;
        std::wstring text;
        switch (ctl.kind) {
            case Kind::Nav:
                text = ctl.label;
                break;
            case Kind::Segment:
                text = ctl.name + L"：" + ctl.label + (segment_selected(ctl) ? L"（已选）" : L"");
                break;
            case Kind::Toggle:
                text = ctl.name + (toggle_on(ctl) ? L"：开" : L"：关");
                break;
            case Kind::Push:
            case Kind::Danger:
                text = ctl.name + L"：" + ctl.label;
                break;
        }
        SetWindowTextW(ctl.hwnd, text.c_str());
    }
}

void release_fonts(Ui& ui) {
    HFONT* all[] = {&ui.title, &ui.heading, &ui.body, &ui.body_bold, &ui.sub,
                    &ui.caption, &ui.keycap, &ui.icon, &ui.icon_big};
    for (HFONT* f : all) {
        if (*f) {
            DeleteObject(*f);
            *f = nullptr;
        }
    }
}

void make_fonts(Ui& ui) {
    release_fonts(ui);
    const auto* face = lexora_ui::kCjkFace;
    ui.title = make_ui_font(ui.dpi, 195, FW_SEMIBOLD, face);
    ui.heading = make_ui_font(ui.dpi, 110, FW_SEMIBOLD, face);
    ui.body = make_ui_font(ui.dpi, 105, FW_NORMAL, face);
    ui.body_bold = make_ui_font(ui.dpi, 105, FW_SEMIBOLD, face);
    ui.sub = make_ui_font(ui.dpi, 90, FW_NORMAL, face);
    ui.caption = make_ui_font(ui.dpi, 85, FW_NORMAL, face);
    ui.keycap = make_ui_font(ui.dpi, 85, FW_SEMIBOLD, lexora_ui::kLatinFace);
    ui.icon = make_ui_font(ui.dpi, 90, FW_NORMAL, lexora_ui::kIconFace);
    ui.icon_big = make_ui_font(ui.dpi, 150, FW_NORMAL, lexora_ui::kIconFace);
}

// ---- Layout ---------------------------------------------------------------

constexpr int kNavWidth = 232;
constexpr int kClientWidth = 940;

constexpr size_t kMaxVisibleLogRows = 50;

void compute_layout(Ui& ui) {
    const UINT d = ui.dpi;
    const auto s = [d](int v) { return spx(v, d); };

    // Navigation column
    int ny = s(12);
    for (auto& ctl : ui.controls) {
        if (ctl.kind != Kind::Nav) continue;
        ctl.rc = {s(12), ny, s(kNavWidth - 12), ny + s(36)};
        ny += s(38);
    }
    ui.status_panel = {s(12), ny + s(24), s(kNavWidth - 12), ny + s(24) + s(132)};

    RECT client{};
    GetClientRect(ui.hwnd, &client);
    const int x0 = s(kNavWidth + 20);
    const int x1 = std::max(x0 + s(320), static_cast<int>(client.right) - s(32));
    int tallest = static_cast<int>(ui.status_panel.bottom) + s(16);

    for (int p = 0; p < kPageCount; ++p) {
        const int offset = p == ui.page ? ui.scroll : 0;  // only the open page scrolls
        int y = s(12) + s(48) - offset;  // page title above
        int capped_y = y;
        for (auto& row : ui.rows) {
            if (row.page != p) continue;
            int h = s(56);
            int capped_h = h;
            switch (row.kind) {
                case RowKind::Preview: h = capped_h = s(196); break;
                case RowKind::Banner: h = capped_h = s(row.warn ? 68 : 80); break;
                case RowKind::Tags: h = capped_h = s(100); break;
                case RowKind::LearnOverview: h = capped_h = s(138); break;
                case RowKind::AdapterProgress: h = capped_h = s(162); break;
                case RowKind::LearnLog: {
                    const size_t shown = std::min(ui.learning.entries.size(), kMaxVisibleLogRows);
                    h = shown == 0 ? s(112) : static_cast<int>(shown) * s(54) + s(12);
                    const size_t fit_rows = std::min<size_t>(shown, 5);
                    capped_h = fit_rows == 0 ? s(112) : static_cast<int>(fit_rows) * s(54) + s(12);
                    break;
                }
                case RowKind::Setting:
                case RowKind::Keys: break;
            }
            row.rc = {x0, y, x1, y + h};

            // Controls, right-aligned and vertically centred in the row.
            int cx = x1 - s(18);
            for (auto it = row.controls.rbegin(); it != row.controls.rend(); ++it) {
                auto& ctl = ui.controls[*it];
                const int w = s(ctl.width);
                const int ch = ctl.kind == Kind::Toggle ? s(28) : s(32);
                const int cy = y + (h - ch) / 2;
                const bool segment = ctl.kind == Kind::Segment;
                if (segment && it == row.controls.rbegin()) cx -= s(2);  // track padding
                ctl.rc = {cx - w, cy, cx, cy + ch};
                cx -= w + (segment ? 0 : s(8));
            }
            y += h + s(8);
            capped_y += capped_h + s(8);
        }
        if (p == ui.status_page) {
            ui.status_rc = {x0 + s(4), y, x1, y + s(24)};
            y += s(32);
            capped_y += s(32);
        }
        const int bottom = y + offset + s(12);
        const int capped_bottom = capped_y + offset + s(12);
        if (p == ui.page) ui.page_height = bottom;
        tallest = std::max(tallest, capped_bottom);
    }
    ui.content_height = tallest;
}

void apply_control_positions(Ui& ui) {
    int pending = 0;
    for (const auto& ctl : ui.controls) {
        if (!ctl.hwnd) continue;
        const bool visible = ctl.page < 0 || ctl.page == ui.page;
        if (!ctl.applied || ctl.applied_visible != visible || !EqualRect(&ctl.applied_rc, &ctl.rc)) {
            ++pending;
        }
    }
    if (pending == 0) return;

    HDWP batch = BeginDeferWindowPos(pending);
    for (auto& ctl : ui.controls) {
        if (!ctl.hwnd) continue;
        const bool visible = ctl.page < 0 || ctl.page == ui.page;
        const bool vis_changed = !ctl.applied || ctl.applied_visible != visible;
        const bool rc_changed = !ctl.applied || !EqualRect(&ctl.applied_rc, &ctl.rc);
        if (!vis_changed && !rc_changed) continue;
        UINT flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_NOREDRAW;
        if (vis_changed) flags |= visible ? SWP_SHOWWINDOW : SWP_HIDEWINDOW;
        const int w = ctl.rc.right - ctl.rc.left;
        const int h = ctl.rc.bottom - ctl.rc.top;
        if (batch) {
            batch = DeferWindowPos(batch, ctl.hwnd, nullptr, ctl.rc.left, ctl.rc.top, w, h, flags);
        } else {
            SetWindowPos(ctl.hwnd, nullptr, ctl.rc.left, ctl.rc.top, w, h, flags);
        }
        ctl.applied = true;
        ctl.applied_visible = visible;
        ctl.applied_rc = ctl.rc;
    }
    if (batch) EndDeferWindowPos(batch);
}

int client_height(const Ui& ui) {
    RECT client{};
    GetClientRect(ui.hwnd, &client);
    return static_cast<int>(client.bottom - client.top);
}

// Lays out the open page at the current scroll offset, keeps the offset in range and
// shows the vertical scroll bar only when the page is taller than the window.
void layout(Ui& ui) {
    if (ui.in_layout) return;
    ui.in_layout = true;
    compute_layout(ui);
    const int view = client_height(ui);
    const int max_scroll = std::max(0, ui.page_height - view);
    const int clamped = std::clamp(ui.scroll, 0, max_scroll);
    if (clamped != ui.scroll) {
        ui.scroll = clamped;
        compute_layout(ui);
    }
    SCROLLINFO si{};
    si.cbSize = sizeof(si);
    si.fMask = SIF_RANGE | SIF_PAGE | SIF_POS;
    si.nMin = 0;
    si.nMax = std::max(0, ui.page_height - 1);
    si.nPage = static_cast<UINT>(std::max(0, view));
    si.nPos = ui.scroll;
    SetScrollInfo(ui.hwnd, SB_VERT, &si, TRUE);
    // Showing or hiding the vertical scrollbar changes the client width.
    compute_layout(ui);
    apply_control_positions(ui);
    ui.in_layout = false;
}

void scroll_to(Ui& ui, int offset) {
    const int view = client_height(ui);
    const int max_scroll = std::max(0, ui.page_height - view);
    const int clamped = std::clamp(offset, 0, max_scroll);
    if (clamped == ui.scroll) return;
    ui.scroll = clamped;
    layout(ui);
    RedrawWindow(ui.hwnd, nullptr, nullptr, RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_UPDATENOW);
}

// Keyboard focus on a control below or above the visible area scrolls it into view.
void reveal(Ui& ui, size_t index) {
    if (index >= ui.controls.size()) return;
    const Control& ctl = ui.controls[index];
    if (ctl.page < 0) return;
    const int margin = spx(12, ui.dpi);
    const int view = client_height(ui);
    if (ctl.rc.top < margin) {
        scroll_to(ui, ui.scroll + static_cast<int>(ctl.rc.top) - margin);
    } else if (ctl.rc.bottom > view - margin) {
        scroll_to(ui, ui.scroll + static_cast<int>(ctl.rc.bottom) - (view - margin));
    }
}

void fit_window(Ui& ui) {
    layout(ui);
    RECT target{0, 0, spx(kClientWidth, ui.dpi), ui.content_height};
    using AdjustForDpiFn = BOOL(WINAPI*)(LPRECT, DWORD, BOOL, DWORD, UINT);
    const auto style = static_cast<DWORD>(GetWindowLongW(ui.hwnd, GWL_STYLE));
    const auto ex = static_cast<DWORD>(GetWindowLongW(ui.hwnd, GWL_EXSTYLE));
    AdjustForDpiFn adjust = nullptr;
    if (auto user32 = GetModuleHandleW(L"user32.dll")) {
        adjust = reinterpret_cast<AdjustForDpiFn>(
            reinterpret_cast<void*>(GetProcAddress(user32, "AdjustWindowRectExForDpi")));
    }
    if (adjust) {
        adjust(&target, style, FALSE, ex, ui.dpi);
    } else {
        AdjustWindowRectEx(&target, style, FALSE, ex);
    }
    int width = target.right - target.left;
    int height = target.bottom - target.top;
    RECT current{};
    GetWindowRect(ui.hwnd, &current);
    int left = current.left;
    int top = current.top;
    MONITORINFO mi{};
    mi.cbSize = sizeof(mi);
    if (GetMonitorInfoW(MonitorFromWindow(ui.hwnd, MONITOR_DEFAULTTONEAREST), &mi)) {
        // Never taller or wider than the work area; the page scrolls instead.
        const RECT& work = mi.rcWork;
        width = std::min(width, static_cast<int>(work.right - work.left));
        height = std::min(height, static_cast<int>(work.bottom - work.top));
        left = std::clamp(left, static_cast<int>(work.left), static_cast<int>(work.right) - width);
        top = std::clamp(top, static_cast<int>(work.top), static_cast<int>(work.bottom) - height);
    }
    SetWindowPos(ui.hwnd, nullptr, left, top, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
    layout(ui);
}

// ---- Painting -------------------------------------------------------------

class Canvas {
public:
    Canvas(HDC target, int width, int height) : w_(width), h_(height) {
        if (w_ <= 0 || h_ <= 0) return;
        BITMAPINFO bmi{};
        bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        bmi.bmiHeader.biWidth = w_;
        bmi.bmiHeader.biHeight = -h_;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        void* bits = nullptr;
        bmp_ = CreateDIBSection(target, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0);
        if (!bmp_ || !bits) return;
        px_ = static_cast<uint32_t*>(bits);
        dc_ = CreateCompatibleDC(target);
        if (dc_) {
            old_ = SelectObject(dc_, bmp_);
            SetBkMode(dc_, TRANSPARENT);
        }
    }
    ~Canvas() {
        if (dc_) {
            SelectObject(dc_, old_);
            DeleteDC(dc_);
        }
        if (bmp_) DeleteObject(bmp_);
    }
    Canvas(const Canvas&) = delete;
    Canvas& operator=(const Canvas&) = delete;

    bool ok() const { return dc_ && px_; }
    HDC dc() const { return dc_; }
    int width() const { return w_; }
    int height() const { return h_; }
    void clear(COLORREF c) { std::fill_n(px_, static_cast<size_t>(w_) * static_cast<size_t>(h_), to_pixel(c)); }
    void fill(const RECT& rc, float r, COLORREF c) { fill_rounded_rect_aa(px_, w_, h_, rc, r, c); }
    void card(const RECT& rc, float r, COLORREF border, COLORREF inside) {
        fill(rc, r, border);
        const RECT inner{rc.left + 1, rc.top + 1, rc.right - 1, rc.bottom - 1};
        fill(inner, r - 1.0f, inside);
    }
    void ring(const RECT& rc, float radius, float thickness, COLORREF color) {
        const int x0 = std::max(0, static_cast<int>(rc.left));
        const int y0 = std::max(0, static_cast<int>(rc.top));
        const int x1 = std::min(w_, static_cast<int>(rc.right));
        const int y1 = std::min(h_, static_cast<int>(rc.bottom));
        if (x0 >= x1 || y0 >= y1) return;
        const float rw = static_cast<float>(rc.right - rc.left) * 0.5f;
        const float rh = static_cast<float>(rc.bottom - rc.top) * 0.5f;
        const float r = std::clamp(radius, 0.0f, std::min(rw, rh));
        const float cx = static_cast<float>(rc.left) + rw;
        const float cy = static_cast<float>(rc.top) + rh;
        const float bx = rw - r;
        const float by = rh - r;
        const int sr = GetRValue(color);
        const int sg = GetGValue(color);
        const int sb = GetBValue(color);
        for (int y = y0; y < y1; ++y) {
            uint32_t* row = px_ + static_cast<size_t>(y) * static_cast<size_t>(w_);
            const float py = static_cast<float>(y) + 0.5f;
            const float dy = std::fabs(py - cy) - by;
            for (int x = x0; x < x1; ++x) {
                const float px = static_cast<float>(x) + 0.5f;
                const float dx = std::fabs(px - cx) - bx;
                const float qx = std::max(dx, 0.0f);
                const float qy = std::max(dy, 0.0f);
                const float dist = std::sqrt(qx * qx + qy * qy) + std::min(std::max(dx, dy), 0.0f) - r;
                const float outer_a = std::clamp(0.5f - dist, 0.0f, 1.0f);
                const float inner_a = std::clamp(0.5f + dist + thickness, 0.0f, 1.0f);
                const float alpha = std::min(outer_a, inner_a);
                if (alpha <= 0.0f) continue;
                const uint32_t dst = row[x];
                const int dr = static_cast<int>((dst >> 16) & 0xFFu);
                const int dg = static_cast<int>((dst >> 8) & 0xFFu);
                const int db = static_cast<int>(dst & 0xFFu);
                const int nr = static_cast<int>(static_cast<float>(dr) + static_cast<float>(sr - dr) * alpha + 0.5f);
                const int ng = static_cast<int>(static_cast<float>(dg) + static_cast<float>(sg - dg) * alpha + 0.5f);
                const int nb = static_cast<int>(static_cast<float>(db) + static_cast<float>(sb - db) * alpha + 0.5f);
                row[x] = (0xFFu << 24) | (static_cast<uint32_t>(nr) << 16) |
                         (static_cast<uint32_t>(ng) << 8) | static_cast<uint32_t>(nb);
            }
        }
    }

private:
    int w_ = 0;
    int h_ = 0;
    HBITMAP bmp_ = nullptr;
    HDC dc_ = nullptr;
    HGDIOBJ old_ = nullptr;
    uint32_t* px_ = nullptr;
};

RECT inset(const RECT& rc, int dx, int dy) {
    return RECT{rc.left + dx, rc.top + dy, rc.right - dx, rc.bottom - dy};
}

void draw_wrapped(HDC dc, HFONT font, COLORREF color, const std::wstring& text, RECT rc) {
    if (text.empty()) return;
    HGDIOBJ prev = SelectObject(dc, font);
    SetTextColor(dc, color);
    DrawTextW(dc, text.c_str(), static_cast<int>(text.size()), &rc, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);
    SelectObject(dc, prev);
}

void draw_ellipsis(HDC dc, HFONT font, COLORREF color, const std::wstring& text, RECT rc) {
    if (text.empty()) return;
    HGDIOBJ prev = SelectObject(dc, font);
    SetTextColor(dc, color);
    DrawTextW(dc, text.c_str(), static_cast<int>(text.size()), &rc,
              DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
    SelectObject(dc, prev);
}

lexora_ui::CandidateModel preview_model() {
    lexora_ui::CandidateModel m{};
    m.vertical = read_setting(L"Layout") == 1;
    m.theme = read_setting(L"Theme");
    m.font_percent = font_percent(read_setting(L"FontScale"));
    m.key_hint = read_setting(L"KeyHintOff") == 0;
    m.is_private = read_setting(L"Private") != 0;
    if (read_setting(lexora_version::kDevModeSetting)) m.dev_label = lexora_version::dev_label();
    m.preedit = L"ni hao";
    m.has_next = true;
    if (m.vertical) {
        m.candidates = {L"你好", L"拟好", L"你"};
    } else {
        m.candidates = {L"你好", L"拟好", L"你", L"尼", L"泥"};
    }
    return m;
}

void paint_preview(Ui& ui, Canvas& cv, const Row& row) {
    const auto s = [&ui](int v) { return spx(v, ui.dpi); };
    const RECT area{row.rc.left + s(16), row.rc.top + s(16), row.rc.right - s(16), row.rc.bottom - s(36)};
    const int aw = area.right - area.left;
    const int ah = area.bottom - area.top;
    const auto model = preview_model();
    UINT dpi = ui.dpi;
    SIZE size = ui.preview.measure_preview(cv.dc(), model, dpi);
    if (size.cx > 0 && size.cy > 0 && (size.cx > aw || size.cy > ah)) {
        // Shrink the illustration to fit; the real candidate window is drawn at full size.
        const double scale = std::min(static_cast<double>(aw) / static_cast<double>(size.cx),
                                      static_cast<double>(ah) / static_cast<double>(size.cy));
        dpi = std::max(48U, static_cast<UINT>(static_cast<double>(ui.dpi) * scale));
        size = ui.preview.measure_preview(cv.dc(), model, dpi);
    }
    const int x = area.left + (aw - static_cast<int>(size.cx)) / 2;
    const int y = area.top + (ah - static_cast<int>(size.cy)) / 2;
    ui.preview.render_preview(cv.dc(), x, y, model, dpi, ui.c.preview_bg);
    draw_line_text(cv.dc(), ui.caption, ui.c.sub, row.title,
                   RECT{row.rc.left, row.rc.bottom - s(32), row.rc.right, row.rc.bottom - s(10)}, DT_CENTER);
}

struct Label {
    HFONT font;
    COLORREF color;
    std::wstring text;
    RECT rc;
};

struct StatusLine {
    const wchar_t* text;
    bool on;
};

void paint(Ui& ui, HDC target) {
    RECT client{};
    GetClientRect(ui.hwnd, &client);
    Canvas cv(target, client.right - client.left, client.bottom - client.top);
    if (!cv.ok()) return;
    const auto& c = ui.c;
    const auto s = [&ui](int v) { return spx(v, ui.dpi); };
    const float r8 = static_cast<float>(s(8));
    HDC dc = cv.dc();

    // Pixel pass: surfaces first, text after.
    cv.clear(c.bg);
    cv.card(ui.status_panel, r8, c.card_border, c.card);

    std::vector<const Row*> visible;
    for (const auto& row : ui.rows) {
        if (row.page == ui.page) visible.push_back(&row);
    }
    for (const Row* row : visible) {
        switch (row->kind) {
            case RowKind::Banner:
                cv.card(row->rc, r8, row->warn ? c.warn_border : c.ok_border, row->warn ? c.warn_bg : c.ok_bg);
                break;
            case RowKind::Preview:
                cv.card(row->rc, r8, c.card_border, c.preview_bg);
                break;
            case RowKind::Setting:
            case RowKind::Tags:
            case RowKind::Keys:
            case RowKind::LearnOverview:
            case RowKind::LearnLog:
                cv.card(row->rc, r8, c.card_border, c.card);
                break;
        }
        // Segmented-control track behind each run of segment buttons.
        RECT track{};
        bool has_track = false;
        for (size_t index : row->controls) {
            const auto& ctl = ui.controls[index];
            if (ctl.kind != Kind::Segment) continue;
            if (!has_track) {
                track = ctl.rc;
                has_track = true;
            } else {
                track.left = std::min(track.left, ctl.rc.left);
                track.right = std::max(track.right, ctl.rc.right);
            }
        }
        if (has_track) cv.card(inset(track, -s(2), -s(2)), static_cast<float>(s(7)), c.seg_border, c.seg_track);
    }

    // Status panel dots
    const bool privacy = read_setting(L"Private") != 0;
    const bool learning =
        lexora_learning::is_learning_enabled(read_setting(lexora_learning::kLearningOffSetting)) && !privacy;
    const bool adapter_on = ui.adapter.installed;
    const bool sync_on = ui.adapter.auto_sync_running;
    const wchar_t* adapter_line =
        (adapter_on && sync_on) ? L"个人模型：实时同步中"
        : adapter_on ? L"个人模型：已热加载"
        : (sync_on ? L"个人模型：等待首轮训练" : L"个人模型：纯通用基座");
    const StatusLine lines[] = {
        {L"完全离线，无网络连接", true},
        {privacy ? L"隐私模式：开启" : L"隐私模式：关闭", privacy},
        {learning ? L"全场景学习：开启" : L"全场景学习：关闭", learning},
        {adapter_line, adapter_on || sync_on},
    };
    const int sx = static_cast<int>(ui.status_panel.left) + s(12);
    int sy = static_cast<int>(ui.status_panel.top) + s(36);
    for (const auto& line : lines) {
        const RECT dot{sx, sy + s(8), sx + s(8), sy + s(16)};
        cv.fill(dot, static_cast<float>(s(4)), line.on ? c.dot_on : c.dot_off);
        sy += s(22);
    }

    const auto mastery_colors = [&c](lexora_learning::Mastery m, COLORREF& bg, COLORREF& border,
                                     COLORREF& fg, COLORREF& bar) {
        switch (m) {
            case lexora_learning::Mastery::Mastered:
                bg = c.ok_bg; border = c.ok_border; fg = c.ok_icon; bar = c.dot_on;
                break;
            case lexora_learning::Mastery::Frequent:
                bg = c.dark ? RGB(29, 64, 82) : RGB(222, 236, 250);
                border = c.dark ? RGB(45, 96, 122) : RGB(186, 214, 245);
                fg = c.accent; bar = c.accent;
                break;
            case lexora_learning::Mastery::Familiar:
                bg = c.chip_bg; border = c.chip_border; fg = c.text; bar = c.accent;
                break;
            case lexora_learning::Mastery::Beginner:
            default:
                bg = c.seg_track; border = c.seg_border; fg = c.sub; bar = c.dot_off;
                break;
        }
    };

    // Tag chips, key caps, and learning progress shapes (text drawn in the text pass).
    std::vector<Label> labels;
    const uint64_t now_ms = lexora_learning::now_epoch_ms();
    for (const Row* row : visible) {
        if (row->kind == RowKind::Tags) {
            int x = static_cast<int>(row->rc.left) + s(18);
            const int y = static_cast<int>(row->rc.bottom) - s(14) - s(26);
            for (const auto& tag : row->items) {
                const SIZE sz = measure_text(dc, ui.caption, tag);
                const RECT chip{x, y, x + static_cast<int>(sz.cx) + s(20), y + s(26)};
                cv.card(chip, static_cast<float>(s(13)), c.chip_border, c.chip_bg);
                labels.push_back(Label{ui.caption, c.chip_text, tag, chip});
                x = static_cast<int>(chip.right) + s(8);
            }
        } else if (row->kind == RowKind::Keys) {
            int x = static_cast<int>(row->rc.right) - s(18);
            const int kh = s(26);
            const int y = static_cast<int>(row->rc.top) + (static_cast<int>(row->rc.bottom - row->rc.top) - kh) / 2;
            for (auto it = row->items.rbegin(); it != row->items.rend(); ++it) {
                const SIZE sz = measure_text(dc, ui.keycap, *it);
                const int kw = std::max(static_cast<int>(sz.cx) + s(16), kh);
                const RECT cap{x - kw, y, x, y + kh};
                cv.card(cap, static_cast<float>(s(5)), c.button_border, c.button_bg);
                labels.push_back(Label{ui.keycap, c.text, *it, cap});
                x = static_cast<int>(cap.left) - s(6);
            }
        } else if (row->kind == RowKind::LearnOverview) {
            const int lx = static_cast<int>(row->rc.left) + s(18);
            const int rx = static_cast<int>(row->rc.right) - s(18);
            // Overall mastery progress bar
            const int bar_y = static_cast<int>(row->rc.top) + s(68);
            const int bar_h = s(8);
            const RECT track{lx, bar_y, rx, bar_y + bar_h};
            const float br = static_cast<float>(bar_h) * 0.5f;
            cv.fill(track, br, c.seg_track);
            const int pct = std::clamp(ui.learning.avg_mastery_percent, 0, 100);
            if (pct > 0) {
                const int fw = std::max(bar_h, MulDiv(rx - lx, pct, 100));
                cv.fill(RECT{lx, bar_y, std::min(rx, lx + fw), bar_y + bar_h}, br,
                        pct >= 80 ? c.dot_on : c.accent);
            }
            // Four tier summary pills
            static const lexora_learning::Mastery kTiers[4] = {
                lexora_learning::Mastery::Beginner,
                lexora_learning::Mastery::Familiar,
                lexora_learning::Mastery::Frequent,
                lexora_learning::Mastery::Mastered,
            };
            int px = lx;
            const int py = static_cast<int>(row->rc.bottom) - s(16) - s(26);
            for (int t = 0; t < 4; ++t) {
                COLORREF bg{}, bdr{}, fg{}, dot{};
                mastery_colors(kTiers[t], bg, bdr, fg, dot);
                const std::wstring text = std::wstring(lexora_learning::mastery_label(kTiers[t])) + L" " +
                                          std::to_wstring(ui.learning.tier_counts[t]);
                const SIZE sz = measure_text(dc, ui.caption, text);
                const int pw = s(22) + static_cast<int>(sz.cx) + s(12);
                const RECT pill{px, py, px + pw, py + s(26)};
                cv.card(pill, static_cast<float>(s(13)), bdr, bg);
                const RECT dot_rc{px + s(10), py + s(9), px + s(18), py + s(17)};
                cv.fill(dot_rc, static_cast<float>(s(4)), dot);
                labels.push_back(Label{ui.caption, fg, text, RECT{px + s(20), py, pill.right - s(6), pill.bottom}});
                px = static_cast<int>(pill.right) + s(8);
            }
        } else if (row->kind == RowKind::AdapterProgress) {
            const int lx = static_cast<int>(row->rc.left) + s(18);
            const int rx = static_cast<int>(row->rc.right) - s(18);
            // Habit archive sync / evolution progress bar
            const int bar_y = static_cast<int>(row->rc.top) + s(68);
            const int bar_h = s(8);
            const RECT track{lx, bar_y, rx, bar_y + bar_h};
            const float br = static_cast<float>(bar_h) * 0.5f;
            cv.fill(track, br, c.seg_track);
            const int pct = std::clamp(ui.adapter.sync_percent, 0, 100);
            if (pct > 0) {
                const int fw = std::max(bar_h, MulDiv(rx - lx, pct, 100));
                cv.fill(RECT{lx, bar_y, std::min(rx, lx + fw), bar_y + bar_h}, br,
                        ui.adapter.installed ? c.dot_on : c.accent);
            }
            // Four visual telemetry pills
            struct AdapterPill {
                std::wstring text;
                COLORREF bg, bdr, fg, dot;
            };
            const COLORREF info_bg = c.dark ? RGB(29, 64, 82) : RGB(222, 236, 250);
            const COLORREF info_bdr = c.dark ? RGB(45, 96, 122) : RGB(186, 214, 245);
            std::vector<AdapterPill> pills;
            pills.push_back(AdapterPill{
                ui.adapter.installed ? L"模型：已热加载" : L"模型：未导入",
                ui.adapter.installed ? c.ok_bg : c.seg_track,
                ui.adapter.installed ? c.ok_border : c.seg_border,
                ui.adapter.installed ? c.ok_icon : c.sub,
                ui.adapter.installed ? c.dot_on : c.dot_off,
            });
            pills.push_back(AdapterPill{
                ui.adapter.auto_sync_running ? L"自动同步：运行中" : L"自动同步：未开启",
                ui.adapter.auto_sync_running ? c.ok_bg : c.seg_track,
                ui.adapter.auto_sync_running ? c.ok_border : c.seg_border,
                ui.adapter.auto_sync_running ? c.ok_icon : c.sub,
                ui.adapter.auto_sync_running ? c.dot_on : c.dot_off,
            });
            pills.push_back(AdapterPill{
                L"训练 " + std::to_wstring(ui.adapter.train_steps) + L" 步",
                info_bg, info_bdr, c.accent, c.accent,
            });
            pills.push_back(AdapterPill{
                L"归档 " + std::to_wstring(ui.adapter.archived_samples) + L" 样本",
                c.chip_bg, c.chip_border, c.text, c.accent,
            });
            int px = lx;
            const int py = static_cast<int>(row->rc.top) + s(88);
            for (const auto& pill_item : pills) {
                const SIZE sz = measure_text(dc, ui.caption, pill_item.text);
                const int pw = s(22) + static_cast<int>(sz.cx) + s(12);
                if (px + pw > rx) break;
                const RECT pill{px, py, px + pw, py + s(26)};
                cv.card(pill, static_cast<float>(s(13)), pill_item.bdr, pill_item.bg);
                const RECT dot_rc{px + s(10), py + s(9), px + s(18), py + s(17)};
                cv.fill(dot_rc, static_cast<float>(s(4)), pill_item.dot);
                labels.push_back(Label{ui.caption, pill_item.fg, pill_item.text,
                                       RECT{px + s(20), py, pill.right - s(6), pill.bottom}});
                px = static_cast<int>(pill.right) + s(8);
            }
        } else if (row->kind == RowKind::LearnLog && !ui.learning.entries.empty()) {
            const size_t shown = std::min(ui.learning.entries.size(), kMaxVisibleLogRows);
            const int lx = static_cast<int>(row->rc.left) + s(18);
            const int rx = static_cast<int>(row->rc.right) - s(18);
            const int item_h = s(54);
            for (size_t i = 0; i < shown; ++i) {
                const auto& entry = ui.learning.entries[i];
                const int iy = static_cast<int>(row->rc.top) + s(6) + static_cast<int>(i) * item_h;
                if (i > 0) {
                    cv.fill(RECT{lx, iy, rx, iy + 1}, 0.0f, c.card_border);
                }
                // Pinyin chip (or "EN" badge for learned English words) next to the learned word
                const bool is_eng = lexora_learning::is_learnable_english(entry.word);
                const std::wstring chip_text = is_eng ? L"EN" : entry.code;
                const SIZE word_sz = measure_text(dc, ui.body_bold, entry.word);
                const SIZE code_sz = measure_text(dc, ui.caption, chip_text);
                const int cx0 = lx + static_cast<int>(word_sz.cx) + s(10);
                const int ch = s(20);
                const int cy0 = iy + s(8);
                const RECT code_chip{cx0, cy0, cx0 + static_cast<int>(code_sz.cx) + s(12), cy0 + ch};
                cv.card(code_chip, static_cast<float>(s(4)), c.chip_border, c.chip_bg);
                labels.push_back(Label{ui.caption, is_eng ? c.accent : c.chip_text, chip_text, code_chip});

                // Right side: percentage, progress bar, mastery pill
                const auto level = lexora_learning::mastery_of(entry.count);
                const int pct = lexora_learning::mastery_percent(entry.count);
                COLORREF bg{}, bdr{}, fg{}, bar{};
                mastery_colors(level, bg, bdr, fg, bar);

                const int pct_w = s(38);
                const int bar_w = s(88);
                const int bar_h = s(6);
                const int bar_r_x = rx - pct_w - s(8);
                const int bar_l_x = bar_r_x - bar_w;
                const int bar_y = iy + (item_h - bar_h) / 2;
                const float br = static_cast<float>(bar_h) * 0.5f;
                cv.fill(RECT{bar_l_x, bar_y, bar_r_x, bar_y + bar_h}, br, c.seg_track);
                const int fill_w = std::max(bar_h, MulDiv(bar_w, pct, 100));
                cv.fill(RECT{bar_l_x, bar_y, std::min(bar_r_x, bar_l_x + fill_w), bar_y + bar_h}, br, bar);

                const std::wstring mlabel = lexora_learning::mastery_label(level);
                const SIZE m_sz = measure_text(dc, ui.caption, mlabel);
                const int mw = static_cast<int>(m_sz.cx) + s(16);
                const int mh = s(22);
                const int mx1 = bar_l_x - s(12);
                const int my0 = iy + (item_h - mh) / 2;
                const RECT mpill{mx1 - mw, my0, mx1, my0 + mh};
                cv.card(mpill, static_cast<float>(s(11)), bdr, bg);
                labels.push_back(Label{ui.caption, fg, mlabel, mpill});
            }
        }
    }

    // Text pass
    const int x0 = s(kNavWidth + 20);
    draw_line_text(dc, ui.title, c.text, kPageNames[ui.page],
                   RECT{x0, s(10) - ui.scroll, x0 + s(600), s(50) - ui.scroll});
    draw_line_text(dc, ui.caption, c.sub, L"当前状态",
                   RECT{sx, ui.status_panel.top + s(10), ui.status_panel.right - s(8), ui.status_panel.top + s(30)});
    sy = static_cast<int>(ui.status_panel.top) + s(36);
    for (const auto& line : lines) {
        draw_line_text(dc, ui.caption, c.text, line.text, RECT{sx + s(14), sy, ui.status_panel.right - s(8), sy + s(24)});
        sy += s(22);
    }

    for (const Row* row : visible) {
        const RECT& rc = row->rc;
        const int left = static_cast<int>(rc.left) + s(18);
        switch (row->kind) {
            case RowKind::Preview:
                break;  // drawn last, it renders through its own bitmap
            case RowKind::Banner: {
                const COLORREF icon = row->warn ? c.warn_icon : c.ok_icon;
                const COLORREF text = row->warn ? c.warn_text : c.ok_text;
                const wchar_t* glyph = row->warn ? L"\xE946" : lexora_ui::kGlyphShield;
                draw_line_text(dc, ui.icon_big, icon, glyph, RECT{left, rc.top + s(14), left + s(28), rc.top + s(42)},
                               DT_CENTER);
                const int tx = static_cast<int>(rc.left) + s(58);
                draw_line_text(dc, ui.heading, row->warn ? text : c.text, row->title,
                               RECT{tx, rc.top + s(12), rc.right - s(18), rc.top + s(36)});
                draw_wrapped(dc, ui.sub, text, row->sub, RECT{tx, rc.top + s(36), rc.right - s(18), rc.bottom - s(6)});
                break;
            }
            case RowKind::Tags:
                draw_line_text(dc, ui.body, c.text, row->title, RECT{left, rc.top + s(12), rc.right - s(18), rc.top + s(34)});
                draw_ellipsis(dc, ui.sub, c.sub, row->sub, RECT{left, rc.top + s(34), rc.right - s(18), rc.top + s(54)});
                break;
            case RowKind::LearnOverview: {
                const int right = static_cast<int>(rc.right) - s(18);
                if (!ui.learning.storage_available) {
                    draw_line_text(dc, ui.heading, c.text, L"学习统计暂不可用",
                                   RECT{left, rc.top + s(14), right, rc.top + s(38)});
                    draw_ellipsis(dc, ui.sub, c.sub, L"本机学习数据未修改，可以稍后刷新。",
                                  RECT{left, rc.top + s(38), right, rc.top + s(58)});
                    break;
                }
                const std::wstring stats =
                    L"已学 " + std::to_wstring(ui.learning.entries.size()) + L" / " +
                    std::to_wstring(lexora_learning::kMaxEntries) + L" 个词条 · 累计选用 " +
                    std::to_wstring(ui.learning.total_commits) + L" 次";
                draw_line_text(dc, ui.heading, c.text, stats, RECT{left, rc.top + s(14), right - s(110), rc.top + s(38)});
                draw_ellipsis(dc, ui.sub, c.sub, row->sub, RECT{left, rc.top + s(38), right - s(110), rc.top + s(58)});
                const std::wstring pct_str = std::to_wstring(ui.learning.avg_mastery_percent) + L"%";
                draw_line_text(dc, ui.title, ui.learning.avg_mastery_percent >= 80 ? c.dot_on : c.accent,
                               pct_str, RECT{right - s(100), rc.top + s(10), right, rc.top + s(44)}, DT_RIGHT);
                draw_line_text(dc, ui.caption, c.sub, L"平均了解程度",
                               RECT{right - s(110), rc.top + s(42), right, rc.top + s(60)}, DT_RIGHT);
                break;
            }
            case RowKind::AdapterProgress: {
                const int right = static_cast<int>(rc.right) - s(18);
                std::wstring heading = L"神经个人习惯模型";
                std::wstring sub;
                if (ui.adapter.installed) {
                    wchar_t kb_buf[32]{};
                    std::swprintf(kb_buf, sizeof(kb_buf) / sizeof(kb_buf[0]), L"%.1f KiB",
                                  static_cast<double>(ui.adapter.bytes) / 1024.0);
                    heading = L"神经个人习惯模型 · " + ui.adapter.version;
                    sub = std::wstring(kb_buf) + L" · SHA " + ui.adapter.sha256.substr(0, 12);
                    if (ui.adapter.created_unix_sec > 0) {
                        const std::wstring ago =
                            lexora_learning::format_time_ago(ui.adapter.created_unix_sec * 1000ULL, now_ms);
                        if (!ago.empty()) sub += L" · 更新于 " + ago;
                    }
                    if (ui.adapter.local_entries > 0) {
                        const size_t synced = (std::min)(ui.adapter.synced_entries, ui.adapter.local_entries);
                        sub += L" · 已同步 " + std::to_wstring(synced) + L"/" +
                               std::to_wstring(ui.adapter.local_entries) + L" 词";
                    }
                } else {
                    sub = L"尚未导入个人增量模型（当前运行纯 v3_gru_6m_kd 基座），可在「词库与同步」导入或启用自动同步";
                }
                draw_line_text(dc, ui.heading, c.text, heading,
                               RECT{left, rc.top + s(14), right - s(116), rc.top + s(38)});
                draw_ellipsis(dc, ui.sub, c.sub, sub,
                              RECT{left, rc.top + s(38), right - s(116), rc.top + s(58)});

                const std::wstring pct_str = std::to_wstring(ui.adapter.sync_percent) + L"%";
                draw_line_text(dc, ui.title, ui.adapter.installed ? c.dot_on : c.accent, pct_str,
                               RECT{right - s(106), rc.top + s(10), right, rc.top + s(44)}, DT_RIGHT);
                draw_line_text(dc, ui.caption, c.sub, L"云端归档同步度",
                               RECT{right - s(116), rc.top + s(42), right, rc.top + s(60)}, DT_RIGHT);

                const std::wstring foot = !ui.adapter.last_sync_event.empty()
                                              ? (L"最近动态：" + ui.adapter.last_sync_event)
                                              : (ui.adapter.auto_sync_running
                                                     ? L"最近动态：实时后台守护运行中，满 5 条新习惯自动增量训练"
                                                     : L"提示：运行 scripts\\install-auto-sync.ps1 可开启开机静默实时同步");
                draw_ellipsis(dc, ui.caption, c.sub, foot,
                              RECT{left, rc.bottom - s(30), right, rc.bottom - s(10)});
                break;
            }
            case RowKind::LearnLog: {
                const int right = static_cast<int>(rc.right) - s(18);
                if (!ui.learning.storage_available || ui.learning.entries.empty()) {
                    const bool priv = read_setting(L"Private") != 0;
                    const bool learn_on =
                        lexora_learning::is_learning_enabled(read_setting(lexora_learning::kLearningOffSetting));
                    const std::wstring empty_title =
                        !ui.learning.storage_available ? L"学习记录暂无法读取"
                        : priv ? L"隐私模式已开启，已暂停记录学习日志"
                             : (learn_on ? L"还没有学习记录" : L"词频学习当前已关闭");
                    const std::wstring empty_sub =
                        !ui.learning.storage_available ? L"未修改或清空本机学习数据。可以稍后刷新。"
                        : priv ? L"关闭隐私模式后，在非密码/PIN 输入框选词上屏会立即加密记录词条与了解程度。"
                             : (learn_on
                                    ? L"在任意非密码/PIN 输入框里选词上屏后，这里会实时展示词条、选用次数与了解程度。"
                                    : L"请在「隐私与学习」中开启「允许学习词频（全场景）」。");
                    draw_line_text(dc, ui.heading, c.text, empty_title,
                                   RECT{left, rc.top + s(24), right, rc.top + s(50)}, DT_CENTER);
                    draw_wrapped(dc, ui.sub, c.sub, empty_sub,
                                 RECT{left + s(24), rc.top + s(54), right - s(24), rc.bottom - s(14)});
                } else {
                    const size_t shown = std::min(ui.learning.entries.size(), kMaxVisibleLogRows);
                    const int item_h = s(54);
                    for (size_t i = 0; i < shown; ++i) {
                        const auto& entry = ui.learning.entries[i];
                        const int iy = static_cast<int>(rc.top) + s(6) + static_cast<int>(i) * item_h;
                        const int text_right = right - s(220);
                        draw_line_text(dc, ui.body_bold, c.text, entry.word,
                                       RECT{left, iy + s(6), text_right, iy + s(30)});
                        const std::wstring ago = lexora_learning::format_time_ago(entry.last_seen_ms, now_ms);
                        std::wstring meta = L"已选用 " + std::to_wstring(entry.count) + L" 次";
                        if (!ago.empty()) meta += L" · 最近 " + ago;
                        draw_ellipsis(dc, ui.caption, c.sub, meta,
                                      RECT{left, iy + s(30), text_right, iy + s(48)});
                        const std::wstring pct_str = std::to_wstring(lexora_learning::mastery_percent(entry.count)) + L"%";
                        draw_line_text(dc, ui.caption, c.sub, pct_str,
                                       RECT{right - s(38), iy, right, iy + item_h}, DT_RIGHT);
                    }
                }
                break;
            }
            case RowKind::Setting:
            case RowKind::Keys: {
                int right = static_cast<int>(rc.right) - s(18);
                if (!row->controls.empty()) right = static_cast<int>(ui.controls[row->controls.front()].rc.left) - s(16);
                if (row->kind == RowKind::Keys && !row->items.empty()) right = static_cast<int>(rc.right) - s(200);
                const int mid = static_cast<int>(rc.top + rc.bottom) / 2;
                if (row->sub.empty()) {
                    draw_line_text(dc, ui.body, c.text, row->title, RECT{left, rc.top, right, rc.bottom});
                } else {
                    draw_line_text(dc, ui.body, c.text, row->title, RECT{left, mid - s(21), right, mid});
                    draw_ellipsis(dc, ui.sub, c.sub, row->sub, RECT{left, mid, right, mid + s(19)});
                }
                break;
            }
        }
    }
    for (const auto& label : labels) draw_line_text(dc, label.font, label.color, label.text, label.rc, DT_CENTER);
    if (ui.status_page == ui.page && !ui.status.empty()) draw_line_text(dc, ui.sub, c.sub, ui.status, ui.status_rc);
    for (const Row* row : visible) {
        if (row->kind == RowKind::Preview) paint_preview(ui, cv, *row);
    }

    BitBlt(target, 0, 0, cv.width(), cv.height(), dc, 0, 0, SRCCOPY);
}

void draw_control(Ui& ui, const DRAWITEMSTRUCT* dis) {
    if (dis->CtlID < kFirstId) return;
    const size_t index = static_cast<size_t>(dis->CtlID - kFirstId);
    if (index >= ui.controls.size()) return;
    const Control& ctl = ui.controls[index];
    const auto& c = ui.c;
    const auto s = [&ui](int v) { return spx(v, ui.dpi); };
    const int w = dis->rcItem.right - dis->rcItem.left;
    const int h = dis->rcItem.bottom - dis->rcItem.top;
    Canvas cv(dis->hDC, w, h);
    if (!cv.ok()) return;
    HDC dc = cv.dc();
    const RECT all{0, 0, w, h};
    const bool disabled = (dis->itemState & ODS_DISABLED) != 0;
    const bool pressed = (dis->itemState & ODS_SELECTED) != 0;

    switch (ctl.kind) {
        case Kind::Nav: {
            cv.clear(c.bg);
            const bool selected = static_cast<int>(ctl.value) == ui.page;
            if (selected || pressed) cv.fill(all, static_cast<float>(s(6)), c.nav_sel);
            if (selected) {
                const int bar_h = s(16);
                cv.fill(RECT{0, (h - bar_h) / 2, s(3), (h + bar_h) / 2}, 1.5f, c.accent);
            }
            draw_line_text(dc, selected ? ui.body_bold : ui.body, c.text, ctl.label, RECT{s(16), 0, w, h});
            break;
        }
        case Kind::Segment: {
            cv.clear(c.seg_track);
            const bool selected = segment_selected(ctl);
            if (selected) cv.card(all, static_cast<float>(s(5)), c.seg_sel_border, c.seg_sel);
            draw_line_text(dc, selected ? ui.body_bold : ui.body, c.text, ctl.label, all, DT_CENTER);
            break;
        }
        case Kind::Toggle: {
            cv.clear(c.card);
            const bool on = toggle_on(ctl);
            const int tw = s(40);
            const int th = s(20);
            const RECT track{w - tw, (h - th) / 2, w, (h - th) / 2 + th};
            const float tr = static_cast<float>(th) / 2.0f;
            const int knob = s(12);
            const int ky = static_cast<int>(track.top) + (th - knob) / 2;
            if (on) {
                cv.fill(track, tr, c.accent);
                const int kx = static_cast<int>(track.right) - s(4) - knob;
                cv.fill(RECT{kx, ky, kx + knob, ky + knob}, static_cast<float>(knob) / 2.0f, c.on_accent);
            } else {
                cv.card(track, tr, c.toggle_off, c.card);
                const int kx = static_cast<int>(track.left) + s(4);
                cv.fill(RECT{kx, ky, kx + knob, ky + knob}, static_cast<float>(knob) / 2.0f, c.toggle_knob);
            }
            draw_line_text(dc, ui.body, c.text, on ? L"开" : L"关", RECT{0, 0, track.left - s(10), h}, DT_RIGHT);
            break;
        }
        case Kind::Push:
        case Kind::Danger: {
            cv.clear(c.card);
            const bool danger = ctl.kind == Kind::Danger;
            COLORREF border = danger ? c.danger_border : c.button_border;
            COLORREF fill = danger ? c.danger_bg : c.button_bg;
            COLORREF text = danger ? c.danger_text : c.text;
            if (disabled) {
                border = c.card_border;
                fill = c.card;
                text = c.disabled_text;
            } else if (pressed) {
                fill = danger ? c.danger_border : c.seg_track;
            }
            cv.card(all, static_cast<float>(s(5)), border, fill);
            draw_line_text(dc, ui.body, text, ctl.label, all, DT_CENTER);
            break;
        }
    }

    if (ui.show_focus && (dis->itemState & ODS_FOCUS) && !(dis->itemState & ODS_NOFOCUSRECT)) {
        const float focus_r = static_cast<float>(ctl.kind == Kind::Nav || ctl.kind == Kind::Toggle ? s(6) : s(5));
        const float thickness = std::max(1.5f, static_cast<float>(s(2)));
        cv.ring(all, focus_r, thickness, c.text);
    }
    BitBlt(dis->hDC, dis->rcItem.left, dis->rcItem.top, w, h, dc, 0, 0, SRCCOPY);
}

// ---- Behaviour ------------------------------------------------------------

void refresh(Ui& ui) {
    update_names(ui);
    RedrawWindow(ui.hwnd, nullptr, nullptr, RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_UPDATENOW);
}

void apply_theme(Ui& ui) {
    ui.c = make_colors(lexora_ui::system_uses_dark_theme());
    set_dark_title(ui.hwnd, ui.c.dark);
}

void failed(HWND parent) {
    MessageBoxW(parent, L"无法保存当前用户的设置。", kAppTitle, MB_OK | MB_ICONERROR);
}

void sync_update_ui(Ui& ui) {
    bool busy = false;
    bool has_update = false;
    bool launch_ready = false;
    std::wstring summary;
    std::wstring exe_path;
    {
        std::lock_guard<std::mutex> lock(ui.updater.mu);
        busy = ui.updater.busy;
        has_update = ui.updater.has_update;
        launch_ready = ui.updater.launch_ready;
        ui.updater.launch_ready = false;
        summary = ui.updater.summary;
        exe_path = ui.updater.downloaded_exe;
    }
    if (ui.update_row < ui.rows.size()) ui.rows[ui.update_row].sub = summary;
    if (ui.check_btn < ui.controls.size() && ui.controls[ui.check_btn].hwnd) {
        ui.controls[ui.check_btn].enabled = !busy;
        EnableWindow(ui.controls[ui.check_btn].hwnd, !busy ? TRUE : FALSE);
    }
    if (ui.install_btn < ui.controls.size() && ui.controls[ui.install_btn].hwnd) {
        const bool can_install = !busy && has_update;
        ui.controls[ui.install_btn].enabled = can_install;
        EnableWindow(ui.controls[ui.install_btn].hwnd, can_install ? TRUE : FALSE);
    }
    refresh(ui);
    if (launch_ready && !exe_path.empty()) {
        if (!lexora_updater::launch_installer(ui.hwnd, exe_path)) {
            if (ui.update_row < ui.rows.size()) {
                ui.rows[ui.update_row].sub = L"SHA-256 校验通过，但无法自动启动安装程序，请手动运行：" + exe_path;
            }
            refresh(ui);
        }
    }
}

void start_check_update(Ui& ui) {
    {
        std::lock_guard<std::mutex> lock(ui.updater.mu);
        if (ui.updater.busy) return;
        ui.updater.busy = true;
        ui.updater.has_update = false;
        ui.updater.launch_ready = false;
        ui.updater.summary = L"正在检查 GitHub Release…";
    }
    if (ui.updater.worker.joinable()) ui.updater.worker.join();
    ui.updater.cancel.store(false);
    sync_update_ui(ui);
    HWND hwnd = ui.hwnd;
    UpdateState* upd = &ui.updater;
    ui.updater.worker = std::thread([hwnd, upd]() {
        const auto res = lexora_updater::check_latest(kVersion, upd->cancel);
        {
            std::lock_guard<std::mutex> lock(upd->mu);
            upd->busy = false;
            upd->has_update = res.ok && res.has_update;
            if (res.ok) upd->latest = res.latest;
            upd->summary = res.message;
        }
        if (!upd->cancel.load()) PostMessageW(hwnd, kMsgUpdateState, 0, 0);
    });
}

void start_install_update(Ui& ui) {
    lexora_updater::ReleaseInfo rel{};
    {
        std::lock_guard<std::mutex> lock(ui.updater.mu);
        if (ui.updater.busy || !ui.updater.has_update) return;
        rel = ui.updater.latest;
        ui.updater.busy = true;
        ui.updater.launch_ready = false;
        ui.updater.summary = L"正在下载 " + rel.tag + L" 与 SHA256SUMS.txt…";
    }
    if (ui.updater.worker.joinable()) ui.updater.worker.join();
    ui.updater.cancel.store(false);
    sync_update_ui(ui);
    HWND hwnd = ui.hwnd;
    UpdateState* upd = &ui.updater;
    ui.updater.worker = std::thread([hwnd, upd, rel]() {
        ULONGLONG last_post = 0;
        const auto res = lexora_updater::download_and_verify(
            rel,
            [&](uint64_t got, uint64_t total) {
                const ULONGLONG now = GetTickCount64();
                if (now - last_post < 120 && (total == 0 || got < total)) return;
                last_post = now;
                wchar_t buf[128]{};
                const double got_mb = static_cast<double>(got) / (1024.0 * 1024.0);
                if (total > 0) {
                    const int pct = std::clamp(static_cast<int>((got * 100ULL) / total), 0, 100);
                    const double tot_mb = static_cast<double>(total) / (1024.0 * 1024.0);
                    std::swprintf(buf, 128, L"正在下载 %ls… %d%% (%.1f / %.1f MB)",
                                  rel.tag.c_str(), pct, got_mb, tot_mb);
                } else {
                    std::swprintf(buf, 128, L"正在下载 %ls… %.1f MB", rel.tag.c_str(), got_mb);
                }
                {
                    std::lock_guard<std::mutex> lock(upd->mu);
                    upd->summary = buf;
                }
                if (!upd->cancel.load()) PostMessageW(hwnd, kMsgUpdateState, 0, 0);
            },
            upd->cancel);
        {
            std::lock_guard<std::mutex> lock(upd->mu);
            upd->busy = false;
            upd->summary = res.message;
            upd->downloaded_exe = res.local_path;
            upd->launch_ready = res.ok;
        }
        if (!upd->cancel.load()) PostMessageW(hwnd, kMsgUpdateState, 0, 0);
    });
}

void on_click(Ui& ui, size_t index) {
    if (index >= ui.controls.size()) return;
    const Control& ctl = ui.controls[index];
    switch (ctl.kind) {
        case Kind::Nav:
            if (ui.page != static_cast<int>(ctl.value)) {
                ui.page = static_cast<int>(ctl.value);
                ui.scroll = 0;
                if (ui.page == kLearning) ui.learning = lexora_learning::load_summary();
                layout(ui);
            }
            break;
        case Kind::Segment:
            if (!save(ctl.setting, ctl.value)) failed(ui.hwnd);
            break;
        case Kind::Toggle: {
            const bool on = !toggle_on(ctl);
            const DWORD stored = ctl.inverted ? (on ? 0U : 1U) : (on ? 1U : 0U);
            if (!save(ctl.setting, stored)) failed(ui.hwnd);
            break;
        }
        case Kind::Push:
        case Kind::Danger:
            if (ctl.action == Action::CheckUpdate) {
                start_check_update(ui);
                return;
            } else if (ctl.action == Action::InstallUpdate) {
                start_install_update(ui);
                return;
            } else if (ctl.action == Action::RefreshLog) {
                ui.learning = lexora_learning::load_summary();
                ui.adapter = lexora_adapter::load_status(ui.learning.entries.size());
                if (ui.adapter_row < ui.rows.size()) ui.rows[ui.adapter_row].sub = ui.adapter.summary;
                if (ui.adapter_remove_btn < ui.controls.size()) {
                    ui.controls[ui.adapter_remove_btn].enabled = ui.adapter.installed;
                    if (ui.controls[ui.adapter_remove_btn].hwnd) {
                        EnableWindow(ui.controls[ui.adapter_remove_btn].hwnd, ui.adapter.installed ? TRUE : FALSE);
                    }
                }
                ui.status = ui.learning.storage_available ? L"已刷新学习进度、个人模型状态与学习日志。"
                                                             : L"学习记录暂无法读取，本机数据未修改。";
                ui.status_page = ui.page;
                layout(ui);
            } else if (ctl.action == Action::ImportAdapter) {
                std::wstring chosen;
                if (!lexora_adapter::pick_adapter_open_path(ui.hwnd, chosen)) return;
                const auto res = lexora_adapter::import_adapter_file(chosen);
                ui.adapter = lexora_adapter::load_status(ui.learning.entries.size());
                if (ui.adapter_row < ui.rows.size()) ui.rows[ui.adapter_row].sub = ui.adapter.summary;
                if (ui.adapter_remove_btn < ui.controls.size()) {
                    ui.controls[ui.adapter_remove_btn].enabled = ui.adapter.installed;
                    if (ui.controls[ui.adapter_remove_btn].hwnd) {
                        EnableWindow(ui.controls[ui.adapter_remove_btn].hwnd, ui.adapter.installed ? TRUE : FALSE);
                    }
                }
                ui.status = res.message;
                ui.status_page = ui.page;
                if (!res.ok) {
                    MessageBoxW(ui.hwnd, res.message.c_str(), kAppTitle, MB_OK | MB_ICONWARNING);
                }
                layout(ui);
            } else if (ctl.action == Action::RemoveAdapter) {
                const int answer = MessageBoxW(
                    ui.hwnd,
                    L"移除已导入的个人习惯模型？\n输入法会立即回退到纯通用基座模型，本机加密词频日志不受影响。",
                    kAppTitle, MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2);
                if (answer != IDOK) return;
                const auto res = lexora_adapter::remove_adapter();
                ui.adapter = lexora_adapter::load_status(ui.learning.entries.size());
                if (ui.adapter_row < ui.rows.size()) ui.rows[ui.adapter_row].sub = ui.adapter.summary;
                if (ui.adapter_remove_btn < ui.controls.size()) {
                    ui.controls[ui.adapter_remove_btn].enabled = false;
                    if (ui.controls[ui.adapter_remove_btn].hwnd) {
                        EnableWindow(ui.controls[ui.adapter_remove_btn].hwnd, FALSE);
                    }
                }
                ui.status = res.message;
                ui.status_page = ui.page;
                layout(ui);
            } else if (ctl.action == Action::ExportHabits) {
                ui.learning = lexora_learning::load_summary();
                std::wstring dst;
                if (!lexora_adapter::pick_habits_save_path(ui.hwnd, dst)) return;
                const auto res = lexora_adapter::export_habits_jsonl(dst, ui.learning);
                ui.status = res.message;
                ui.status_page = ui.page;
                if (!res.ok) {
                    MessageBoxW(ui.hwnd, res.message.c_str(), kAppTitle, MB_OK | MB_ICONINFORMATION);
                }
                layout(ui);
            } else if (ctl.action == Action::Clear) {
                const int answer = MessageBoxW(ui.hwnd,
                                               L"清空已记录的学习日志和词频？\n本机加密日志会立刻删除，正在使用的应用会在下一次按键时清空内存词频，无法撤销。",
                                               kAppTitle, MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2);
                if (answer != IDOK) return;
                const bool cleared_file = lexora_learning::clear_all(true);
                if (!cleared_file) {
                    failed(ui.hwnd);
                    return;
                }
                ui.learning = lexora_learning::load_summary();
                ui.status = L"已清空学习日志，并通知正在使用的应用在下一次按键时清空词频。";
                ui.status_page = ui.page;
                layout(ui);
            }
            break;
    }
    refresh(ui);
}

LRESULT CALLBACK settings_proc(HWND window, UINT msg, WPARAM wp, LPARAM lp) {
    auto* ui = reinterpret_cast<Ui*>(GetWindowLongPtrW(window, GWLP_USERDATA));
    switch (msg) {
        case WM_NCCREATE: {
            const auto* cs = reinterpret_cast<const CREATESTRUCTW*>(lp);
            auto* created = static_cast<Ui*>(cs->lpCreateParams);
            if (created) created->hwnd = window;
            SetWindowLongPtrW(window, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(created));
            break;
        }
        case WM_CREATE:
            if (!ui) return -1;
            ui->dpi = window_dpi(window);
            apply_theme(*ui);
            make_fonts(*ui);
            ui->learning = lexora_learning::load_summary();
            ui->adapter = lexora_adapter::load_status(ui->learning.entries.size());
            build_model(*ui);
            create_controls(*ui);
            update_names(*ui);
            SendMessageW(window, WM_CHANGEUISTATE, MAKEWPARAM(UIS_SET, UISF_HIDEFOCUS | UISF_HIDEACCEL), 0);
            fit_window(*ui);
            SetTimer(window, 1, 500, nullptr);
            return 0;
        case WM_TIMER:
            if (ui && wp == 1 && !IsIconic(window)) {
                bool changed = false;
                if (ui->page == kLearning) {
                    const auto revision = lexora_learning::detail::query_revision();
                    if (revision && revision != ui->learning.revision) {
                        auto updated = lexora_learning::load_summary();
                        if (updated.storage_available) {
                            ui->learning = std::move(updated);
                            changed = true;
                        }
                    }
                }
                if (ui->page == kLearning || ui->page == kSync) {
                    auto next_adapter = lexora_adapter::load_status(ui->learning.entries.size());
                    if (next_adapter != ui->adapter) {
                        ui->adapter = std::move(next_adapter);
                        if (ui->adapter_row < ui->rows.size()) ui->rows[ui->adapter_row].sub = ui->adapter.summary;
                        if (ui->adapter_remove_btn < ui->controls.size()) {
                            ui->controls[ui->adapter_remove_btn].enabled = ui->adapter.installed;
                            if (ui->controls[ui->adapter_remove_btn].hwnd) {
                                EnableWindow(ui->controls[ui->adapter_remove_btn].hwnd,
                                             ui->adapter.installed ? TRUE : FALSE);
                            }
                        }
                        changed = true;
                    }
                }
                if (changed) {
                    layout(*ui);
                    refresh(*ui);
                }
            }
            return 0;
        case WM_UPDATEUISTATE:
            if (ui && (HIWORD(wp) & UISF_HIDEFOCUS)) {
                if (LOWORD(wp) == UIS_SET) ui->show_focus = false;
                else if (LOWORD(wp) == UIS_CLEAR) ui->show_focus = true;
            }
            break;
        case WM_LBUTTONDOWN:
        case WM_RBUTTONDOWN:
            if (ui) set_focus_cue(*ui, false);
            break;
        case WM_CTLCOLORBTN:
            return reinterpret_cast<LRESULT>(GetStockObject(NULL_BRUSH));
        case WM_DPICHANGED:
            if (ui && lp) {
                const UINT dpi = HIWORD(wp);
                ui->dpi = dpi >= 72 ? dpi : 96U;
                make_fonts(*ui);
                const auto* suggested = reinterpret_cast<const RECT*>(lp);
                SetWindowPos(window, nullptr, suggested->left, suggested->top, suggested->right - suggested->left,
                             suggested->bottom - suggested->top, SWP_NOZORDER | SWP_NOACTIVATE);
                fit_window(*ui);
                refresh(*ui);
            }
            return 0;
        case WM_SETTINGCHANGE:
            if (ui && lp && lstrcmpiW(reinterpret_cast<const wchar_t*>(lp), L"ImmersiveColorSet") == 0) {
                apply_theme(*ui);
                refresh(*ui);
            }
            break;
        case WM_SIZE:
            if (ui && !ui->controls.empty() && !ui->in_layout) {
                layout(*ui);
                RedrawWindow(window, nullptr, nullptr, RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_UPDATENOW);
            }
            break;
        case WM_VSCROLL:
            if (ui) {
                const int line = spx(48, ui->dpi);
                const int view = client_height(*ui);
                int target = ui->scroll;
                switch (LOWORD(wp)) {
                    case SB_LINEUP: target -= line; break;
                    case SB_LINEDOWN: target += line; break;
                    case SB_PAGEUP: target -= view; break;
                    case SB_PAGEDOWN: target += view; break;
                    case SB_TOP: target = 0; break;
                    case SB_BOTTOM: target = ui->page_height; break;
                    case SB_THUMBTRACK:
                    case SB_THUMBPOSITION: {
                        SCROLLINFO si{};
                        si.cbSize = sizeof(si);
                        si.fMask = SIF_TRACKPOS;
                        if (GetScrollInfo(window, SB_VERT, &si)) target = si.nTrackPos;
                        break;
                    }
                    default: break;
                }
                scroll_to(*ui, target);
            }
            return 0;
        case WM_MOUSEWHEEL:
            if (ui) {
                const int delta = GET_WHEEL_DELTA_WPARAM(wp);
                scroll_to(*ui, ui->scroll - MulDiv(delta, spx(48, ui->dpi), WHEEL_DELTA));
            }
            return 0;
        case WM_ACTIVATE:
            // Another copy of this window or an active typing session may have updated settings or learning log.
            if (ui && LOWORD(wp) != WA_INACTIVE) {
                ui->learning = lexora_learning::load_summary();
                layout(*ui);
                refresh(*ui);
            }
            break;
        case WM_ERASEBKGND:
            return 1;
        case WM_PRINTCLIENT:
            if (ui && wp) paint(*ui, reinterpret_cast<HDC>(wp));
            return 0;
        case WM_PAINT: {
            PAINTSTRUCT ps{};
            HDC dc = BeginPaint(window, &ps);
            if (ui && dc) paint(*ui, dc);
            EndPaint(window, &ps);
            return 0;
        }
        case WM_DRAWITEM:
            if (ui && lp) {
                draw_control(*ui, reinterpret_cast<const DRAWITEMSTRUCT*>(lp));
                return TRUE;
            }
            break;
        case WM_COMMAND: {
            const UINT code = HIWORD(wp);
            const UINT id = LOWORD(wp);
            if (ui && id >= kFirstId && (code == BN_CLICKED || code == BN_DOUBLECLICKED)) {
                on_click(*ui, static_cast<size_t>(id - kFirstId));
                return 0;
            }
            if (ui && id >= kFirstId && code == BN_SETFOCUS) {
                reveal(*ui, static_cast<size_t>(id - kFirstId));
                return 0;
            }
            break;
        }
        case kMsgUpdateState:
            if (ui) sync_update_ui(*ui);
            return 0;
        case WM_DESTROY:
            if (ui) {
                ui->updater.cancel.store(true);
                if (ui->updater.worker.joinable()) ui->updater.worker.join();
                ui->preview.destroy();
                release_fonts(*ui);
            }
            PostQuitMessage(0);
            return 0;
        default:
            break;
    }
    return DefWindowProcW(window, msg, wp, lp);
}
}  // namespace

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int show) {
    enable_dpi_awareness();
    g_module = instance;
    Ui ui{};
    WNDCLASSW klass{};
    klass.hInstance = instance;
    klass.lpszClassName = L"LexoraAlphaSettings";
    klass.lpfnWndProc = settings_proc;
    klass.hbrBackground = nullptr;
    klass.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    klass.hIcon = LoadIconW(instance, MAKEINTRESOURCEW(1));
    if (!RegisterClassW(&klass)) return 1;
    auto window = CreateWindowExW(WS_EX_CONTROLPARENT, klass.lpszClassName, kAppTitle,
                                  WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN | WS_VSCROLL,
                                  CW_USEDEFAULT, CW_USEDEFAULT, 960, 640, nullptr, nullptr, instance, &ui);
    if (!window) return 1;
    ShowWindow(window, show);
    UpdateWindow(window);
    MSG message{};
    while (GetMessageW(&message, nullptr, 0, 0) > 0) {
        if (message.message == WM_KEYDOWN) {
            switch (message.wParam) {
                case VK_TAB:
                case VK_UP:
                case VK_DOWN:
                case VK_LEFT:
                case VK_RIGHT:
                    set_focus_cue(ui, true);
                    break;
                default:
                    break;
            }
        }
        if (IsDialogMessageW(window, &message)) continue;
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    return 0;
}
