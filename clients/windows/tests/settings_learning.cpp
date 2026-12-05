#include "../src/settings.cpp"
namespace {
int failures=0;
void check(bool ok,const char* label) { if(!ok){++failures;std::printf("FAIL %s\n",label);} }
}
int wmain(int argc,wchar_t** argv) {
    if(argc!=2)return 2;
    CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED);
    CreateDirectoryW(argv[1],nullptr); SetEnvironmentVariableW(L"LOCALAPPDATA",argv[1]);
    g_module=GetModuleHandleW(nullptr);
    Ui ui{};
    WNDCLASSW klass{}; klass.hInstance=g_module; klass.lpszClassName=L"LexoraLearningSettingsTest"; klass.lpfnWndProc=settings_proc;
    check(RegisterClassW(&klass)!=0,"test window registration");
    const HWND window=CreateWindowExW(0,klass.lpszClassName,L"",WS_OVERLAPPEDWINDOW,0,0,960,640,nullptr,nullptr,g_module,&ui);
    check(window!=nullptr,"settings window creation");
    ui.page=kLearning;
    lexora_learning::record_word(L"oldword",L"旧词");
    SendMessageW(window,WM_TIMER,1,0);
    check(ui.learning.total_commits==1 && ui.learning.entries.front().word==L"旧词","timer did not refresh learning log");
    lexora_learning::record_word(L"nodeseek",L"nodeseek");
    SendMessageW(window,WM_TIMER,1,0);
    check(ui.learning.total_commits==2 && ui.learning.entries.front().word==L"nodeseek","newest custom word did not float to top");
    lexora_learning::RecordResult own;
    lexora_learning::record_word(L"oldword",L"旧词",std::nullopt,false,&own);
    SendMessageW(window,WM_TIMER,1,0);
    check(ui.learning.total_commits==3 && ui.learning.entries.front().word==L"旧词","existing word did not move to top");
    lexora_learning::rollback_word(own.undo);
    SendMessageW(window,WM_TIMER,1,0);
    check(ui.learning.total_commits==2 && ui.learning.entries.front().word==L"nodeseek","rollback not reflected by progress and ordering");
    lexora_learning::clear_all(); DestroyWindow(window); CoUninitialize();
    std::printf("%s settings live learning log\n",failures?"FAIL":"PASS");
    return failures?1:0;
}
