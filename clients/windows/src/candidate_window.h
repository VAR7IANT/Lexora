#pragma once

#include "common.h"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <string>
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
    DWORD theme = 0;  // 0 = Follow system, 1 = Light, 2 = Dark
};

struct Palette {
    COLORREF bg;
    COLORREF border;
    COLORREF divider;
    COLORREF preedit;
    COLORREF badge_bg;
    COLORREF badge_text;
    COLORREF active_bg;
    COLORREF active_index;
    COLORREF active_text;
    COLORREF accent;
    COLORREF index;
    COLORREF text;
    COLORREF muted;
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

inline Palette resolve_palette(DWORD theme) {
    const bool dark = (theme == 2) || (theme == 0 && system_uses_dark_theme());
    if (dark) {
        return Palette{
            RGB(32, 33, 36),     // bg
            RGB(66, 70, 77),     // border
            RGB(52, 55, 61),     // divider
            RGB(232, 234, 237),  // preedit
            RGB(47, 51, 58),     // badge_bg
            RGB(154, 160, 166),  // badge_text
            RGB(42, 58, 78),     // active_bg
            RGB(118, 198, 255),  // active_index
            RGB(255, 255, 255),  // active_text
            RGB(96, 205, 255),   // accent
            RGB(154, 160, 166),  // index
            RGB(226, 229, 233),  // text
            RGB(132, 138, 146),  // muted
            true,
        };
    }
    return Palette{
        RGB(255, 255, 255),  // bg
        RGB(220, 224, 232),  // border
        RGB(238, 241, 246),  // divider
        RGB(31, 35, 40),     // preedit
        RGB(241, 244, 249),  // badge_bg
        RGB(92, 102, 114),   // badge_text
        RGB(234, 243, 255),  // active_bg
        RGB(0, 103, 192),    // active_index
        RGB(15, 23, 42),     // active_text
        RGB(0, 103, 192),    // accent
        RGB(115, 124, 136),  // index
        RGB(31, 35, 40),     // text
        RGB(140, 149, 159),  // muted
        false,
    };
}

inline int scale_px(int px, UINT dpi) {
    return MulDiv(px, static_cast<int>(dpi), 96);
}

inline bool apply_dwm_frame(HWND hwnd, const Palette& pal) {
    using DwmSetWindowAttributeFn = HRESULT(WINAPI*)(HWND, DWORD, LPCVOID, DWORD);
    static const auto set_attr = []() -> DwmSetWindowAttributeFn {
        if (auto dwm = LoadLibraryExW(L"dwmapi.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
            return reinterpret_cast<DwmSetWindowAttributeFn>(
                GetProcAddress(dwm, "DwmSetWindowAttribute"));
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

// Anti-aliased filled rounded rectangle blended onto a 32-bit top-down BGRA DIB.
inline void fill_rounded_rect_aa(uint32_t* pixels, int bmp_w, int bmp_h,
                                 const RECT& rc, float radius, COLORREF color) {
    const int x0 = std::max(0, static_cast<int>(rc.left));
    const int y0 = std::max(0, static_cast<int>(rc.top));
    const int x1 = std::min(bmp_w, static_cast<int>(rc.right));
    const int y1 = std::min(bmp_h, static_cast<int>(rc.bottom));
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
                const int nr = static_cast<int>(dr + (sr - dr) * alpha + 0.5f);
                const int ng = static_cast<int>(dg + (sg - dg) * alpha + 0.5f);
                const int nb = static_cast<int>(db + (sb - db) * alpha + 0.5f);
                row[x] = (0xFFu << 24) | (static_cast<uint32_t>(nr) << 16) |
                         (static_cast<uint32_t>(ng) << 8) | static_cast<uint32_t>(nb);
            }
        }
    }
}

class CandidateWindow {
public:
    CandidateWindow() = default;
    CandidateWindow(const CandidateWindow&) = delete;
    CandidateWindow& operator=(const CandidateWindow&) = delete;
    ~CandidateWindow() { destroy(); }

    void destroy() noexcept {
        if (hwnd_) {
            DestroyWindow(hwnd_);
            hwnd_ = nullptr;
        }
        release_fonts();
    }

    bool visible() const noexcept { return hwnd_ && IsWindowVisible(hwnd_); }
    bool has_content() const noexcept { return !model_.candidates.empty(); }

    void hide() noexcept {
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
        return layout_and_show(caret, mon);
    }

    bool reposition(const RECT& caret, HMONITOR mon) {
        if (!hwnd_ || model_.candidates.empty()) return false;
        return layout_and_show(caret, mon);
    }

private:
    static constexpr wchar_t kClassName[] = L"LexoraCandidateWindowV1";

    struct Fonts {
        UINT dpi = 0;
        HFONT preedit = nullptr;
        HFONT candidate = nullptr;
        HFONT candidate_active = nullptr;
        HFONT index = nullptr;
        HFONT badge = nullptr;
    };

    struct Layout {
        int width = 0;
        int height = 0;
        RECT header_rect{};
        RECT preedit_rect{};
        RECT badge_rect{};
        std::wstring badge_text;
        int divider_y = 0;
        struct Item {
            RECT pill{};
            RECT index_rect{};
            RECT text_rect{};
            std::wstring index_label;
            std::wstring text;
        };
        std::vector<Item> items;
    };

    void release_fonts() noexcept {
        auto del = [](HFONT& f) {
            if (f) {
                DeleteObject(f);
                f = nullptr;
            }
        };
        del(fonts_.preedit);
        del(fonts_.candidate);
        del(fonts_.candidate_active);
        del(fonts_.index);
        del(fonts_.badge);
        fonts_.dpi = 0;
    }

    void ensure_fonts(UINT dpi) {
        if (fonts_.dpi == dpi && fonts_.candidate) return;
        release_fonts();
        auto make = [&](int pt_tenths, int weight) -> HFONT {
            const int height = -MulDiv(pt_tenths, static_cast<int>(dpi), 720);
            return CreateFontW(height, 0, 0, 0, weight, FALSE, FALSE, FALSE, DEFAULT_CHARSET,
                               OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY,
                               DEFAULT_PITCH | FF_DONTCARE, L"Microsoft YaHei UI");
        };
        fonts_.preedit = make(100, FW_NORMAL);           // 10.0pt
        fonts_.candidate = make(115, FW_NORMAL);         // 11.5pt
        fonts_.candidate_active = make(115, FW_SEMIBOLD);// 11.5pt semibold
        fonts_.index = make(95, FW_NORMAL);              // 9.5pt
        fonts_.badge = make(85, FW_NORMAL);              // 8.5pt
        fonts_.dpi = dpi;
    }

    static SIZE measure(HDC dc, HFONT font, const std::wstring& text) {
        if (text.empty()) return {0, 0};
        HGDIOBJ prev = SelectObject(dc, font ? font : GetStockObject(DEFAULT_GUI_FONT));
        RECT rc{};
        DrawTextW(dc, text.c_str(), static_cast<int>(text.size()), &rc,
                  DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, prev);
        return {rc.right - rc.left, rc.bottom - rc.top};
    }

    static UINT query_monitor_dpi(HMONITOR mon, HDC dc) {
        using GetDpiForMonitorFn = HRESULT(WINAPI*)(HMONITOR, int, UINT*, UINT*);
        static const auto get_dpi = []() -> GetDpiForMonitorFn {
            if (auto shcore = LoadLibraryExW(L"shcore.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
                return reinterpret_cast<GetDpiForMonitorFn>(GetProcAddress(shcore, "GetDpiForMonitor"));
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

    bool ensure_window() {
        if (hwnd_) return true;
        WNDCLASSEXW wc{};
        wc.cbSize = sizeof(wc);
        wc.style = CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW;
        wc.lpfnWndProc = wnd_proc;
        wc.hInstance = g_module;
        wc.hCursor = LoadCursorW(nullptr, IDC_ARROW);
        wc.lpszClassName = kClassName;
        RegisterClassExW(&wc);
        hwnd_ = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            kClassName, L"", WS_POPUP, 0, 0, 0, 0,
            nullptr, nullptr, g_module, this);
        return hwnd_ != nullptr;
    }

    Layout compute_layout(HDC dc, UINT dpi) {
        Layout out{};
        const int pad_x = scale_px(10, dpi);
        const int pad_y = scale_px(8, dpi);
        const int pill_px = scale_px(8, dpi);
        const int pill_py = scale_px(4, dpi);
        const int item_gap = scale_px(4, dpi);
        const int idx_gap = scale_px(5, dpi);
        const int row_gap = scale_px(6, dpi);

        // Header badge (privacy indicator, EN hint, and/or pagination)
        auto is_ascii_word = [](const std::wstring& s) {
            if (s.empty()) return false;
            for (wchar_t ch : s) {
                if (ch < 0x20 || ch > 0x7E) return false;
            }
            return true;
        };
        std::wstring badge;
        if (model_.is_private) badge += L"隐私";
        if (!model_.candidates.empty() && is_ascii_word(model_.candidates[0])) {
            if (!badge.empty()) badge += L" · ";
            badge += L"EN";
        }
        if (model_.has_prev || model_.has_next || model_.page > 0) {
            if (!badge.empty()) badge += L" · ";
            if (model_.has_prev) badge += L"‹ ";
            badge += std::to_wstring(model_.page + 1);
            if (model_.has_next) badge += L" ›";
        }
        out.badge_text = badge;

        const SIZE preedit_sz = measure(dc, fonts_.preedit, model_.preedit.empty() ? L" " : model_.preedit);
        const SIZE badge_sz = measure(dc, fonts_.badge, badge);
        const int badge_pad_x = badge.empty() ? 0 : scale_px(6, dpi);
        const int badge_pad_y = badge.empty() ? 0 : scale_px(2, dpi);
        const int badge_w = badge.empty() ? 0 : badge_sz.cx + badge_pad_x * 2;
        const int badge_h = badge.empty() ? 0 : badge_sz.cy + badge_pad_y * 2;
        const int header_h = std::max<int>(preedit_sz.cy, badge_h);
        const int header_gap = badge.empty() ? 0 : scale_px(16, dpi);
        const int header_min_w = preedit_sz.cx + header_gap + badge_w;

        out.header_rect = {pad_x, pad_y, pad_x + header_min_w, pad_y + header_h};
        out.divider_y = out.header_rect.bottom + row_gap;
        const int body_top = out.divider_y + 1 + row_gap;

        if (!model_.vertical) {
            // Horizontal candidate bar (default, modern Win11/macOS style)
            int x = pad_x;
            int max_row_h = 0;
            for (size_t i = 0; i < model_.candidates.size(); ++i) {
                Layout::Item item{};
                item.index_label = std::to_wstring(i + 1);
                item.text = model_.candidates[i];
                const SIZE idx_sz = measure(dc, fonts_.index, item.index_label);
                const SIZE txt_sz = measure(dc, i == 0 ? fonts_.candidate_active : fonts_.candidate, item.text);
                const int content_h = std::max<int>(idx_sz.cy, txt_sz.cy);
                const int pill_w = pill_px + idx_sz.cx + idx_gap + txt_sz.cx + pill_px;
                const int pill_h = content_h + pill_py * 2;
                max_row_h = std::max(max_row_h, pill_h);
                item.pill = {x, body_top, x + pill_w, body_top + pill_h};
                const int idx_y = body_top + (pill_h - idx_sz.cy) / 2;
                const int txt_y = body_top + (pill_h - txt_sz.cy) / 2;
                item.index_rect = {x + pill_px, idx_y, x + pill_px + idx_sz.cx, idx_y + idx_sz.cy};
                item.text_rect = {item.index_rect.right + idx_gap, txt_y,
                                  item.index_rect.right + idx_gap + txt_sz.cx, txt_y + txt_sz.cy};
                x += pill_w + item_gap;
                out.items.push_back(std::move(item));
            }
            const int body_w = out.items.empty() ? 0 : (out.items.back().pill.right - pad_x);
            const int content_w = std::max({header_min_w, body_w, scale_px(180, dpi)});
            out.width = content_w + pad_x * 2;
            out.height = body_top + max_row_h + pad_y;
        } else {
            // Vertical candidate list
            int max_row_w = scale_px(160, dpi);
            int y = body_top;
            const int v_pill_px = scale_px(10, dpi);
            const int v_pill_py = scale_px(5, dpi);
            const int v_gap = scale_px(2, dpi);
            for (size_t i = 0; i < model_.candidates.size(); ++i) {
                Layout::Item item{};
                item.index_label = std::to_wstring(i + 1);
                item.text = model_.candidates[i];
                const SIZE idx_sz = measure(dc, fonts_.index, item.index_label);
                const SIZE txt_sz = measure(dc, i == 0 ? fonts_.candidate_active : fonts_.candidate, item.text);
                const int content_h = std::max<int>(idx_sz.cy, txt_sz.cy);
                const int pill_h = content_h + v_pill_py * 2;
                const int needed_w = v_pill_px + idx_sz.cx + scale_px(8, dpi) + txt_sz.cx + v_pill_px;
                max_row_w = std::max(max_row_w, needed_w);
                item.pill = {pad_x, y, pad_x + needed_w, y + pill_h};
                const int idx_y = y + (pill_h - idx_sz.cy) / 2;
                const int txt_y = y + (pill_h - txt_sz.cy) / 2;
                item.index_rect = {pad_x + v_pill_px, idx_y, pad_x + v_pill_px + idx_sz.cx, idx_y + idx_sz.cy};
                item.text_rect = {item.index_rect.right + scale_px(8, dpi), txt_y,
                                  item.index_rect.right + scale_px(8, dpi) + txt_sz.cx, txt_y + txt_sz.cy};
                y += pill_h + v_gap;
                out.items.push_back(std::move(item));
            }
            const int content_w = std::max(header_min_w, max_row_w);
            for (auto& item : out.items) {
                item.pill.right = pad_x + content_w;
            }
            out.width = content_w + pad_x * 2;
            out.height = (out.items.empty() ? body_top : out.items.back().pill.bottom) + pad_y;
        }

        out.header_rect.right = out.width - pad_x;
        const int preedit_y = out.header_rect.top + (header_h - preedit_sz.cy) / 2;
        out.preedit_rect = {pad_x + scale_px(2, dpi), preedit_y,
                            out.header_rect.right - badge_w - (badge.empty() ? 0 : scale_px(8, dpi)),
                            preedit_y + preedit_sz.cy};
        if (!badge.empty()) {
            const int by = out.header_rect.top + (header_h - badge_h) / 2;
            out.badge_rect = {out.header_rect.right - badge_w, by, out.header_rect.right, by + badge_h};
        }
        return out;
    }

    bool layout_and_show(const RECT& caret, HMONITOR mon) {
        MONITORINFO info{};
        info.cbSize = sizeof(info);
        if (!mon) mon = MonitorFromRect(&caret, MONITOR_DEFAULTTONEAREST);
        if (!GetMonitorInfoW(mon, &info)) return false;

        HDC dc = GetDC(hwnd_);
        if (!dc) return false;
        dpi_ = query_monitor_dpi(mon, dc);
        ensure_fonts(dpi_);
        palette_ = resolve_palette(model_.theme);
        layout_ = compute_layout(dc, dpi_);
        ReleaseDC(hwnd_, dc);

        dwm_rounded_ = apply_dwm_frame(hwnd_, palette_);

        const auto& area = info.rcWork;
        const LONG w = std::min<LONG>(layout_.width, area.right - area.left);
        const LONG h = std::min<LONG>(layout_.height, area.bottom - area.top);
        const LONG gap = scale_px(6, dpi_);
        const LONG x = std::clamp(caret.left, area.left, std::max(area.left, area.right - w));
        const LONG below = caret.bottom + gap;
        const LONG above = caret.top - gap - h;
        const LONG y = std::clamp(below + h <= area.bottom ? below : above,
                                  area.top, std::max(area.top, area.bottom - h));

        SetWindowPos(hwnd_, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        InvalidateRect(hwnd_, nullptr, FALSE);
        UpdateWindow(hwnd_);
        return true;
    }

    void paint(HDC target) {
        RECT client{};
        GetClientRect(hwnd_, &client);
        const int w = client.right - client.left;
        const int h = client.bottom - client.top;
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
        if (!dib || !bits) return;
        HDC mem = CreateCompatibleDC(target);
        HGDIOBJ old_bmp = SelectObject(mem, dib);

        auto* pixels = static_cast<uint32_t*>(bits);
        const uint32_t bg32 = (0xFFu << 24) |
                              (static_cast<uint32_t>(GetRValue(palette_.bg)) << 16) |
                              (static_cast<uint32_t>(GetGValue(palette_.bg)) << 8) |
                              static_cast<uint32_t>(GetBValue(palette_.bg));
        std::fill_n(pixels, static_cast<size_t>(w) * static_cast<size_t>(h), bg32);

        // Subtle 1px client border fallback on Windows 10 (where DWM rounded border is absent)
        if (!dwm_rounded_ && w >= 2 && h >= 2) {
            const uint32_t bdr32 = (0xFFu << 24) |
                                   (static_cast<uint32_t>(GetRValue(palette_.border)) << 16) |
                                   (static_cast<uint32_t>(GetGValue(palette_.border)) << 8) |
                                   static_cast<uint32_t>(GetBValue(palette_.border));
            std::fill_n(pixels, static_cast<size_t>(w), bdr32);
            std::fill_n(pixels + static_cast<size_t>(h - 1) * static_cast<size_t>(w),
                        static_cast<size_t>(w), bdr32);
            for (int y = 0; y < h; ++y) {
                pixels[static_cast<size_t>(y) * static_cast<size_t>(w)] = bdr32;
                pixels[static_cast<size_t>(y) * static_cast<size_t>(w) + static_cast<size_t>(w - 1)] = bdr32;
            }
        }

        // Subtle divider line between preedit header and candidates
        const int pad_x = scale_px(10, dpi_);
        if (layout_.divider_y >= 0 && layout_.divider_y < h) {
            const uint32_t div32 = (0xFFu << 24) |
                                   (static_cast<uint32_t>(GetRValue(palette_.divider)) << 16) |
                                   (static_cast<uint32_t>(GetGValue(palette_.divider)) << 8) |
                                   static_cast<uint32_t>(GetBValue(palette_.divider));
            uint32_t* row = pixels + static_cast<size_t>(layout_.divider_y) * static_cast<size_t>(w);
            for (int x = pad_x; x < w - pad_x; ++x) row[x] = div32;
        }

        // Badge rounded pill
        if (!layout_.badge_text.empty()) {
            fill_rounded_rect_aa(pixels, w, h, layout_.badge_rect,
                                 static_cast<float>(scale_px(4, dpi_)), palette_.badge_bg);
        }

        // Active (first) candidate rounded pill + subtle accent bar in vertical mode
        if (!layout_.items.empty()) {
            const auto& first = layout_.items[0];
            fill_rounded_rect_aa(pixels, w, h, first.pill,
                                 static_cast<float>(scale_px(6, dpi_)), palette_.active_bg);
            if (model_.vertical) {
                const int bar_w = std::max(2, scale_px(3, dpi_));
                const int bar_m = scale_px(5, dpi_);
                RECT bar{first.pill.left + scale_px(2, dpi_), first.pill.top + bar_m,
                         first.pill.left + scale_px(2, dpi_) + bar_w, first.pill.bottom - bar_m};
                fill_rounded_rect_aa(pixels, w, h, bar, static_cast<float>(bar_w) * 0.5f, palette_.accent);
            }
        }

        // Draw crisp ClearType text over opaque filled regions
        SetBkMode(mem, TRANSPARENT);
        if (!model_.preedit.empty()) {
            HGDIOBJ prev = SelectObject(mem, fonts_.preedit);
            SetTextColor(mem, palette_.preedit);
            RECT rc = layout_.preedit_rect;
            DrawTextW(mem, model_.preedit.c_str(), static_cast<int>(model_.preedit.size()), &rc,
                      DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            SelectObject(mem, prev);
        }
        if (!layout_.badge_text.empty()) {
            HGDIOBJ prev = SelectObject(mem, fonts_.badge);
            SetTextColor(mem, palette_.badge_text);
            RECT rc = layout_.badge_rect;
            DrawTextW(mem, layout_.badge_text.c_str(), static_cast<int>(layout_.badge_text.size()), &rc,
                      DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(mem, prev);
        }

        for (size_t i = 0; i < layout_.items.size(); ++i) {
            const auto& item = layout_.items[i];
            const bool active = (i == 0);
            HGDIOBJ prev_idx = SelectObject(mem, fonts_.index);
            SetTextColor(mem, active ? palette_.active_index : palette_.index);
            RECT irc = item.index_rect;
            DrawTextW(mem, item.index_label.c_str(), static_cast<int>(item.index_label.size()), &irc,
                      DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(mem, prev_idx);

            HGDIOBJ prev_txt = SelectObject(mem, active ? fonts_.candidate_active : fonts_.candidate);
            SetTextColor(mem, active ? palette_.active_text : palette_.text);
            RECT trc = item.text_rect;
            DrawTextW(mem, item.text.c_str(), static_cast<int>(item.text.size()), &trc,
                      DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(mem, prev_txt);
        }

        BitBlt(target, 0, 0, w, h, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old_bmp);
        DeleteDC(mem);
        DeleteObject(dib);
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
            case WM_PRINTCLIENT:
                if (self && wp) self->paint(reinterpret_cast<HDC>(wp));
                return 0;
            case WM_PAINT: {
                PAINTSTRUCT ps{};
                HDC dc = BeginPaint(hwnd, &ps);
                if (self && dc) self->paint(dc);
                EndPaint(hwnd, &ps);
                return 0;
            }
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }

    HWND hwnd_ = nullptr;
    UINT dpi_ = 96;
    bool dwm_rounded_ = false;
    Fonts fonts_{};
    Palette palette_{};
    CandidateModel model_{};
    Layout layout_{};
};

}  // namespace lexora_ui
