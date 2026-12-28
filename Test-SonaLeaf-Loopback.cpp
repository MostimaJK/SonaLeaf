// Independent Windows audio probe. Only self-spawned test children can be selected.
// No microphone, system loopback, volume changes or audio files.
#define NOMINMAX
#include <windows.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <audioclientactivationparams.h>
#include <endpointvolume.h>
#include <wrl.h>
#include <cmath>
#include <cstdio>
#include <string>
#include <stdexcept>
#include <algorithm>
using namespace Microsoft::WRL;
static void ok(HRESULT h, const char* where) {
    if (FAILED(h)) {
        std::fprintf(stderr, "%s: 0x%08lx\n", where, h);
        throw std::runtime_error(where);
    }
}
#define CHECK(expr) ok((expr), #expr)
static constexpr unsigned rate=44100;
static WAVEFORMATEX format={WAVE_FORMAT_IEEE_FLOAT,2,rate,rate*8,8,32,0};
static constexpr DWORD convert=AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM|AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
static ComPtr<IMMDevice> output() {
    ComPtr<IMMDeviceEnumerator> e;
    CHECK(CoCreateInstance(__uuidof(MMDeviceEnumerator),nullptr,CLSCTX_ALL,IID_PPV_ARGS(&e)));
    ComPtr<IMMDevice> device;
    CHECK(e->GetDefaultAudioEndpoint(eRender,eConsole,&device));
    return device;
}
static bool muted() {
    ComPtr<IAudioEndpointVolume> vol;
    CHECK(output()->Activate(__uuidof(IAudioEndpointVolume),CLSCTX_ALL,nullptr,&vol));
    BOOL value=FALSE;
    CHECK(vol->GetMute(&value));
    return value!=FALSE;
}
static int render(unsigned hz, bool manual=false) {
    ComPtr<IAudioClient> client;
    CHECK(output()->Activate(__uuidof(IAudioClient),CLSCTX_ALL,nullptr,&client));
    CHECK(client->Initialize(AUDCLNT_SHAREMODE_SHARED,convert,800000,0,&format,nullptr));
    ComPtr<IAudioRenderClient> writer;
    CHECK(client->GetService(IID_PPV_ARGS(&writer)));
    UINT32 capacity=0, sent=0;
    CHECK(client->GetBufferSize(&capacity));
    CHECK(client->Start());
    const auto until=GetTickCount64()+(manual?120000:3000);
    auto nextCheck=GetTickCount64();
    while(GetTickCount64()<until) {
        if(manual && GetTickCount64()>=nextCheck) {
            if(!muted()) break;
            nextCheck=GetTickCount64()+100;
        }
        UINT32 used=0;
        CHECK(client->GetCurrentPadding(&used));
        UINT32 n=capacity-used;
        if(n) {
            BYTE* data=nullptr;
            CHECK(writer->GetBuffer(n,&data));
            auto* stereo=reinterpret_cast<float*>(data);
            for(UINT32 i=0;i<n;i++,sent++)
                stereo[2*i]=stereo[2*i+1]=float(0.004*std::sin(6.283185307179586*hz*sent/rate));
            CHECK(writer->ReleaseBuffer(n,0));
        }
        Sleep(4);
    }
    UINT32 pending=0;
    CHECK(client->GetCurrentPadding(&pending));
    CHECK(client->Stop());
    std::printf("output %u Hz: submitted=%u consumed=%u\n",hz,sent,sent-pending);
    return (sent-pending)>2*rate ? 0 : 1;
}
struct Ready final : RuntimeClass<RuntimeClassFlags<ClassicCom>, IActivateAudioInterfaceCompletionHandler, FtmBase> {
    HANDLE event=CreateEventW(nullptr,TRUE,FALSE,nullptr);
    ~Ready() { if(event) CloseHandle(event); }
    HRESULT STDMETHODCALLTYPE ActivateCompleted(IActivateAudioInterfaceAsyncOperation*) override {
        SetEvent(event); return S_OK;
    }
};
struct Child {
    PROCESS_INFORMATION proc{};
    explicit Child(unsigned hz) {
        wchar_t path[32768];
        if (!GetModuleFileNameW(nullptr,path,32768)) throw std::runtime_error("self");
        auto cmd=L"\""+std::wstring(path)+L"\" "+std::to_wstring(hz);
        STARTUPINFOW start{}; start.cb=sizeof(start);
        if(!CreateProcessW(path,cmd.data(),nullptr,nullptr,FALSE,CREATE_SUSPENDED,nullptr,nullptr,&start,&proc))
            throw std::runtime_error("spawn");
    }
    bool running=false;
    void begin() {
        if(ResumeThread(proc.hThread)==DWORD(-1)) throw std::runtime_error("resume");
        running=true;
    }
    bool done() {
        DWORD code=1;
        return WaitForSingleObject(proc.hProcess,5000)==WAIT_OBJECT_0 && GetExitCodeProcess(proc.hProcess,&code) && !code;
    }
    ~Child() {
        if(!running) TerminateProcess(proc.hProcess,1);
        CloseHandle(proc.hThread); CloseHandle(proc.hProcess);
    }
};
struct Probe {
    HANDLE event=CreateEventW(nullptr,FALSE,FALSE,nullptr);
    ComPtr<IAudioClient> client;
    ComPtr<IAudioCaptureClient> reader;
    unsigned frames=0,silent=0,nonzero=0,packets=0;
    double x[2]={},y[2]={},peak=0;
    void open(const Child& child) {
        AUDIOCLIENT_ACTIVATION_PARAMS p{};
        p.ActivationType=AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK;
        p.ProcessLoopbackParams={child.proc.dwProcessId,PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE};
        PROPVARIANT v{}; v.vt=VT_BLOB; v.blob={sizeof(p),reinterpret_cast<BYTE*>(&p)};
        auto ready=Make<Ready>();
        ComPtr<IActivateAudioInterfaceAsyncOperation> op;
        CHECK(ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,__uuidof(IAudioClient),&v,ready.Get(),&op));
        if(WaitForSingleObject(ready->event,4000)!=WAIT_OBJECT_0) throw std::runtime_error("activation timeout");
        ComPtr<IUnknown> unk; HRESULT status=E_FAIL;
        CHECK(op->GetActivateResult(&status,&unk)); CHECK(status); CHECK(unk.As(&client));
        CHECK(client->Initialize(AUDCLNT_SHAREMODE_SHARED,convert|AUDCLNT_STREAMFLAGS_EVENTCALLBACK|AUDCLNT_STREAMFLAGS_LOOPBACK,0,0,&format,nullptr));
        CHECK(client->SetEventHandle(event));
        CHECK(client->GetService(IID_PPV_ARGS(&reader)));
        CHECK(client->Start());
    }
    void drain() {
        for(;;) {
            UINT32 n=0;
            CHECK(reader->GetNextPacketSize(&n));
            if(!n) break;
            BYTE* bytes=nullptr; DWORD flags=0;
            CHECK(reader->GetBuffer(&bytes,&n,&flags,nullptr,nullptr));
            packets++;
            const bool zero=flags&AUDCLNT_BUFFERFLAGS_SILENT;
            if(zero) silent+=n;
            for(unsigned i=0;i<n;i++,frames++) {
                double s=zero||!bytes?0.:reinterpret_cast<float*>(bytes)[2*i];
                if(s!=0.) nonzero++;
                peak=std::max(peak,std::abs(s));
                if(frames<rate/2) continue;
                for(int f=0;f<2;f++){
                    double a=6.283185307179586*440*(f+1)*frames/rate;
                    x[f]+=s*std::cos(a); y[f]+=s*std::sin(a);
                }
            }
            CHECK(reader->ReleaseBuffer(n));
        }
    }
    bool report(int f) {
        CHECK(client->Stop());
        double wanted=std::hypot(x[f],y[f]),other=std::hypot(x[1-f],y[1-f]);
        std::printf("pid tone %d Hz: packets=%u frames=%u flaggedSilent=%u nonzero=%u peak=%.7f wanted=%.6f unrelated=%.6f\n",
            440*(f+1),packets,frames,silent,nonzero,peak,wanted,other);
        return frames>rate && wanted>0.1 && wanted>30*other;
    }
    ~Probe(){if(event) CloseHandle(event);}
};
int wmain(int argc, wchar_t** argv) try {
    CHECK(CoInitializeEx(nullptr,COINIT_MULTITHREADED));
    if(argc==2 && !wcscmp(argv[1],L"440")) return render(440);
    if(argc==2 && !wcscmp(argv[1],L"880")) return render(880);
    // A bounded, render-only source for the GUI acceptance test. No capture.
    if(argc==2 && !wcscmp(argv[1],L"--manual-440")) return render(440,true);
    if(argc==2 && !wcscmp(argv[1],L"--manual-880")) return render(880,true);
    printf("default endpoint muted=%d\n",int(muted()));
    const bool alreadyPlaying=argc==2 && !wcscmp(argv[1],L"--playing");
    if(!alreadyPlaying && (argc!=2 || wcscmp(argv[1],L"--tones"))) return 0;
    printf("mode=%s\n",alreadyPlaying?"already-playing":"capture-first");
    Child a(440),b(880);
    Probe left,right;
    if(alreadyPlaying) { a.begin(); b.begin(); Sleep(300); }
    left.open(a); right.open(b);
    if(!alreadyPlaying) { a.begin(); b.begin(); }
    HANDLE events[]={left.event,right.event};
    auto end=GetTickCount64()+(alreadyPlaying?1800:2400);
    while(GetTickCount64()<end) {
        WaitForMultipleObjects(2,events,FALSE,30);
        left.drain(); right.drain();
    }
    const bool first=left.report(0),second=right.report(1);
    const bool ra=a.done(),rb=b.done();
    printf("default endpoint muted after=%d\n",int(muted()));
    if(!ra||!rb||left.frames<rate||right.frames<rate) return 1;
    if(!left.nonzero&&!right.nonzero) return 2;
    return first&&second ? 0 : 3;
} catch(const std::exception& e) { std::fprintf(stderr,"%s\n",e.what()); return 1; }
