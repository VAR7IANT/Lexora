// Executes the real TIP commit callbacks against a deterministic TSF host.
#include "tsf_stubs.h"
#include <chrono>
HINSTANCE g_module = nullptr;
std::atomic<long> g_objects{0};
namespace {
int failures = 0;
void check(bool ok, const char* label) { if (!ok) { ++failures; std::printf("FAIL %s\n", label); } }
#define REFCOUNT ULONG STDMETHODCALLTYPE AddRef() override { return ++refs; } \
    ULONG STDMETHODCALLTYPE Release() override { auto n = --refs; if (!n) delete this; return n; } \
    ULONG refs = 1
struct Span { LONG start = 0, end = 0; };
struct Document {
    std::wstring text;
    LONG caret = 0;
    bool fail_write = false, fail_end = false;
    std::vector<std::weak_ptr<Span>> spans;
    std::shared_ptr<Span> span(LONG a, LONG b) { auto s = std::make_shared<Span>(Span{a,b}); spans.push_back(s); return s; }
    void replace(const std::shared_ptr<Span>& s, std::wstring_view value) {
        LONG a=s->start, b=s->end, delta=static_cast<LONG>(value.size())-(b-a);
        text.replace(a,b-a,value);
        for (auto& weak: spans) if (auto r=weak.lock()) {
            if (r == s) { r->end=a+static_cast<LONG>(value.size()); continue; }
            if (r->start>b || (r->start==b && b>a)) r->start+=delta;
            else if (r->start>=a) r->start=a;
            if (r->end>=b) r->end+=delta;
            else if (r->end>a) r->end=a+static_cast<LONG>(value.size());
        }
        caret=a+static_cast<LONG>(value.size());
    }
};
struct Range : StubITfRange {
    Document& d; std::shared_ptr<Span> s;
    Range(Document& doc, std::shared_ptr<Span> span):d(doc),s(std::move(span)){}
    REFCOUNT;
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid,void** p) override { *p=nullptr; if(iid!=IID_IUnknown && iid!=__uuidof(ITfRange)) return E_NOINTERFACE; *p=static_cast<ITfRange*>(this); AddRef(); return S_OK; }
    HRESULT STDMETHODCALLTYPE GetText(TfEditCookie,DWORD,WCHAR* p,ULONG cap,ULONG* n) override { *n=std::min<ULONG>(cap,s->end-s->start); std::copy_n(d.text.data()+s->start,*n,p); return S_OK; }
    HRESULT STDMETHODCALLTYPE SetText(TfEditCookie,DWORD,const WCHAR* p,LONG n) override { if(d.fail_write) return E_FAIL; d.replace(s,std::wstring_view(p,n)); return S_OK; }
    HRESULT STDMETHODCALLTYPE Collapse(TfEditCookie,TfAnchor a) override { if(a==TF_ANCHOR_START)s->end=s->start; else s->start=s->end; return S_OK; }
    HRESULT STDMETHODCALLTYPE Clone(ITfRange** p) override { *p=new Range(d,d.span(s->start,s->end)); return S_OK; }
    HRESULT STDMETHODCALLTYPE SetGravity(TfEditCookie,TfGravity,TfGravity) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE IsEmpty(TfEditCookie,BOOL* p) override { *p=s->start==s->end; return S_OK; }
    LONG pos(ITfRange* r,TfAnchor a) { auto v=static_cast<Range*>(r)->s; return a==TF_ANCHOR_START?v->start:v->end; }
    HRESULT STDMETHODCALLTYPE CompareStart(TfEditCookie,ITfRange* r,TfAnchor a,LONG* p) override { *p=s->start-pos(r,a); return S_OK; }
    HRESULT STDMETHODCALLTYPE CompareEnd(TfEditCookie,ITfRange* r,TfAnchor a,LONG* p) override { *p=s->end-pos(r,a); return S_OK; }
    HRESULT STDMETHODCALLTYPE ShiftEndToRange(TfEditCookie,ITfRange* r,TfAnchor a) override { s->end=pos(r,a); return S_OK; }
};
struct Composition : StubITfComposition {
    Document& d; std::shared_ptr<Span> s;
    Composition(Document& doc,std::shared_ptr<Span> span):d(doc),s(std::move(span)){}
    REFCOUNT;
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID,void**) override { return E_NOINTERFACE; }
    HRESULT STDMETHODCALLTYPE GetRange(ITfRange** p) override { *p=new Range(d,d.span(s->start,s->end)); return S_OK; }
    HRESULT STDMETHODCALLTYPE EndComposition(TfEditCookie) override { return d.fail_end?E_FAIL:S_OK; }
};
struct Scopes : ITfInputScope {
    InputScope label;
    explicit Scopes(InputScope value):label(value){}
    REFCOUNT;
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid,void** p) override { *p=nullptr; if(iid!=IID_IUnknown && iid!=__uuidof(ITfInputScope))return E_NOINTERFACE; *p=static_cast<ITfInputScope*>(this);AddRef();return S_OK; }
    HRESULT STDMETHODCALLTYPE GetInputScopes(InputScope** p,UINT* n) override { *n=1; *p=static_cast<InputScope*>(CoTaskMemAlloc(sizeof(InputScope))); **p=label; return S_OK; }
    HRESULT STDMETHODCALLTYPE GetPhrase(BSTR**,UINT*) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE GetRegularExpression(BSTR*) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE GetSRGS(BSTR*) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE GetXML(BSTR*) override { return E_NOTIMPL; }
};
struct Property : StubITfReadOnlyProperty {
    InputScope label;
    explicit Property(InputScope value):label(value){}
    REFCOUNT;
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID,void**) override {return E_NOINTERFACE;}
    HRESULT STDMETHODCALLTYPE GetValue(TfEditCookie,ITfRange*,VARIANT* value) override { value->vt=VT_UNKNOWN; value->punkVal=new Scopes(label);return S_OK; }
};
struct Context : StubITfContext, StubITfContextComposition, StubITfSource {
    Document d;
    std::optional<InputScope> label;
    bool scope_read_failed=false;
    REFCOUNT;
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid,void** p) override {
        *p=nullptr;
        if(iid==IID_IUnknown || iid==__uuidof(ITfContext)) *p=static_cast<ITfContext*>(this);
        else if(iid==__uuidof(ITfContextComposition)) *p=static_cast<ITfContextComposition*>(this);
        else if(iid==__uuidof(ITfSource)) *p=static_cast<ITfSource*>(this);
        else return E_NOINTERFACE;
        AddRef(); return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetSelection(TfEditCookie,ULONG,ULONG,TF_SELECTION* p,ULONG* n) override { *n=1; p->range=new Range(d,d.span(d.caret,d.caret)); p->style={TF_AE_NONE,FALSE}; return S_OK; }
    HRESULT STDMETHODCALLTYPE SetSelection(TfEditCookie,ULONG,const TF_SELECTION* p) override { d.caret=static_cast<Range*>(p->range)->s->end; return S_OK; }
    HRESULT STDMETHODCALLTYPE StartComposition(TfEditCookie,ITfRange* r,ITfCompositionSink*,ITfComposition** p) override { auto s=static_cast<Range*>(r)->s; *p=new Composition(d,d.span(s->start,s->end)); return S_OK; }
    HRESULT STDMETHODCALLTYPE RequestEditSession(TfClientId,ITfEditSession* p,DWORD,HRESULT* result) override { *result=p->DoEditSession(1); return S_OK; }
    HRESULT STDMETHODCALLTYPE GetAppProperty(REFGUID,ITfReadOnlyProperty** p) override { *p=nullptr; if(scope_read_failed)return E_FAIL; if(label){*p=new Property(*label);return S_OK;} return S_FALSE; }
    HRESULT STDMETHODCALLTYPE AdviseSink(REFIID,IUnknown*,DWORD* cookie) override { *cookie=1; return S_OK; }
    HRESULT STDMETHODCALLTYPE UnadviseSink(DWORD) override { return S_OK; }
};
struct Ranges : IEnumTfRanges {
    ComPtr<ITfRange> range; bool delivered=false;
    explicit Ranges(ITfRange* r):range(r){}
    REFCOUNT;
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID,void**) override { return E_NOINTERFACE; }
    HRESULT STDMETHODCALLTYPE Clone(IEnumTfRanges**) override { return E_NOTIMPL; }
    HRESULT STDMETHODCALLTYPE Next(ULONG,ITfRange** p,ULONG* n) override { *n=0; if(delivered)return S_FALSE; delivered=true; *p=range.Get(); (*p)->AddRef(); *n=1; return S_OK; }
    HRESULT STDMETHODCALLTYPE Reset() override { delivered=false; return S_OK; }
    HRESULT STDMETHODCALLTYPE Skip(ULONG) override { delivered=true; return S_FALSE; }
};
struct EditRecord : ITfEditRecord {
    ComPtr<ITfRange> range;
    explicit EditRecord(ITfRange* r):range(r){}
    REFCOUNT;
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID,void**) override { return E_NOINTERFACE; }
    HRESULT STDMETHODCALLTYPE GetSelectionStatus(BOOL* p) override { *p=TRUE; return S_OK; }
    HRESULT STDMETHODCALLTYPE GetTextAndPropertyUpdates(DWORD,const GUID**,ULONG,IEnumTfRanges** p) override { *p=new Ranges(range.Get()); return S_OK; }
};
std::wstring commit_text;
int steps=0, finish_count=0, seed_count=0;
int32_t event(uint64_t,uint32_t,uint32_t,lexora_state* state) { *state={static_cast<uint32_t>(LEXORA_HANDLED | (--steps>0?LEXORA_COMPOSING:LEXORA_HAS_COMMIT)),0,0}; return LEXORA_OK; }
int32_t text(uint64_t,uint32_t,uint32_t,uint8_t* p,uint32_t cap,uint32_t* n) { auto v=to_utf8(commit_text); *n=static_cast<uint32_t>(v.size()); if(!p||cap<*n)return LEXORA_BUFFER; std::copy(v.begin(),v.end(),p); return LEXORA_OK; }
void setting(const wchar_t* name,DWORD value) { check(RegSetKeyValueW(HKEY_CURRENT_USER,kSettingsKey,name,REG_DWORD,&value,sizeof(value))==ERROR_SUCCESS,"test setting"); }
struct TipTest {
    static Tip* make() {
        auto* t=new Tip; t->session_=1;
        t->api_.lexora_close=[](uint64_t)->int32_t{return 0;};
        t->api_.lexora_reset=t->api_.lexora_close;
        t->api_.lexora_clear_learning=t->api_.lexora_close;
        t->api_.lexora_replace_learning_snapshot=t->api_.lexora_close;
        t->api_.lexora_set_scope=[](uint64_t,uint32_t)->int32_t{return 0;};
        t->api_.lexora_option=[](uint64_t,uint32_t,uint32_t)->int32_t{return 0;};
        t->api_.lexora_would_handle=[](uint64_t,uint32_t,uint32_t)->int32_t{return 1;};
        t->api_.lexora_finish_commit=[](uint64_t,uint32_t accepted)->int32_t{check(!accepted,"TIP must be sole writer"); ++finish_count; return 0;};
        t->api_.lexora_record_learned_v2=[](uint64_t,const uint8_t*,uint32_t,const uint8_t*,uint32_t,uint32_t,uint64_t,uint32_t)->int32_t{++seed_count;return 0;};
        t->api_.lexora_event=event; t->api_.lexora_text=text;
        t->scope_=LEXORA_TEXT_FIELD; t->field_kind_=FieldKind::Unclassified; t->field_learning_=FieldLearning::Normal;
        return t;
    }
    static void commit(Tip* t,Context* c,Key key,const std::wstring& code,const std::wstring& word,int chunks=1,bool segmented=false,uint32_t page=0,bool fail_write=false,bool fail_end=false) {
        check(SUCCEEDED(t->replace(c,1,code)),"prepare composition");
        t->raw_code_=code; t->segment_selected_=segmented; t->segment_correction_=segmented; t->shown_page_=page;
        c->d.fail_write=fail_write; c->d.fail_end=fail_end;
        commit_text=word; steps=chunks;
        BOOL eaten=FALSE;
        check(SUCCEEDED(t->edit_key(c,1,key.kind?VK_SPACE:VK_OEM_PERIOD,key,&eaten)),"edit callback failed");
    }
    static Tip* native(const std::wstring& dir) {
        auto* t=new Tip;
        check(t->api_.load(dir), "native DLL load");
        auto path=to_utf8(dir+L"rime");
        check(t->api_.lexora_open(reinterpret_cast<const uint8_t*>(path.data()),static_cast<uint32_t>(path.size()),&t->session_)==LEXORA_OK,"native session");
        t->install_dir_=dir;
        t->load_bundled_model_if_present();
        return t;
    }
    static void type(Tip* t, Context* c, const std::wstring& code) {
        for (auto ch:code) {
            BOOL eaten=FALSE;
            check(SUCCEEDED(t->edit_key(c,1,static_cast<WPARAM>(ch),{LEXORA_LETTER,static_cast<uint32_t>(ch)},&eaten)) && eaten,"native TIP typing");
        }
    }
    static void choose(Tip* t,Context* c,const std::wstring& word) {
        bool selected=false;
        for(uint32_t page=0;page<30 && !selected;++page) {
            for(uint32_t slot=0;slot<5;++slot) if(read_text(t->api_,t->session_,LEXORA_CANDIDATE,slot)==word) {
                BOOL eaten=FALSE;
                t->edit_key(c,1,0,{LEXORA_CHOOSE,slot},&eaten);
                check(eaten!=FALSE,"native selection consumed"); selected=true; break;
            }
            if(selected || !t->api_.lexora_would_handle(t->session_,LEXORA_NEXT,0))break;
            BOOL eaten=FALSE; t->edit_key(c,1,VK_NEXT,{LEXORA_NEXT,0},&eaten);
        }
        check(selected,"native expected candidate selectable");
    }
    static std::wstring first(Tip* t) { return read_text(t->api_,t->session_,LEXORA_CANDIDATE,0); }
    static void match_scope(Tip* t, Context* c) {
        t->field_kind_=input_scope(c,1);
        t->field_learning_=read_field_learning(t->field_kind_);
        t->scope_=lexora_learning::core_scope(t->field_kind_,t->field_learning_);
    }
    static void mouse(Tip* t,Context* c) {
        t->replace(c,1,L"nihao"); t->raw_code_=L"nihao"; commit_text=L"拟好"; steps=1;
        t->candidate_action({LEXORA_CHOOSE,1});
    }
    static bool undo(Tip* t,Context* c,bool remove=true) {
        test_control_down=true;
        BOOL probe=FALSE, eaten=TRUE;
        t->OnTestKeyDown(c,'Z',0,&probe);
        t->OnKeyDown(c,'Z',0,&eaten);
        test_control_down=false;
        check(probe && !eaten,"undo probe must request real event then pass key to host");
        if (!t->undo_armed_) return false;
        auto* range=static_cast<Range*>(t->undo_range_.Get());
        if (remove) c->d.replace(range->s,L"");
        ComPtr<EditRecord> record; record.Attach(new EditRecord(range));
        t->OnEndEdit(c,1,record.Get());
        return true;
    }
    static LearnState state(Tip* t) { return t->learn_state_; }
};
void commit_case(Key key,const wchar_t* code,const wchar_t* word,const char* name,int chunks=1,bool segmented=false,uint32_t page=0) {
    using namespace lexora_learning;
    clear_all(); finish_count=0; seed_count=0;
    ComPtr<Context> c; c.Attach(new Context);
    auto* t=TipTest::make();
    TipTest::commit(t,c.Get(),key,code,word,chunks,segmented,page);
    auto summary=load_summary();
    check(summary.total_commits==1 && summary.entries.size()==1,name);
    check(TipTest::state(t)==LearnState::Confirmed,"success must acknowledge encrypted storage");
    check(finish_count==1,"one ABI acknowledgement per commit");
    t->OnSetFocus(FALSE); t->Release(); // No additional typing, focus loss and destruction.
    check(load_summary().total_commits==1,"focus/shutdown lost successful insertion");
}
void failures_and_undo() {
    using namespace lexora_learning;
    clear_all();
    ComPtr<Context> c; c.Attach(new Context);
    auto* t=TipTest::make();
    TipTest::mouse(t,c.Get());
    check(load_summary().total_commits==1,"mouse uses same durable commit path");
    check(TipTest::undo(t,c.Get()) && load_summary().total_commits==0,"confirmed host undo retracts delta");
    check(TipTest::state(t)==LearnState::Retracted,"undo status");
    t->Release();
    for (const bool end_failure : {false,true}) {
        t=TipTest::make(); c.Attach(new Context);
        TipTest::commit(t,c.Get(),{LEXORA_SPACE,0},L"nihao",L"你好",1,false,0,!end_failure,end_failure);
        check(load_summary().total_commits==0,"failed SetText/EndComposition learned");
        check(TipTest::state(t)==LearnState::HostFailed,"host failure status");
        t->Release();
    }
    t=TipTest::make(); c.Attach(new Context);
    TipTest::commit(t,c.Get(),{LEXORA_SPACE,0},L"nihao",L"你好");
    check(TipTest::undo(t,c.Get(),false) && load_summary().total_commits==1,"unconfirmed undo erased successful learning");
    t->Release();
    t=TipTest::make(); c.Attach(new Context);
    TipTest::commit(t,c.Get(),{LEXORA_SPACE,0},L"nihao",L"你好");
    record_word(L"nihao",L"你好"); // Another writer's increment must survive.
    record_word(L"shijie",L"世界");
    check(TipTest::undo(t,c.Get()),"same-host undo not armed");
    const auto after=load_summary();
    check(after.total_commits==3 && after.entries.size()==2,"undo wiped history or concurrent increments");
    t->Release();
    for (auto name : {L"LearningOff", L"Private"}) {
        clear_all(); setting(name, 1);
        t=TipTest::make(); c.Attach(new Context);
        TipTest::commit(t,c.Get(),{LEXORA_SPACE,0},L"nihao",L"你好");
        check(load_summary().total_commits==0,"learning/privacy switch bypassed");
        t->Release(); setting(name, 0);
    }
    for (auto label:{IS_TEXT,IS_CHAT,IS_SEARCH,IS_PRIVATE,IS_URL,IS_ALPHANUMERIC_HALFWIDTH,
                     IS_PASSWORD,IS_NUMERIC_PASSWORD,IS_NUMERIC_PIN,IS_ALPHANUMERIC_PIN}) {
        clear_all(); t=TipTest::make(); c.Attach(new Context); c->label=label; TipTest::match_scope(t,c.Get());
        TipTest::commit(t,c.Get(),{LEXORA_SPACE,0},L"nihao",L"你好");
        const auto wanted=is_password_scope(label)?0u:1u;
        check(load_summary().total_commits==wanted,"full-scenario TSF scope policy mismatch");
        t->OnSetFocus(FALSE); t->Release();
    }
    clear_all(); t=TipTest::make(); c.Attach(new Context); c->scope_read_failed=true; TipTest::match_scope(t,c.Get());
    TipTest::commit(t,c.Get(),{LEXORA_SPACE,0},L"nihao",L"你好");
    check(load_summary().total_commits==1,"unreadable TSF scope did not learn in full-scenario mode"); t->OnSetFocus(FALSE); t->Release();
    clear_all();
    t=TipTest::make(); c.Attach(new Context);
    TipTest::commit(t,c.Get(),{LEXORA_SPACE,0},L"nihao",L"你好",2);
    check(load_summary().total_commits==0,"temporary segment was learned");
    t->OnSetFocus(FALSE); t->Release();
}

