#pragma once

#include "common.h"
#include "lexora.h"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cwctype>
#include <functional>
#include <string>
#include <utility>
#include <vector>

namespace lexora_ui {

struct CandidateModel {
    std::wstring preedit;
    std::vector<std::wstring> candidates;
    uint32_t page = 0;
    bool has_prev = false;
    bool has_next = false;
    bool is_private = false;
    bool vertical = false;
    bool key_hint = true;    // footer "Enter 原样上屏 <raw>" when the first candidate is not the raw text
    DWORD theme = 0;         // 0 = follow system, 1 = light, 2 = dark
    int font_percent = 100;  // 90 = small, 100 = standard, 120 = large
    std::wstring dev_label;  // developer mode: version and score diagnostics; empty = hidden
};

struct Palette {
    COLORREF bg;
    COLORREF border;
    COLORREF divider;
    COLORREF text;
    COLORREF muted;
    COLORREF preedit;
    COLORREF accent;
    COLORREF active_bg;
    COLORREF active_text;
    COLORREF private_bg;
    COLORREF private_text;
    COLORREF tag_bg;
    COLORREF tag_text;
    COLORREF fix_bg;
    COLORREF fix_text;
    COLORREF key_border;
    bool dark;
};

inline bool system_uses_dark_theme() {
    DWORD value = 1;
    DWORD size = sizeof(value);
    if (RegGetValueW(HKEY_CURRENT_USER,
                     L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
                     L"AppsUseLightTheme", RRF_RT_REG_DWORD, nullptr, &value, &size) != ERROR_SUCCESS) {
        return false;
    }
    return value == 0;
}

inline bool theme_is_dark(DWORD theme) {
    return (theme == 2) || (theme == 0 && system_uses_dark_theme());
}

inline Palette resolve_palette(DWORD theme) {
    if (theme_is_dark(theme)) {
        return Palette{
            RGB(44, 44, 44),     // bg: Windows 11 flyout surface
            RGB(64, 64, 64),     // border
            RGB(58, 58, 58),     // divider
            RGB(243, 243, 243),  // text
            RGB(168, 173, 180),  // muted (index, page)
            RGB(208, 211, 216),  // preedit pinyin
            RGB(96, 205, 255),   // accent
            RGB(38, 64, 77),     // active_bg
            RGB(255, 255, 255),  // active_text
            RGB(31, 51, 38),     // private_bg
            RGB(108, 203, 143),  // private_text
            RGB(58, 58, 58),     // tag_bg
            RGB(200, 204, 209),  // tag_text
            RGB(29, 81, 104),    // fix_bg
            RGB(191, 234, 255),  // fix_text
            RGB(84, 84, 84),     // key_border
            true,
        };
    }
    return Palette{
        RGB(255, 255, 255),  // bg
        RGB(220, 224, 232),  // border
        RGB(237, 239, 242),  // divider
        RGB(31, 35, 40),     // text
        RGB(107, 116, 128),  // muted (index, page)
        RGB(61, 68, 77),     // preedit pinyin
        RGB(0, 103, 192),    // accent
        RGB(230, 240, 250),  // active_bg
        RGB(11, 59, 102),    // active_text
        RGB(227, 243, 232),  // private_bg
        RGB(30, 107, 58),    // private_text
        RGB(238, 240, 243),  // tag_bg
        RGB(74, 82, 92),     // tag_text
        RGB(222, 236, 250),  // fix_bg
        RGB(0, 84, 158),     // fix_text
        RGB(196, 202, 210),  // key_border
        false,
    };
}

inline int scale_px(int px, UINT dpi) {
    return MulDiv(px, static_cast<int>(dpi), 96);
}

inline bool is_ascii_text(const std::wstring& s) {
    if (s.empty()) return false;
    for (wchar_t ch : s) {
        if (ch < 0x20 || ch > 0x7E) return false;
    }
    return true;
}

// Splits the engine preedit into the already selected Chinese segments and the
// remaining pinyin, e.g. "明天xia wu" -> {"明天", "xia wu"}.
inline void split_preedit(const std::wstring& preedit, std::wstring& segments, std::wstring& pinyin) {
    size_t cut = 0;
    while (cut < preedit.size() && (preedit[cut] < 0x20 || preedit[cut] > 0x7E)) ++cut;
    segments = preedit.substr(0, cut);
    size_t rest = cut;
    while (rest < preedit.size() && preedit[rest] == L' ') ++rest;
    pinyin = preedit.substr(rest);
}

inline std::wstring lower_ascii(const std::wstring& s) {
    std::wstring out(s);
    for (auto& ch : out) ch = static_cast<wchar_t>(std::towlower(ch));
    return out;
}

// What Enter commits while nothing is selected yet: the ASCII preedit without spaces.
inline std::wstring raw_input(const std::wstring& preedit) {
    if (!is_ascii_text(preedit)) return {};
    std::wstring raw;
    raw.reserve(preedit.size());
    for (wchar_t ch : preedit) {
        if (ch != L' ') raw.push_back(static_cast<wchar_t>(std::towlower(ch)));
    }
    return raw;
}

inline bool apply_dwm_frame(HWND hwnd, const Palette& pal) {
    using DwmSetWindowAttributeFn = HRESULT(WINAPI*)(HWND, DWORD, LPCVOID, DWORD);
    static const auto set_attr = []() -> DwmSetWindowAttributeFn {
        if (auto dwm = LoadLibraryExW(L"dwmapi.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
            return reinterpret_cast<DwmSetWindowAttributeFn>(
                reinterpret_cast<void*>(GetProcAddress(dwm, "DwmSetWindowAttribute")));
        }
        return nullptr;
    }();
    if (!set_attr || !hwnd) return false;
    constexpr DWORD kDwmwaUseImmersiveDarkMode = 20;
    constexpr DWORD kDwmwaWindowCornerPreference = 33;
    constexpr DWORD kDwmwaBorderColor = 34;
    const BOOL dark = pal.dark ? TRUE : FALSE;
    const DWORD corner = 2;  // DWMWCP_ROUND
    const COLORREF border = pal.border;
    set_attr(hwnd, kDwmwaUseImmersiveDarkMode, &dark, sizeof(dark));
    const HRESULT hr = set_attr(hwnd, kDwmwaWindowCornerPreference, &corner, sizeof(corner));
    set_attr(hwnd, kDwmwaBorderColor, &border, sizeof(border));
    return SUCCEEDED(hr);
}

// Anti-aliased filled rounded rectangle blended onto a 32-bit top-down BGRA DIB,
// optionally clipped to `clip`.
inline void fill_rounded_rect_aa(uint32_t* pixels, int bmp_w, int bmp_h,
                                 const RECT& rc, float radius, COLORREF color,
                                 const RECT* clip = nullptr) {
    int x0 = std::max(0, static_cast<int>(rc.left));
    int y0 = std::max(0, static_cast<int>(rc.top));
    int x1 = std::min(bmp_w, static_cast<int>(rc.right));
    int y1 = std::min(bmp_h, static_cast<int>(rc.bottom));
    if (clip) {
        x0 = std::max(x0, static_cast<int>(clip->left));
        y0 = std::max(y0, static_cast<int>(clip->top));
        x1 = std::min(x1, static_cast<int>(clip->right));
        y1 = std::min(y1, static_cast<int>(clip->bottom));
    }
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
        uint32_t* row = pixels + static_cast<size_t>(y) * static_cast<size_t>(bmp_w);
        const float py = static_cast<float>(y) + 0.5f;
        const float dy = std::fabs(py - cy) - by;
        for (int x = x0; x < x1; ++x) {
            const float px = static_cast<float>(x) + 0.5f;
            const float dx = std::fabs(px - cx) - bx;
            const float qx = std::max(dx, 0.0f);
            const float qy = std::max(dy, 0.0f);
            const float dist = std::sqrt(qx * qx + qy * qy) + std::min(std::max(dx, dy), 0.0f) - r;
            const float alpha = std::clamp(0.5f - dist, 0.0f, 1.0f);
            if (alpha <= 0.0f) continue;
            if (alpha >= 1.0f) {
                row[x] = (0xFFu << 24) | (static_cast<uint32_t>(sr) << 16) |
                         (static_cast<uint32_t>(sg) << 8) | static_cast<uint32_t>(sb);
            } else {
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
}

inline uint32_t to_pixel(COLORREF c) {
    return (0xFFu << 24) | (static_cast<uint32_t>(GetRValue(c)) << 16) |
           (static_cast<uint32_t>(GetGValue(c)) << 8) | static_cast<uint32_t>(GetBValue(c));
}

inline HFONT make_ui_font(UINT dpi, int pt_tenths, int weight, const wchar_t* face) {
    const int height = -MulDiv(pt_tenths, static_cast<int>(dpi), 720);
    return CreateFontW(height, 0, 0, 0, weight, FALSE, FALSE, FALSE, DEFAULT_CHARSET,
                       OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
                       DEFAULT_PITCH | FF_DONTCARE, face);
}

inline constexpr wchar_t kCjkFace[] = L"Microsoft YaHei UI";
inline constexpr wchar_t kLatinFace[] = L"Segoe UI";
inline constexpr wchar_t kIconFace[] = L"Segoe MDL2 Assets";
inline constexpr wchar_t kGlyphShield[] = L"\xEA18";
inline constexpr wchar_t kGlyphLock[] = L"\xE72E";
inline constexpr wchar_t kGlyphChevronLeft[] = L"\xE76B";
inline constexpr wchar_t kGlyphChevronRight[] = L"\xE76C";

inline SIZE measure_text(HDC dc, HFONT font, const std::wstring& text) {
    if (text.empty()) return {0, 0};
    HGDIOBJ prev = SelectObject(dc, font ? font : GetStockObject(DEFAULT_GUI_FONT));
    RECT rc{};
    DrawTextW(dc, text.c_str(), static_cast<int>(text.size()), &rc,
              DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
    SelectObject(dc, prev);
    return {rc.right - rc.left, rc.bottom - rc.top};
}

inline void draw_line_text(HDC dc, HFONT font, COLORREF color, const std::wstring& text, RECT rc,
                           UINT align = DT_LEFT) {
    if (text.empty()) return;
    HGDIOBJ prev = SelectObject(dc, font);
    SetTextColor(dc, color);
    DrawTextW(dc, text.c_str(), static_cast<int>(text.size()), &rc,
              align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
    SelectObject(dc, prev);
}

inline UINT query_monitor_dpi(HMONITOR mon, HDC dc) {
    using GetDpiForMonitorFn = HRESULT(WINAPI*)(HMONITOR, int, UINT*, UINT*);
    static const auto get_dpi = []() -> GetDpiForMonitorFn {
        if (auto shcore = LoadLibraryExW(L"shcore.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
            return reinterpret_cast<GetDpiForMonitorFn>(
                reinterpret_cast<void*>(GetProcAddress(shcore, "GetDpiForMonitor")));
        }
        return nullptr;
    }();
    if (get_dpi && mon) {
        UINT x = 0;
        UINT y = 0;
        if (SUCCEEDED(get_dpi(mon, 0, &x, &y)) && y >= 72) return y;
    }
    const int fallback = dc ? GetDeviceCaps(dc, LOGPIXELSY) : 96;
    return fallback >= 72 ? static_cast<UINT>(fallback) : 96U;
}

class CandidateWindow {
public:
    CandidateWindow() = default;
    CandidateWindow(const CandidateWindow&) = delete;
    CandidateWindow& operator=(const CandidateWindow&) = delete;
    ~CandidateWindow() { destroy(); }

    void destroy() noexcept {
        stop_anim();
        release_surface();
        if (hwnd_) {
            DestroyWindow(hwnd_);
            hwnd_ = nullptr;
        }
        visible_ = false;
        has_last_caret_ = false;
        release_fonts();
    }

    std::function<void(uint32_t, uint32_t)> on_action;

    // Shared hit test for the real popup and the layout regression tests.
    bool click(POINT point) {
        uint32_t kind = 0, value = 0;
        for (size_t i = 0; i < layout_.items.size(); ++i) {
            if (PtInRect(&layout_.items[i].pill, point)) {
                kind = LEXORA_CHOOSE; value = static_cast<uint32_t>(i); break;
            }
        }
        if (!kind && layout_.show_page) {
            if (model_.has_prev && PtInRect(&layout_.prev_rect, point)) kind = LEXORA_PREVIOUS;
            else if (model_.has_next && PtInRect(&layout_.next_rect, point)) kind = LEXORA_NEXT;
        }
        if (!kind || !on_action) return false;
        // The callback can hide/replace the popup while selecting a word.
        auto action = on_action;
        action(kind, value);
        return true;
    }

    bool has_content() const noexcept { return !model_.candidates.empty(); }

    void hide() noexcept {
        stop_anim();
        visible_ = false;
        has_last_caret_ = false;
        model_ = {};
        if (hwnd_) ShowWindow(hwnd_, SW_HIDE);
    }

    bool update(const CandidateModel& model, const RECT& caret, HMONITOR mon) {
        if (model.candidates.empty()) {
            hide();
            return false;
        }
        if (!ensure_window()) return false;
        model_ = model;
        return layout_and_show(caret, mon, false);
    }

    bool reposition(const RECT& caret, HMONITOR mon) {
        if (!hwnd_ || !visible_ || model_.candidates.empty()) return false;
        if (!mon) mon = MonitorFromRect(&caret, MONITOR_DEFAULTTONEAREST);
        if (has_last_caret_ && EqualRect(&last_caret_, &caret) && last_mon_ == mon) return true;
        return layout_and_show(caret, mon, true);
    }

    // Draws the window into another DC with the real renderer (used by the
    // settings preview); the rounded corners are blended onto `backdrop`.
    SIZE render_preview(HDC target, int x, int y, const CandidateModel& model, UINT dpi,
                        COLORREF backdrop) {
        if (model.candidates.empty()) return {0, 0};
        model_ = model;
        dpi_ = dpi;
        ensure_fonts(dpi_, model_.font_percent);
        palette_ = resolve_palette(model_.theme);
        layout_ = compute_layout(target, dpi_);
        paint_preview_to(target, x, y, layout_.width, layout_.height, backdrop);
        return {layout_.width, layout_.height};
    }

    // Where the developer-mode version line sits in the last layout (empty when hidden).
    RECT dev_line_rect() const noexcept { return layout_.show_dev ? layout_.dev_rect : RECT{}; }

    // Size the preview would take, without drawing.
    SIZE measure_preview(HDC dc, const CandidateModel& model, UINT dpi) {
        if (model.candidates.empty()) return {0, 0};
        model_ = model;
        dpi_ = dpi;
        ensure_fonts(dpi_, model_.font_percent);
        layout_ = compute_layout(dc, dpi_);
        return {layout_.width, layout_.height};
    }

private:
    static constexpr wchar_t kClassName[] = L"LexoraCandidateWindowV3";
    static constexpr UINT_PTR kAnimTimer = 1;
    static constexpr UINT kAnimTickMs = 16;
    static constexpr float kAppearMs = 90.0f;
    static constexpr float kStartOpacity = 56.0f;

    struct Fonts {
        UINT dpi = 0;
        int percent = 0;
        HFONT preedit = nullptr;        // selected CJK segments
        HFONT preedit_latin = nullptr;  // remaining pinyin
        HFONT candidate = nullptr;
        HFONT candidate_active = nullptr;
        HFONT latin = nullptr;
        HFONT latin_active = nullptr;
        HFONT index = nullptr;
        HFONT caption = nullptr;  // tags, badge, footer text
        HFONT keycap = nullptr;
        HFONT icon = nullptr;
    };

    struct Item {
        RECT pill{};
        RECT index_rect{};
        RECT text_rect{};
        RECT tag_rect{};
        std::wstring index_label;
        std::wstring text;
        std::wstring tag;
        bool latin = false;
        bool fix = false;
    };

    struct Layout {
        int width = 0;
        int height = 0;
        std::wstring segments;
        std::wstring pinyin;
        RECT segment_rect{};
        RECT pinyin_rect{};
        RECT caret_rect{};
        bool show_badge = false;
        RECT badge_rect{};
        RECT badge_icon_rect{};
        RECT badge_text_rect{};
        bool show_page = false;
        RECT prev_rect{};
        RECT page_rect{};
        RECT next_rect{};
        std::wstring page_text;
        std::vector<Item> items;
        bool show_hint = false;
        RECT hint_line{};
        RECT key_rect{};
        RECT hint_text_rect{};
        std::wstring hint_text;
        bool show_dev = false;
        RECT dev_rect{};
        std::vector<std::pair<std::wstring, RECT>> dev_lines;
    };

    void release_fonts() noexcept {
        HFONT* all[] = {&fonts_.preedit, &fonts_.preedit_latin, &fonts_.candidate,
                        &fonts_.candidate_active, &fonts_.latin, &fonts_.latin_active,
                        &fonts_.index, &fonts_.caption, &fonts_.keycap, &fonts_.icon};
        for (HFONT* f : all) {
            if (*f) {
                DeleteObject(*f);
                *f = nullptr;
            }
        }
        fonts_.dpi = 0;
        fonts_.percent = 0;
    }

    void ensure_fonts(UINT dpi, int percent) {
        percent = std::clamp(percent, 80, 150);
        if (fonts_.dpi == dpi && fonts_.percent == percent && fonts_.candidate) return;
        release_fonts();
        auto pt = [percent](int tenths) { return MulDiv(tenths, percent, 100); };
        fonts_.preedit = make_ui_font(dpi, pt(100), FW_NORMAL, kCjkFace);
        fonts_.preedit_latin = make_ui_font(dpi, pt(100), FW_NORMAL, kLatinFace);
        fonts_.candidate = make_ui_font(dpi, pt(115), FW_NORMAL, kCjkFace);
        fonts_.candidate_active = make_ui_font(dpi, pt(115), FW_SEMIBOLD, kCjkFace);
        fonts_.latin = make_ui_font(dpi, pt(115), FW_NORMAL, kLatinFace);
        fonts_.latin_active = make_ui_font(dpi, pt(115), FW_SEMIBOLD, kLatinFace);
        fonts_.index = make_ui_font(dpi, pt(90), FW_MEDIUM, kLatinFace);
        fonts_.caption = make_ui_font(dpi, pt(80), FW_NORMAL, kCjkFace);
        fonts_.keycap = make_ui_font(dpi, pt(75), FW_SEMIBOLD, kLatinFace);
        fonts_.icon = make_ui_font(dpi, pt(80), FW_NORMAL, kIconFace);
        fonts_.dpi = dpi;
        fonts_.percent = percent;
    }

    bool ensure_window() {
        if (hwnd_) return true;
        WNDCLASSEXW wc{};
        wc.cbSize = sizeof(wc);
        wc.style = 0;
        wc.lpfnWndProc = wnd_proc;
        wc.hInstance = g_module;
        wc.hCursor = LoadCursorW(nullptr, IDC_ARROW);
        wc.lpszClassName = kClassName;
        RegisterClassExW(&wc);
        hwnd_ = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST, kClassName, L"",
                                WS_POPUP, 0, 0, 0, 0, nullptr, nullptr, g_module, this);
        return hwnd_ != nullptr;
    }

    void release_surface() noexcept {
        if (mem_dc_) {
            SelectObject(mem_dc_, old_bmp_);
            DeleteDC(mem_dc_);
            mem_dc_ = nullptr;
            old_bmp_ = nullptr;
        }
        if (dib_) {
            DeleteObject(dib_);
            dib_ = nullptr;
        }
        bits_ = nullptr;
        surf_w_ = 0;
        surf_h_ = 0;
    }

    bool ensure_surface(HDC ref_dc, int w, int h) {
        if (w <= 0 || h <= 0) return false;
        if (dib_ && mem_dc_ && bits_ && surf_w_ == w && surf_h_ == h) return true;
        release_surface();
        BITMAPINFO bmi{};
        bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;  // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        void* bits = nullptr;
        dib_ = CreateDIBSection(ref_dc, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0);
        if (!dib_ || !bits) {
            release_surface();
            return false;
        }
        mem_dc_ = CreateCompatibleDC(ref_dc);
        if (!mem_dc_) {
            release_surface();
            return false;
        }
        old_bmp_ = SelectObject(mem_dc_, dib_);
        bits_ = static_cast<uint32_t*>(bits);
        surf_w_ = w;
        surf_h_ = h;
        opaque_mask_.resize(static_cast<size_t>(w) * static_cast<size_t>(h));
        return true;
    }

    void start_anim() noexcept {
        if (hwnd_ && !anim_running_) {
            SetTimer(hwnd_, kAnimTimer, kAnimTickMs, nullptr);
            anim_running_ = true;
        }
    }

    void stop_anim() noexcept {
        if (hwnd_ && anim_running_) {
            KillTimer(hwnd_, kAnimTimer);
        }
        anim_running_ = false;
    }

    static RECT offset_rect(const RECT& rc, int dx, int dy) {
        return RECT{rc.left + dx, rc.top + dy, rc.right + dx, rc.bottom + dy};
    }

    static float approach(float cur, float target, float dt_ms, float tau_ms) {
        const float diff = target - cur;
        if (std::fabs(diff) <= 0.5f) return target;
        const float factor = 1.0f - std::exp(-dt_ms / tau_ms);
        const float next = cur + diff * factor;
        return std::fabs(target - next) <= 0.5f ? target : next;
    }

    bool anim_settled() const noexcept {
        return opacity_ >= 254.5f && cur_x_ == target_x_ && cur_y_ == target_y_ &&
               cur_w_ == target_w_ && cur_h_ == target_h_;
    }

    void advance_anim(ULONGLONG now) {
        const float dt = std::clamp(static_cast<float>(now - last_tick_ms_), 1.0f, 50.0f);
        last_tick_ms_ = now;
        if (opacity_ < 255.0f) {
            const float elapsed = static_cast<float>(now - appear_start_ms_);
            const float u = std::clamp(elapsed / kAppearMs, 0.0f, 1.0f);
            const float eased = 1.0f - (1.0f - u) * (1.0f - u) * (1.0f - u);
            opacity_ = kStartOpacity + (255.0f - kStartOpacity) * eased;
            if (u >= 1.0f) opacity_ = 255.0f;
        }
        cur_x_ = approach(cur_x_, target_x_, dt, 28.0f);
        cur_y_ = approach(cur_y_, target_y_, dt, 28.0f);
        cur_w_ = approach(cur_w_, target_w_, dt, target_w_ >= cur_w_ ? 22.0f : 38.0f);
        cur_h_ = approach(cur_h_, target_h_, dt, target_h_ >= cur_h_ ? 22.0f : 38.0f);
    }

    // Tag for an English candidate: "纠错" when it is a spelling correction of
    // the typed letters, "EN" when it completes or equals them.
    static std::wstring english_tag(const std::wstring& candidate, const std::wstring& raw, bool* fix) {
        *fix = false;
        if (!is_ascii_text(candidate)) return {};
        const auto lower = lower_ascii(candidate);
        if (!raw.empty() && lower.compare(0, raw.size(), raw) != 0) {
            *fix = true;
            return L"纠错";
        }
        return L"EN";
    }

    HFONT item_font(const Item& item, bool active) const {
        if (item.latin) return active ? fonts_.latin_active : fonts_.latin;
        return active ? fonts_.candidate_active : fonts_.candidate;
    }

    Layout compute_layout(HDC dc, UINT dpi) {
        Layout out{};
        const int pad = scale_px(8, dpi);
        const int inset = scale_px(10, dpi);
        const int pill_px = scale_px(10, dpi);
        const int pill_py = scale_px(5, dpi);
        const int item_gap = scale_px(2, dpi);
        const int tag_px = scale_px(5, dpi);
        const int tag_py = scale_px(1, dpi);
        const int header_gap = scale_px(6, dpi);
        const int cluster_gap = scale_px(8, dpi);
        const int min_w = scale_px(model_.vertical ? 184 : 200, dpi);

        // Header: selected segments, remaining pinyin, caret; privacy badge and page on the right.
        split_preedit(model_.preedit, out.segments, out.pinyin);
        const SIZE seg_sz = measure_text(dc, fonts_.preedit, out.segments);
        const SIZE pin_sz =
            measure_text(dc, fonts_.preedit_latin, out.pinyin.empty() ? std::wstring(L"a") : out.pinyin);
        const int pin_w = out.pinyin.empty() ? 0 : static_cast<int>(pin_sz.cx);
        const int seg_gap = (out.segments.empty() || out.pinyin.empty()) ? 0 : scale_px(4, dpi);
        const int caret_w = std::max(1, scale_px(1, dpi));
        const int left_w = static_cast<int>(seg_sz.cx) + seg_gap + pin_w + scale_px(2, dpi) + caret_w;
        const int text_h = std::max<int>(seg_sz.cy, pin_sz.cy);

        out.show_badge = model_.is_private;
        const SIZE icon_sz = measure_text(dc, fonts_.icon, kGlyphShield);
        const SIZE badge_txt = measure_text(dc, fonts_.caption, L"隐私");
        const int badge_w = out.show_badge
                                ? tag_px + static_cast<int>(icon_sz.cx) + scale_px(3, dpi) +
                                      static_cast<int>(badge_txt.cx) + tag_px + scale_px(1, dpi)
                                : 0;
        const int badge_h = out.show_badge ? std::max<int>(icon_sz.cy, badge_txt.cy) + tag_py * 2 : 0;

        out.show_page = model_.has_prev || model_.has_next || model_.page > 0;
        out.page_text = std::to_wstring(model_.page + 1);
        const SIZE page_sz = measure_text(dc, fonts_.index, out.page_text);
        const SIZE chev_sz = measure_text(dc, fonts_.icon, kGlyphChevronRight);
        const int chev_gap = scale_px(4, dpi);
        const int page_w =
            out.show_page ? static_cast<int>(chev_sz.cx) * 2 + chev_gap * 2 + static_cast<int>(page_sz.cx) : 0;

        const int right_w = badge_w + ((out.show_badge && out.show_page) ? cluster_gap : 0) + page_w;
        const int header_h = std::max({text_h, badge_h, static_cast<int>(page_sz.cy)});
        const int header_min_w = inset + left_w + (right_w ? scale_px(24, dpi) + right_w : 0) + scale_px(4, dpi);
        const int header_top = pad;
        const int body_top = header_top + header_h + header_gap;

        // Candidates
        const std::wstring raw = raw_input(model_.preedit);
        out.items.reserve(model_.candidates.size());
        for (size_t i = 0; i < model_.candidates.size(); ++i) {
            Item item{};
            item.index_label = std::to_wstring(i + 1);
            item.text = model_.candidates[i];
            item.latin = is_ascii_text(item.text);
            item.tag = english_tag(item.text, raw, &item.fix);
            out.items.push_back(std::move(item));
        }

        int body_w = 0;
        int body_bottom = body_top;
        if (!model_.vertical) {
            const int idx_gap = scale_px(6, dpi);
            const int tag_gap = scale_px(8, dpi);
            int x = pad;
            for (size_t i = 0; i < out.items.size(); ++i) {
                Item& item = out.items[i];
                const SIZE idx_sz = measure_text(dc, fonts_.index, item.index_label);
                const SIZE txt_sz = measure_text(dc, item_font(item, i == 0), item.text);
                const SIZE tag_sz = measure_text(dc, fonts_.caption, item.tag);
                const int tag_w = item.tag.empty() ? 0 : static_cast<int>(tag_sz.cx) + tag_px * 2;
                const int content_h = std::max<int>(idx_sz.cy, txt_sz.cy);
                const int pill_w = pill_px + static_cast<int>(idx_sz.cx) + idx_gap + static_cast<int>(txt_sz.cx) +
                                   (tag_w ? tag_gap + tag_w : 0) + pill_px;
                const int pill_h = content_h + pill_py * 2;
                item.pill = {x, body_top, x + pill_w, body_top + pill_h};
                const int idx_y = body_top + (pill_h - static_cast<int>(idx_sz.cy)) / 2;
                const int txt_y = body_top + (pill_h - static_cast<int>(txt_sz.cy)) / 2;
                item.index_rect = {x + pill_px, idx_y, x + pill_px + idx_sz.cx, idx_y + idx_sz.cy};
                item.text_rect = {item.index_rect.right + idx_gap, txt_y,
                                  item.index_rect.right + idx_gap + txt_sz.cx, txt_y + txt_sz.cy};
                if (tag_w) {
                    const int th = static_cast<int>(tag_sz.cy) + tag_py * 2;
                    const int ty = body_top + (pill_h - th) / 2;
                    item.tag_rect = {item.text_rect.right + tag_gap, ty, item.text_rect.right + tag_gap + tag_w,
                                     ty + th};
                }
                x += pill_w + item_gap;
                body_bottom = std::max(body_bottom, static_cast<int>(item.pill.bottom));
            }
            body_w = out.items.empty() ? 0 : static_cast<int>(out.items.back().pill.right) - pad;
        } else {
            const int idx_gap = scale_px(10, dpi);
            const int tag_gap = scale_px(16, dpi);
            const int row_py = scale_px(6, dpi);
            int y = body_top;
            for (size_t i = 0; i < out.items.size(); ++i) {
                Item& item = out.items[i];
                const SIZE idx_sz = measure_text(dc, fonts_.index, item.index_label);
                const SIZE txt_sz = measure_text(dc, item_font(item, i == 0), item.text);
                const SIZE tag_sz = measure_text(dc, fonts_.caption, item.tag);
                const int tag_w = item.tag.empty() ? 0 : static_cast<int>(tag_sz.cx) + tag_px * 2;
                const int idx_col = std::max<int>(idx_sz.cx, scale_px(9, dpi));
                const int content_h = std::max<int>(idx_sz.cy, txt_sz.cy);
                const int row_h = content_h + row_py * 2;
                body_w = std::max(body_w, pill_px + idx_col + idx_gap + static_cast<int>(txt_sz.cx) +
                                              (tag_w ? tag_gap + tag_w : 0) + pill_px);
                const int idx_y = y + (row_h - static_cast<int>(idx_sz.cy)) / 2;
                const int txt_y = y + (row_h - static_cast<int>(txt_sz.cy)) / 2;
                item.pill = {pad, y, pad, y + row_h};  // right edge fixed once the width is known
                item.index_rect = {pad + pill_px, idx_y, pad + pill_px + idx_col, idx_y + idx_sz.cy};
                item.text_rect = {item.index_rect.right + idx_gap, txt_y, item.index_rect.right + idx_gap + txt_sz.cx,
                                  txt_y + txt_sz.cy};
                if (tag_w) {
                    const int th = static_cast<int>(tag_sz.cy) + tag_py * 2;
                    const int ty = y + (row_h - th) / 2;
                    item.tag_rect = {0, ty, tag_w, ty + th};  // x fixed below
                }
                y += row_h + item_gap;
                body_bottom = std::max(body_bottom, static_cast<int>(item.pill.bottom));
            }
        }

        // Footer key hint: Enter commits the typed letters, not the suggested word.
        int bottom = body_bottom;
        int hint_w = 0;
        if (model_.key_hint && !raw.empty() && !out.items.empty() && out.items[0].latin &&
            lower_ascii(out.items[0].text) != raw) {
            out.show_hint = true;
            out.hint_text = L"原样上屏 " + raw;
            const SIZE key_sz = measure_text(dc, fonts_.keycap, L"Enter");
            const SIZE hint_sz = measure_text(dc, fonts_.caption, out.hint_text);
            const int line_y = body_bottom + scale_px(5, dpi);
            out.hint_line = {pad + pill_px, line_y, 0, line_y + 1};  // right edge fixed below
            const int row_top = line_y + scale_px(5, dpi);
            const int kw = static_cast<int>(key_sz.cx) + scale_px(8, dpi);
            const int kh = static_cast<int>(key_sz.cy) + scale_px(2, dpi);
            const int row_h = std::max<int>(kh, hint_sz.cy);
            const int kx = pad + pill_px;
            const int ky = row_top + (row_h - kh) / 2;
            out.key_rect = {kx, ky, kx + kw, ky + kh};
            const int tx = out.key_rect.right + scale_px(6, dpi);
            const int ty = row_top + (row_h - static_cast<int>(hint_sz.cy)) / 2;
            out.hint_text_rect = {tx, ty, tx + hint_sz.cx, ty + hint_sz.cy};
            hint_w = pill_px + kw + scale_px(6, dpi) + static_cast<int>(hint_sz.cx) + pill_px;
            bottom = row_top + row_h;
        }

        // Keep opt-in diagnostics readable without turning the popup into an
        // unbounded single row on small monitors or at higher DPI.
        int dev_w = 0;
        if (!model_.dev_label.empty()) {
            constexpr size_t max_lines = 4;
            constexpr size_t max_chars_per_line = 160;
            const int max_line_w = scale_px(540, dpi);
            const int dev_top = bottom + scale_px(out.show_hint ? 4 : 6, dpi);
            int y = dev_top;
            const int dx = pad + pill_px;
            for (size_t start = 0; start < model_.dev_label.size() &&
                                   out.dev_lines.size() < max_lines;) {
                size_t end = model_.dev_label.find(L'\n', start);
                if (end == std::wstring::npos) end = model_.dev_label.size();
                auto line = model_.dev_label.substr(start, std::min(end - start, max_chars_per_line));
                if (!line.empty()) {
                    const SIZE sz = measure_text(dc, fonts_.caption, line);
                    const int w = std::min(static_cast<int>(sz.cx), max_line_w);
                    const int line_bottom = y + static_cast<int>(sz.cy);
                    out.dev_lines.emplace_back(std::move(line), RECT{dx, y, dx + w, line_bottom});
                    dev_w = std::max(dev_w, pill_px + w + pill_px);
                    y = line_bottom + scale_px(2, dpi);
                }
                start = end == model_.dev_label.size() ? end : end + 1;
            }
            if (!out.dev_lines.empty()) {
                out.show_dev = true;
                bottom = out.dev_lines.back().second.bottom;
                out.dev_rect = {dx, dev_top, dx + dev_w - pill_px * 2, bottom};
            }
        }

        const int content_w = std::max({header_min_w, body_w, hint_w, dev_w, min_w});
        out.width = pad * 2 + content_w;
        out.height = bottom + pad;
        if (out.show_hint) out.hint_line.right = out.width - pad - pill_px;

        if (model_.vertical) {
            for (auto& item : out.items) {
                item.pill.right = pad + content_w;
                if (!item.tag.empty()) {
                    const LONG tw = item.tag_rect.right - item.tag_rect.left;
                    item.tag_rect.right = item.pill.right - pill_px;
                    item.tag_rect.left = item.tag_rect.right - tw;
                }
            }
        }

        // Header placement
        const int hx = pad + inset;
        const int seg_y = header_top + (header_h - static_cast<int>(seg_sz.cy)) / 2;
        out.segment_rect = {hx, seg_y, hx + seg_sz.cx, seg_y + seg_sz.cy};
        const int pin_x = hx + static_cast<int>(seg_sz.cx) + seg_gap;
        const int pin_y = header_top + (header_h - static_cast<int>(pin_sz.cy)) / 2;
        out.pinyin_rect = {pin_x, pin_y, pin_x + pin_w, pin_y + pin_sz.cy};
        const int caret_x = static_cast<int>(out.pinyin_rect.right) + scale_px(2, dpi);
        const int caret_h = std::max(scale_px(12, dpi), text_h * 3 / 4);
        const int caret_y = header_top + (header_h - caret_h) / 2;
        out.caret_rect = {caret_x, caret_y, caret_x + caret_w, caret_y + caret_h};

        int rx = out.width - pad - scale_px(4, dpi);
        if (out.show_page) {
            const int chev_y = header_top + (header_h - static_cast<int>(chev_sz.cy)) / 2;
            const int page_y = header_top + (header_h - static_cast<int>(page_sz.cy)) / 2;
            out.next_rect = {rx - chev_sz.cx, chev_y, rx, chev_y + chev_sz.cy};
            rx -= static_cast<int>(chev_sz.cx) + chev_gap;
            out.page_rect = {rx - page_sz.cx, page_y, rx, page_y + page_sz.cy};
            rx -= static_cast<int>(page_sz.cx) + chev_gap;
            out.prev_rect = {rx - chev_sz.cx, chev_y, rx, chev_y + chev_sz.cy};
            rx -= static_cast<int>(chev_sz.cx) + cluster_gap;
        }
        if (out.show_badge) {
            const int by = header_top + (header_h - badge_h) / 2;
            out.badge_rect = {rx - badge_w, by, rx, by + badge_h};
            const int iy = by + (badge_h - static_cast<int>(icon_sz.cy)) / 2;
            const int ix = static_cast<int>(out.badge_rect.left) + tag_px;
            out.badge_icon_rect = {ix, iy, ix + icon_sz.cx, iy + icon_sz.cy};
            const int ty = by + (badge_h - static_cast<int>(badge_txt.cy)) / 2;
            const int tx = static_cast<int>(out.badge_icon_rect.right) + scale_px(3, dpi);
            out.badge_text_rect = {tx, ty, tx + badge_txt.cx, ty + badge_txt.cy};
        }
        return out;
    }

    bool layout_and_show(const RECT& caret, HMONITOR mon, bool reposition_only) {
        MONITORINFO info{};
        info.cbSize = sizeof(info);
        if (!mon) mon = MonitorFromRect(&caret, MONITOR_DEFAULTTONEAREST);
        if (!GetMonitorInfoW(mon, &info)) return false;

        HDC screen = GetDC(nullptr);
        if (!screen) return false;
        const UINT new_dpi = query_monitor_dpi(mon, screen);
        const bool need_layout = !reposition_only || new_dpi != dpi_ || layout_.width <= 0;
        dpi_ = new_dpi;
        if (need_layout) {
            ensure_fonts(dpi_, model_.font_percent);
            palette_ = resolve_palette(model_.theme);
            layout_ = compute_layout(screen, dpi_);
        }
        ReleaseDC(nullptr, screen);

        last_caret_ = caret;
        last_mon_ = mon;
        has_last_caret_ = true;

        const auto& area = info.rcWork;
        const LONG w = std::min<LONG>(layout_.width, area.right - area.left);
        const LONG h = std::min<LONG>(layout_.height, area.bottom - area.top);
        const LONG gap = scale_px(6, dpi_);
        const LONG x = std::clamp(caret.left, area.left, std::max(area.left, area.right - w));
        const LONG below = caret.bottom + gap;
        const LONG above = caret.top - gap - h;
        const bool place_above = below + h > area.bottom;
        const LONG y = std::clamp(place_above ? above : below, area.top,
                                  std::max(area.top, area.bottom - h));

        target_x_ = static_cast<float>(x);
        target_y_ = static_cast<float>(y);
        target_w_ = static_cast<float>(w);
        target_h_ = static_cast<float>(h);

        const ULONGLONG now = GetTickCount64();
        if (!visible_) {
            const float slide = static_cast<float>(scale_px(4, dpi_));
            cur_x_ = target_x_;
            cur_y_ = target_y_ + (place_above ? -slide : slide);
            cur_w_ = target_w_;
            cur_h_ = target_h_;
            opacity_ = kStartOpacity;
            appear_start_ms_ = now;
            last_tick_ms_ = now;
            render_layered();
            SetWindowPos(hwnd_, HWND_TOPMOST, 0, 0, 0, 0,
                         SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            visible_ = true;
            start_anim();
        } else {
            const float jump = std::fabs(target_x_ - cur_x_) + std::fabs(target_y_ - cur_y_);
            if (jump > static_cast<float>(scale_px(240, dpi_))) {
                cur_x_ = target_x_;
                cur_y_ = target_y_;
            }
            if (reposition_only && anim_settled()) return true;
            advance_anim(now);
            render_layered();
            if (anim_settled()) {
                stop_anim();
            } else {
                start_anim();
            }
        }
        return true;
    }

    // Draws the card interior (shapes + ClearType text) at offset (ox, oy) onto `pixels` / `mem`
    // for animated card dimensions (card_w, card_h), clipped safely inside `clip`.
    void draw_card_contents(HDC mem, uint32_t* pixels, int bmp_w, int bmp_h,
                            int ox, int oy, int card_w, int card_h, const RECT& clip) {
        const int dw = card_w - layout_.width;
        int header_dx = dw;
        if (dw < 0 && (layout_.show_badge || layout_.show_page)) {
            const int cluster_left = static_cast<int>(layout_.show_badge ? layout_.badge_rect.left : layout_.prev_rect.left);
            const int min_left = static_cast<int>(layout_.caret_rect.right) + scale_px(10, dpi_);
            header_dx = std::max(dw, min_left - cluster_left);
        }
        const float small_r = static_cast<float>(scale_px(4, dpi_));

        if (layout_.show_badge) {
            fill_rounded_rect_aa(pixels, bmp_w, bmp_h, offset_rect(layout_.badge_rect, ox + header_dx, oy),
                                 small_r, palette_.private_bg, &clip);
        }
        if (!layout_.items.empty()) {
            RECT pill = offset_rect(layout_.items[0].pill, ox, oy);
            if (model_.vertical) pill.right += dw;
            fill_rounded_rect_aa(pixels, bmp_w, bmp_h, pill, static_cast<float>(scale_px(6, dpi_)),
                                 palette_.active_bg, &clip);
        }
        for (const auto& item : layout_.items) {
            if (!item.tag.empty()) {
                const int tag_dx = model_.vertical ? ox + dw : ox;
                fill_rounded_rect_aa(pixels, bmp_w, bmp_h, offset_rect(item.tag_rect, tag_dx, oy),
                                     small_r, item.fix ? palette_.fix_bg : palette_.tag_bg, &clip);
            }
        }
        if (!layout_.segments.empty()) {
            const int thick = std::max(1, MulDiv(3, static_cast<int>(dpi_), 192));
            const RECT line{layout_.segment_rect.left + ox, layout_.segment_rect.bottom + oy,
                            layout_.segment_rect.right + ox, layout_.segment_rect.bottom + oy + thick};
            fill_rounded_rect_aa(pixels, bmp_w, bmp_h, line, 0.0f, palette_.accent, &clip);
        }
        fill_rounded_rect_aa(pixels, bmp_w, bmp_h, offset_rect(layout_.caret_rect, ox, oy),
                             0.0f, palette_.accent, &clip);
        if (layout_.show_hint) {
            RECT hline = offset_rect(layout_.hint_line, ox, oy);
            hline.right += dw;
            fill_rounded_rect_aa(pixels, bmp_w, bmp_h, hline, 0.0f, palette_.divider, &clip);
            const RECT key_rc = offset_rect(layout_.key_rect, ox, oy);
            fill_rounded_rect_aa(pixels, bmp_w, bmp_h, key_rc, 3.0f, palette_.key_border, &clip);
            const RECT inner{key_rc.left + 1, key_rc.top + 1, key_rc.right - 1, key_rc.bottom - 1};
            fill_rounded_rect_aa(pixels, bmp_w, bmp_h, inner, 2.0f, palette_.bg, &clip);
        }

        // ClearType text over the opaque interior surfaces, clipped inside the card.
        const int saved = SaveDC(mem);
        IntersectClipRect(mem, clip.left, clip.top, clip.right, clip.bottom);
        SetBkMode(mem, TRANSPARENT);
        draw_line_text(mem, fonts_.preedit, palette_.accent, layout_.segments,
                       offset_rect(layout_.segment_rect, ox, oy));
        draw_line_text(mem, fonts_.preedit_latin, palette_.preedit, layout_.pinyin,
                       offset_rect(layout_.pinyin_rect, ox, oy));
        if (layout_.show_badge) {
            draw_line_text(mem, fonts_.icon, palette_.private_text, kGlyphShield,
                           offset_rect(layout_.badge_icon_rect, ox + header_dx, oy));
            draw_line_text(mem, fonts_.caption, palette_.private_text, L"隐私",
                           offset_rect(layout_.badge_text_rect, ox + header_dx, oy));
        }
        if (layout_.show_page) {
            if (model_.has_prev) {
                draw_line_text(mem, fonts_.icon, palette_.muted, kGlyphChevronLeft,
                               offset_rect(layout_.prev_rect, ox + header_dx, oy), DT_CENTER);
            }
            draw_line_text(mem, fonts_.index, palette_.muted, layout_.page_text,
                           offset_rect(layout_.page_rect, ox + header_dx, oy), DT_CENTER);
            if (model_.has_next) {
                draw_line_text(mem, fonts_.icon, palette_.muted, kGlyphChevronRight,
                               offset_rect(layout_.next_rect, ox + header_dx, oy), DT_CENTER);
            }
        }
        for (size_t i = 0; i < layout_.items.size(); ++i) {
            const Item& item = layout_.items[i];
            const bool active = (i == 0);
            draw_line_text(mem, fonts_.index, active ? palette_.accent : palette_.muted, item.index_label,
                           offset_rect(item.index_rect, ox, oy), model_.vertical ? DT_CENTER : DT_LEFT);
            draw_line_text(mem, item_font(item, active), active ? palette_.active_text : palette_.text, item.text,
                           offset_rect(item.text_rect, ox, oy));
            if (!item.tag.empty()) {
                const int tag_dx = model_.vertical ? ox + dw : ox;
                draw_line_text(mem, fonts_.caption, item.fix ? palette_.fix_text : palette_.tag_text, item.tag,
                               offset_rect(item.tag_rect, tag_dx, oy), DT_CENTER);
            }
        }
        if (layout_.show_hint) {
            draw_line_text(mem, fonts_.keycap, palette_.preedit, L"Enter",
                           offset_rect(layout_.key_rect, ox, oy), DT_CENTER);
            draw_line_text(mem, fonts_.caption, palette_.muted, layout_.hint_text,
                           offset_rect(layout_.hint_text_rect, ox, oy));
        }
        for (const auto& line : layout_.dev_lines) {
            draw_line_text(mem, fonts_.caption, palette_.muted, line.first,
                           offset_rect(line.second, ox, oy), DT_LEFT | DT_END_ELLIPSIS);
        }
        if (saved) RestoreDC(mem, saved);
        (void)card_h;
    }

    // Atomic layered render: soft drop shadow + anti-aliased rounded card + ClearType text
    // committed in one UpdateLayeredWindow transaction (zero resize/DWM flicker).
    void render_layered() {
        if (!hwnd_) return;
        const int card_w = std::max(16, static_cast<int>(std::lround(cur_w_)));
        const int card_h = std::max(16, static_cast<int>(std::lround(cur_h_)));
        const int card_x = static_cast<int>(std::lround(cur_x_));
        const int card_y = static_cast<int>(std::lround(cur_y_));
        const BYTE alpha = static_cast<BYTE>(std::clamp(static_cast<int>(std::lround(opacity_)), 0, 255));

        const int sh_l = scale_px(10, dpi_);
        const int sh_t = scale_px(6, dpi_);
        const int sh_r = scale_px(10, dpi_);
        const int sh_b = scale_px(14, dpi_);
        const int win_w = card_w + sh_l + sh_r;
        const int win_h = card_h + sh_t + sh_b;
        const int win_x = card_x - sh_l;
        const int win_y = card_y - sh_t;

        HDC screen = GetDC(nullptr);
        if (!screen) return;
        if (!ensure_surface(screen, win_w, win_h)) {
            ReleaseDC(nullptr, screen);
            return;
        }

        const float rw = static_cast<float>(card_w) * 0.5f;
        const float rh = static_cast<float>(card_h) * 0.5f;
        const float r = std::clamp(static_cast<float>(scale_px(8, dpi_)), 0.0f, std::min(rw, rh));
        const float cx = static_cast<float>(sh_l) + rw;
        const float cy = static_cast<float>(sh_t) + rh;
        const float bx = rw - r;
        const float by = rh - r;
        const float sh_oy = static_cast<float>(scale_px(4, dpi_));
        const float sh_blur = std::max(1.0f, static_cast<float>(scale_px(10, dpi_)));
        const float max_sh_a = palette_.dark ? 0.36f : 0.16f;

        const uint32_t bg_px = to_pixel(palette_.bg);
        const float bg_r = static_cast<float>(GetRValue(palette_.bg));
        const float bg_g = static_cast<float>(GetGValue(palette_.bg));
        const float bg_b = static_cast<float>(GetBValue(palette_.bg));
        const float bdr_r = static_cast<float>(GetRValue(palette_.border));
        const float bdr_g = static_cast<float>(GetGValue(palette_.border));
        const float bdr_b = static_cast<float>(GetBValue(palette_.border));

        for (int y = 0; y < win_h; ++y) {
            uint32_t* row = bits_ + static_cast<size_t>(y) * static_cast<size_t>(win_w);
            uint8_t* mask_row = opaque_mask_.data() + static_cast<size_t>(y) * static_cast<size_t>(win_w);
            const float py = static_cast<float>(y) + 0.5f;
            const float dy = std::fabs(py - cy) - by;
            const float sdy = std::fabs(py - (cy + sh_oy)) - by;
            for (int x = 0; x < win_w; ++x) {
                const float px = static_cast<float>(x) + 0.5f;
                const float dx = std::fabs(px - cx) - bx;
                const float qx = std::max(dx, 0.0f);
                const float qy = std::max(dy, 0.0f);
                const float d_card = std::sqrt(qx * qx + qy * qy) + std::min(std::max(dx, dy), 0.0f) - r;
                if (d_card <= -1.5f) {
                    row[x] = bg_px;
                    mask_row[x] = 1;
                    continue;
                }
                const float outer_a = std::clamp(0.5f - d_card, 0.0f, 1.0f);
                const float inner_a = std::clamp(-0.5f - d_card, 0.0f, 1.0f);
                float out_a = outer_a;
                if (outer_a < 1.0f) {
                    const float sqy = std::max(sdy, 0.0f);
                    const float d_sh = std::sqrt(qx * qx + sqy * sqy) + std::min(std::max(dx, sdy), 0.0f) - r;
                    const float t = std::clamp((d_sh + 1.0f) / sh_blur, 0.0f, 1.0f);
                    const float sh_a = max_sh_a * (1.0f - t) * (1.0f - t);
                    out_a = outer_a + sh_a * (1.0f - outer_a);
                }
                const float cr = bdr_r + (bg_r - bdr_r) * inner_a;
                const float cg = bdr_g + (bg_g - bdr_g) * inner_a;
                const float cb = bdr_b + (bg_b - bdr_b) * inner_a;
                const uint32_t a8 = static_cast<uint32_t>(out_a * 255.0f + 0.5f);
                const uint32_t r8 = static_cast<uint32_t>(cr * outer_a + 0.5f);
                const uint32_t g8 = static_cast<uint32_t>(cg * outer_a + 0.5f);
                const uint32_t b8 = static_cast<uint32_t>(cb * outer_a + 0.5f);
                row[x] = (a8 << 24) | (r8 << 16) | (g8 << 8) | b8;
                mask_row[x] = outer_a >= 1.0f ? 1 : 0;
            }
        }

        const RECT clip{sh_l + 2, sh_t + 2, sh_l + card_w - 2, sh_t + card_h - 2};
        draw_card_contents(mem_dc_, bits_, win_w, win_h, sh_l, sh_t, card_w, card_h, clip);
        GdiFlush();

        // GDI ClearType text clears alpha to 0 on drawn pixels; restore 0xFF inside the opaque card.
        const int y_end = sh_t + card_h;
        const int x_end = sh_l + card_w;
        for (int y = sh_t; y < y_end; ++y) {
            uint32_t* row = bits_ + static_cast<size_t>(y) * static_cast<size_t>(win_w);
            const uint8_t* mask_row = opaque_mask_.data() + static_cast<size_t>(y) * static_cast<size_t>(win_w);
            for (int x = sh_l; x < x_end; ++x) {
                if (mask_row[x]) row[x] |= 0xFF000000u;
            }
        }

        POINT dst{win_x, win_y};
        POINT src{0, 0};
        SIZE sz{win_w, win_h};
        BLENDFUNCTION blend{AC_SRC_OVER, 0, alpha, AC_SRC_ALPHA};
        UpdateLayeredWindow(hwnd_, screen, &dst, &sz, mem_dc_, &src, 0, &blend, ULW_ALPHA);
        ReleaseDC(nullptr, screen);
    }

    void paint_preview_to(HDC target, int ox, int oy, int w, int h, COLORREF backdrop) {
        if (w <= 0 || h <= 0) return;
        BITMAPINFO bmi{};
        bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;  // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        void* bits = nullptr;
        HBITMAP dib = CreateDIBSection(target, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0);
        if (!dib || !bits) {
            if (dib) DeleteObject(dib);
            return;
        }
        HDC mem = CreateCompatibleDC(target);
        HGDIOBJ old_bmp = SelectObject(mem, dib);

        auto* pixels = static_cast<uint32_t*>(bits);
        const auto area = static_cast<size_t>(w) * static_cast<size_t>(h);
        std::fill_n(pixels, area, to_pixel(backdrop));
        const float r = static_cast<float>(scale_px(8, dpi_));
        fill_rounded_rect_aa(pixels, w, h, RECT{0, 0, w, h}, r, palette_.border);
        fill_rounded_rect_aa(pixels, w, h, RECT{1, 1, w - 1, h - 1}, r - 1.0f, palette_.bg);

        const RECT clip{2, 2, w - 2, h - 2};
        draw_card_contents(mem, pixels, w, h, 0, 0, w, h, clip);

        BitBlt(target, ox, oy, w, h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old_bmp);
        DeleteDC(mem);
        DeleteObject(dib);
    }

    void on_timer() {
        if (!visible_) {
            stop_anim();
            return;
        }
        advance_anim(GetTickCount64());
        render_layered();
        if (anim_settled()) stop_anim();
    }

    static LRESULT CALLBACK wnd_proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
        if (msg == WM_NCCREATE) {
            const auto* cs = reinterpret_cast<const CREATESTRUCTW*>(lp);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(cs->lpCreateParams));
            return TRUE;
        }
        auto* self = reinterpret_cast<CandidateWindow*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
        switch (msg) {
            case WM_ERASEBKGND:
                return 1;
            case WM_MOUSEACTIVATE:
                return MA_NOACTIVATE;
            case WM_LBUTTONUP:
                if (self) self->click(POINT{static_cast<short>(LOWORD(lp)), static_cast<short>(HIWORD(lp))});
                return 0;
            case WM_TIMER:
                if (self && wp == kAnimTimer) self->on_timer();
                return 0;
            default:
                break;
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }

    HWND hwnd_ = nullptr;
    UINT dpi_ = 96;
    bool visible_ = false;
    bool anim_running_ = false;
    bool has_last_caret_ = false;
    RECT last_caret_{};
    HMONITOR last_mon_ = nullptr;
    float target_x_ = 0.0f;
    float target_y_ = 0.0f;
    float target_w_ = 0.0f;
    float target_h_ = 0.0f;
    float cur_x_ = 0.0f;
    float cur_y_ = 0.0f;
    float cur_w_ = 0.0f;
    float cur_h_ = 0.0f;
    float opacity_ = 0.0f;
    ULONGLONG appear_start_ms_ = 0;
    ULONGLONG last_tick_ms_ = 0;
    HBITMAP dib_ = nullptr;
    HDC mem_dc_ = nullptr;
    HGDIOBJ old_bmp_ = nullptr;
    uint32_t* bits_ = nullptr;
    int surf_w_ = 0;
    int surf_h_ = 0;
    std::vector<uint8_t> opaque_mask_;
    Fonts fonts_{};
    Palette palette_{};
    CandidateModel model_{};
    Layout layout_{};
};

// Short-lived hint near the caret: the "中 / A" square after Ctrl+Space, or a
// notice pill when focus lands in a password field. Click-through, never
// activates, fades out on a timer.
class HintWindow {
public:
    enum class Kind { Mode, Notice };

    HintWindow() = default;
    HintWindow(const HintWindow&) = delete;
    HintWindow& operator=(const HintWindow&) = delete;
    ~HintWindow() { destroy(); }

    void destroy() noexcept {
        if (hwnd_) {
            DestroyWindow(hwnd_);
            hwnd_ = nullptr;
        }
        release_fonts();
    }

    void hide() noexcept {
        if (hwnd_) {
            KillTimer(hwnd_, kTimer);
            ShowWindow(hwnd_, SW_HIDE);
        }
    }

    void show_mode(bool chinese, const RECT& caret, DWORD theme) {
        kind_ = Kind::Mode;
        text_ = chinese ? L"中" : L"A";
        show(caret, theme, 800);
    }

    void show_notice(const std::wstring& text, const RECT& caret, DWORD theme) {
        kind_ = Kind::Notice;
        text_ = text;
        show(caret, theme, 1500);
    }

private:
    static constexpr wchar_t kClassName[] = L"LexoraHintWindowV1";
    static constexpr UINT_PTR kTimer = 1;
    static constexpr UINT kTick = 40;
    static constexpr UINT kFadeMs = 200;

    void release_fonts() noexcept {
        HFONT* all[] = {&mode_font_, &text_font_, &icon_font_};
        for (HFONT* f : all) {
            if (*f) {
                DeleteObject(*f);
                *f = nullptr;
            }
        }
        font_dpi_ = 0;
    }

    bool ensure_window() {
        if (hwnd_) return true;
        WNDCLASSEXW wc{};
        wc.cbSize = sizeof(wc);
        wc.lpfnWndProc = wnd_proc;
        wc.hInstance = g_module;
        wc.lpszClassName = kClassName;
        RegisterClassExW(&wc);
        hwnd_ = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST, kClassName,
            L"", WS_POPUP, 0, 0, 0, 0, nullptr, nullptr, g_module, this);
        return hwnd_ != nullptr;
    }

    void show(const RECT& caret, DWORD theme, UINT duration_ms) {
        if (!ensure_window()) return;
        HMONITOR mon = MonitorFromRect(&caret, MONITOR_DEFAULTTONEAREST);
        MONITORINFO info{};
        info.cbSize = sizeof(info);
        if (!GetMonitorInfoW(mon, &info)) return;
        const UINT dpi = query_monitor_dpi(mon, nullptr);
        if (font_dpi_ != dpi) {
            release_fonts();
            mode_font_ = make_ui_font(dpi, 120, FW_SEMIBOLD, kCjkFace);
            text_font_ = make_ui_font(dpi, 90, FW_NORMAL, kCjkFace);
            icon_font_ = make_ui_font(dpi, 90, FW_NORMAL, kIconFace);
            font_dpi_ = dpi;
        }
        dpi_ = dpi;
        dark_ = theme_is_dark(theme);
        pal_ = resolve_palette(theme);

        HDC screen = GetDC(nullptr);
        int w = 0;
        int h = 0;
        if (kind_ == Kind::Mode) {
            w = h = scale_px(34, dpi);
        } else {
            const SIZE icon = measure_text(screen, icon_font_, kGlyphLock);
            const SIZE txt = measure_text(screen, text_font_, text_);
            w = scale_px(8, dpi) + static_cast<int>(icon.cx) + scale_px(6, dpi) + static_cast<int>(txt.cx) +
                scale_px(10, dpi);
            h = std::max<int>(icon.cy, txt.cy) + scale_px(10, dpi);
        }
        ReleaseDC(nullptr, screen);

        const auto& area = info.rcWork;
        const int gap = scale_px(6, dpi);
        int x = kind_ == Kind::Mode ? static_cast<int>(caret.right) + gap : static_cast<int>(caret.left);
        int y = kind_ == Kind::Mode ? static_cast<int>(caret.top + caret.bottom) / 2 - h / 2
                                    : static_cast<int>(caret.bottom) + gap;
        if (kind_ == Kind::Notice && y + h > area.bottom) y = static_cast<int>(caret.top) - gap - h;
        x = std::clamp(x, static_cast<int>(area.left), std::max(static_cast<int>(area.left), static_cast<int>(area.right) - w));
        y = std::clamp(y, static_cast<int>(area.top), std::max(static_cast<int>(area.top), static_cast<int>(area.bottom) - h));

        width_ = w;
        height_ = h;
        SetWindowPos(hwnd_, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_HIDEWINDOW);
        render(255);
        ShowWindow(hwnd_, SW_SHOWNOACTIVATE);
        remaining_ms_ = duration_ms;
        SetTimer(hwnd_, kTimer, kTick, nullptr);
    }

    // Draws the hint into a premultiplied 32-bit DIB and pushes it with UpdateLayeredWindow.
    void render(BYTE opacity) {
        if (!hwnd_ || width_ <= 0 || height_ <= 0) return;
        const int w = width_;
        const int h = height_;
        BITMAPINFO bmi{};
        bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        HDC screen = GetDC(nullptr);
        void* bits = nullptr;
        HBITMAP dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0);
        if (!dib || !bits) {
            if (dib) DeleteObject(dib);
            ReleaseDC(nullptr, screen);
            return;
        }
        HDC mem = CreateCompatibleDC(screen);
        HGDIOBJ old_bmp = SelectObject(mem, dib);
        auto* pixels = static_cast<uint32_t*>(bits);
        const auto area = static_cast<size_t>(w) * static_cast<size_t>(h);

        // Paint onto a key colour, then turn that colour back into transparency so
        // the rounded edges are anti-aliased against nothing.
        const COLORREF fill = kind_ == Kind::Mode ? pal_.bg : (dark_ ? RGB(243, 243, 243) : RGB(44, 44, 44));
        const COLORREF edge = kind_ == Kind::Mode ? pal_.border : fill;
        const COLORREF ink = kind_ == Kind::Mode ? pal_.accent : (dark_ ? RGB(31, 35, 40) : RGB(243, 243, 243));
        std::vector<uint8_t> coverage(area, 0);
        std::fill_n(pixels, area, 0u);
        const float radius = static_cast<float>(scale_px(kind_ == Kind::Mode ? 8 : 6, dpi_));
        fill_rounded_rect_aa(pixels, w, h, RECT{0, 0, w, h}, radius, RGB(255, 255, 255));
        for (size_t i = 0; i < area; ++i) coverage[i] = static_cast<uint8_t>(pixels[i] & 0xFFu);
        std::fill_n(pixels, area, to_pixel(fill));
        if (edge != fill) {
            fill_rounded_rect_aa(pixels, w, h, RECT{0, 0, w, h}, radius, edge);
            fill_rounded_rect_aa(pixels, w, h, RECT{1, 1, w - 1, h - 1}, radius - 1.0f, fill);
        }

        SetBkMode(mem, TRANSPARENT);
        if (kind_ == Kind::Mode) {
            draw_line_text(mem, mode_font_, ink, text_, RECT{0, 0, w, h}, DT_CENTER);
        } else {
            const SIZE icon = measure_text(mem, icon_font_, kGlyphLock);
            const int ix = scale_px(8, dpi_);
            draw_line_text(mem, icon_font_, ink, kGlyphLock, RECT{ix, 0, ix + icon.cx, h});
            const int tx = ix + static_cast<int>(icon.cx) + scale_px(6, dpi_);
            draw_line_text(mem, text_font_, ink, text_, RECT{tx, 0, w, h});
        }
        GdiFlush();

        // GDI text leaves alpha at 0; apply the shape coverage and premultiply.
        for (size_t i = 0; i < area; ++i) {
            const uint32_t a = coverage[i];
            const uint32_t p = pixels[i];
            const uint32_t r = ((p >> 16) & 0xFFu) * a / 255u;
            const uint32_t g = ((p >> 8) & 0xFFu) * a / 255u;
            const uint32_t b = (p & 0xFFu) * a / 255u;
            pixels[i] = (a << 24) | (r << 16) | (g << 8) | b;
        }

        POINT src{0, 0};
        SIZE size{w, h};
        BLENDFUNCTION blend{AC_SRC_OVER, 0, opacity, AC_SRC_ALPHA};
        UpdateLayeredWindow(hwnd_, screen, nullptr, &size, mem, &src, 0, &blend, ULW_ALPHA);

        SelectObject(mem, old_bmp);
        DeleteDC(mem);
        DeleteObject(dib);
        ReleaseDC(nullptr, screen);
    }

    void tick() {
        remaining_ms_ = remaining_ms_ > kTick ? remaining_ms_ - kTick : 0;
        if (remaining_ms_ == 0) {
            hide();
            return;
        }
        if (remaining_ms_ < kFadeMs) {
            render(static_cast<BYTE>(255u * remaining_ms_ / kFadeMs));
        }
    }

    static LRESULT CALLBACK wnd_proc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
        if (msg == WM_NCCREATE) {
            const auto* cs = reinterpret_cast<const CREATESTRUCTW*>(lp);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(cs->lpCreateParams));
            return TRUE;
        }
        auto* self = reinterpret_cast<HintWindow*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
        switch (msg) {
            case WM_TIMER:
                if (self && wp == kTimer) self->tick();
                return 0;
            case WM_MOUSEACTIVATE:
                return MA_NOACTIVATE;
            case WM_NCHITTEST:
                return HTTRANSPARENT;
            default:
                break;
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }

    HWND hwnd_ = nullptr;
    Kind kind_ = Kind::Mode;
    std::wstring text_;
    UINT dpi_ = 96;
    UINT font_dpi_ = 0;
    HFONT mode_font_ = nullptr;
    HFONT text_font_ = nullptr;
    HFONT icon_font_ = nullptr;
    bool dark_ = false;
    Palette pal_{};
    int width_ = 0;
    int height_ = 0;
    UINT remaining_ms_ = 0;
};

}  // namespace lexora_ui
