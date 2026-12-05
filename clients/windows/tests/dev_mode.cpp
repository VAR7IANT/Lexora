// Developer mode: the version line in the candidate window.
// Usage: LexoraDevMode.exe <path to Lexora.iss>
#include "common.h"
#include "candidate_window.h"
#include "version.h"

#include <cstdio>
#include <fstream>
#include <initializer_list>
#include <sstream>
#include <string>
#include <set>

// candidate_window.h refers to these; the test only uses its layout.
HINSTANCE g_module = nullptr;
std::atomic<long> g_objects{0};

namespace {
int failures = 0;
void check(bool ok, const char* message) {
    if (!ok) {
        std::printf("FAIL %s\n", message);
        ++failures;
    }
}

bool contains(const std::wstring& text, const std::wstring& part) { return text.find(part) != std::wstring::npos; }

std::wstring iss_version(const wchar_t* path) {
    std::ifstream in(path, std::ios::binary);
    if (!in) return {};
    std::stringstream buf;
    buf << in.rdbuf();
    const std::string text = buf.str();
    const std::string key = "#define AlphaVersion \"";
    const auto at = text.find(key);
    if (at == std::string::npos) return {};
    const auto start = at + key.size();
    const auto end = text.find('"', start);
    if (end == std::string::npos) return {};
    return from_utf8(text.substr(start, end - start));
}

lexora_ui::CandidateModel sample(bool dev) {
    lexora_ui::CandidateModel m{};
    m.preedit = L"ni hao";
    m.candidates = {L"你好", L"拟好", L"你"};
    if (dev) m.dev_label = lexora_version::dev_label();
    return m;
}
}  // namespace

int wmain(int argc, wchar_t** argv) {
    using lexora_version::dev_label;

    // Label text.
    check(dev_label(L"1.2.3", L"") == L"开发者模式 · 1.2.3", "label without commit");
    check(dev_label(L"1.2.3", L"abc1234") == L"开发者模式 · 1.2.3 · abc1234", "label with commit");
    check(dev_label(L"1.2.3", nullptr) == L"开发者模式 · 1.2.3", "null commit not handled");
    check(contains(dev_label(), lexora_version::kVersion), "default label lacks the version");
    check(std::wstring(lexora_version::kDevModeSetting) == L"DevMode", "setting name changed");

    // The version shown must be the version the installer was built as.
    if (argc == 2) {
        const auto iss = iss_version(argv[1]);
        check(!iss.empty(), "AlphaVersion not found in Lexora.iss");
        check(iss == lexora_version::kVersion, "version.h and Lexora.iss disagree");
    }

    // Layout: the line appears only in developer mode and sits below the candidates.
    HDC dc = CreateCompatibleDC(nullptr);
    check(dc != nullptr, "no memory DC");
    if (dc) {
        for (bool vertical : {false, true}) {
            lexora_ui::CandidateWindow off_win;
            lexora_ui::CandidateWindow on_win;
            auto off_model = sample(false);
            auto on_model = sample(true);
            off_model.vertical = on_model.vertical = vertical;
            std::set<uint32_t> clicked;
            off_win.on_action = [&](uint32_t kind,uint32_t slot) { if(kind==LEXORA_CHOOSE) clicked.insert(slot); };
            const SIZE off = off_win.measure_preview(dc, off_model, 96);
            const SIZE on = on_win.measure_preview(dc, on_model, 96);
            const RECT off_rc = off_win.dev_line_rect();
            const RECT rc = on_win.dev_line_rect();
            for (LONG y=0; y<off.cy; y+=3) for(LONG x=0; x<off.cx; x+=3) off_win.click(POINT{x,y});
            check(clicked == std::set<uint32_t>{0,1,2}, "mouse hit testing lost a displayed candidate slot");
            check(off.cx > 0 && off.cy > 0, "preview measured empty");
            check(IsRectEmpty(&off_rc) != FALSE, "version line shown with developer mode off");
            check(IsRectEmpty(&rc) == FALSE, "version line missing with developer mode on");
            check(on.cy > off.cy, "developer mode did not add a line");
            check(on.cx >= off.cx, "developer mode shrank the window");
            check(rc.right <= on.cx && rc.bottom <= on.cy, "version line outside the window");
            check(rc.top >= off.cy - 8, "version line overlaps the candidates");
            auto diagnostic = on_model;
            diagnostic.dev_label += L"\nsource=Rime base=1.04 learning=0.02 correction=0.20 final=1.26";
            diagnostic.dev_label += L"\n学习：已入库";
            const SIZE details = on_win.measure_preview(dc, diagnostic, 96);
            const RECT details_rc = on_win.dev_line_rect();
            check(details.cy > on.cy, "diagnostics did not add bounded footer rows");
            check(details_rc.right <= details.cx && details_rc.bottom <= details.cy,
                  "diagnostic footer outside the candidate window");
            diagnostic.dev_label += L"\n" + std::wstring(2000, L'W');
            const SIZE bounded = on_win.measure_preview(dc, diagnostic, 96);
            check(bounded.cx <= (off.cx > 600 ? off.cx : 600), "diagnostic footer width not bounded");
        }
        DeleteDC(dc);
    }

    if (failures) return 1;
    std::printf("PASS developer mode version line\n");
    return 0;
}