void native_cases(const std::wstring& dir) {
    using namespace lexora_learning;
    for (const auto& item:std::vector<std::pair<std::wstring,std::wstring>>{
        {L"nizhuangsha",L"你装啥"},{L"woyes",L"我也是"},{L"weism",L"为什么"},{L"kend",L"肯定"}}) {
        clear_all();
        ComPtr<Context> c; c.Attach(new Context);
        auto* t=TipTest::native(dir);
        TipTest::type(t,c.Get(),item.first);
        const auto before=TipTest::first(t);
        if(item.second==L"你装啥") {
            TipTest::choose(t,c.Get(),L"你");
            check(load_summary().total_commits==0,"first temporary segment learned");
            TipTest::choose(t,c.Get(),L"装");
            check(load_summary().total_commits==0,"second temporary segment learned");
            TipTest::choose(t,c.Get(),L"啥");
        } else TipTest::choose(t,c.Get(),item.second);
        const auto stored=load_summary();
        check(stored.total_commits==1 && stored.entries.size()==1 && stored.entries[0].word==item.second,
              "real TIP/native commit must persist once without another key");
        t->OnSetFocus(FALSE); t->Release();
        t=TipTest::native(dir); c.Attach(new Context);
        TipTest::type(t,c.Get(),item.first);
        const auto after=TipTest::first(t);
        std::printf("native TIP %s: before=%s after reopen=%s\n",to_utf8(item.first).c_str(),to_utf8(before).c_str(),to_utf8(after).c_str());
        check(after==item.second,"real TIP/native reopen did not prefer learned word");
        t->OnSetFocus(FALSE); t->Release();
    }
    clear_all();
    auto* t=TipTest::native(dir); ComPtr<Context> c; c.Attach(new Context);
    TipTest::type(t,c.Get(),L"nodeseek");
    BOOL eaten=FALSE; t->OnKeyDown(c.Get(),VK_RETURN,0,&eaten);
    check(eaten && load_summary().total_commits==1 && load_summary().entries[0].word==L"nodeseek", "native nodeseek Enter persistence");
    t->OnSetFocus(FALSE); t->Release();
    t=TipTest::native(dir); c.Attach(new Context);
    TipTest::type(t,c.Get(),L"nodesee");
    check(TipTest::first(t)==L"nodeseek","custom English not restored after session restart");
    t->OnSetFocus(FALSE); t->Release();
}

}
int wmain(int argc,wchar_t** argv) {
    if(argc!=2 && argc!=3)return 2;
    CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED);
    g_module=GetModuleHandleW(nullptr);
    CreateDirectoryW(argv[1],nullptr); SetEnvironmentVariableW(L"LOCALAPPDATA",argv[1]);
    // Registry redirection isolates every settings read/write from the user.
    HKEY isolated=nullptr;
    std::wstring key=L"Software\\LexoraCommitTest-"+std::to_wstring(GetCurrentProcessId());
    check(RegCreateKeyExW(HKEY_CURRENT_USER,key.c_str(),0,nullptr,REG_OPTION_VOLATILE,KEY_ALL_ACCESS,nullptr,&isolated,nullptr)==ERROR_SUCCESS,"isolated registry");
    RegOverridePredefKey(HKEY_CURRENT_USER,isolated);
    HKEY settings=nullptr; RegCreateKeyExW(HKEY_CURRENT_USER,kSettingsKey,0,nullptr,REG_OPTION_VOLATILE,KEY_ALL_ACCESS,nullptr,&settings,nullptr); RegCloseKey(settings);
    // Fresh default registry (no LearningOff/Private keys) must enable full-scenario learning out of the box.
    commit_case({LEXORA_SPACE,0},L"nihao",L"你好","space persists before another key");
    commit_case({LEXORA_CHOOSE,1},L"nihao",L"拟好","number persists immediately");
    commit_case({LEXORA_SPACE,0},L"nizhuangsha",L"你装啥","page choice persists",1,false,2);
    commit_case({LEXORA_CHOOSE,0},L"woyes",L"我也是","segmented phrase counted once",1,true);
    commit_case({},L"weism",L"为什么","punctuation finishes multi-step phrase",3,true);
    commit_case({LEXORA_ENTER,0},L"nodeseek",L"nodeseek","raw Enter learns custom English");
    commit_case({},L"nodeseek",L"nodeseek","punctuation learns custom English");
    failures_and_undo();
    if(argc==3)native_cases(std::wstring(argv[2])+L"\\");
    lexora_learning::clear_all();
    RegOverridePredefKey(HKEY_CURRENT_USER,nullptr); RegCloseKey(isolated); RegDeleteTreeW(HKEY_CURRENT_USER,key.c_str());
    CoUninitialize();
    std::printf("%s TIP commit learning (%d failures)\n",failures?"FAIL":"PASS",failures);
    return failures?1:0;
}
