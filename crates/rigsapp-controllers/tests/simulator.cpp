// Standalone integration test. The actual OS transports, driver and input
// injection implementations are deliberately absent from this executable.
#include "bridge.cpp"
#include "app/TouchKeyboard.h"
#include <ViGEm/Client.h>
#include <chrono>
#include <cstdlib>
#include <cstdio>
#include <thread>

#define CHECK(x) do { if (!(x)) { std::fprintf(stderr,"simulator:%d: %s\n",__LINE__,#x); std::exit(2); } } while (0)
using namespace std::chrono_literals;

namespace mock {
    std::atomic<int> handles{}, targets{}, emptyClaims{}, emptyWrites{}, clears{}, restores{},
        defaults{}, powerOff{}, heldKeys{}, reports{}, extras{}, buttons{}, output{}, moves{};
    std::atomic<bool> bus{true}, shared{false}, silent{false}, shortFrame{false};
    DS4_REPORT_EX ds4{};
    bool empty(const std::wstring& path) {
        return path.find(L"empty") != std::wstring::npos;
    }
    template<class Test> void wait(Test ready) {
        for (int i=0; i<500 && !ready(); ++i) std::this_thread::sleep_for(2ms);
        CHECK(ready());
    }
    void reset() {
        CHECK(handles == 0 && targets == 0 && heldKeys == 0);
        CHECK(emptyClaims == 0 && emptyWrites == 0);
        buttons = extras = clears = restores = defaults = reports = powerOff = output = moves = 0;
        shared = silent = shortFrame = false;
        bus = true;
    }
    Bridge* puck() {
        auto* b = rigs_start();
        CHECK(b);
        CHECK(rigs_path(0x1304,L"pid_1304#empty-0"));
        CHECK(rigs_path(0x1304,L"pid_1304#live"));
        CHECK(rigs_path(0x1304,L"pid_1304#empty-2"));
        CHECK(rigs_path(0x1304,L"pid_1304#empty-3"));
        return b;
    }
}

namespace InputInjection {
    bool Send(const INPUT& input, const char*) {
        if (input.type == INPUT_KEYBOARD) {
            if (input.ki.dwFlags & KEYEVENTF_KEYUP) --mock::heldKeys;
            else ++mock::heldKeys;
        } else if (input.type == INPUT_MOUSE && (input.mi.dwFlags & MOUSEEVENTF_MOVE)) ++mock::moves;
        return true;
    }
    void SetAlertCallback(AlertFn) {}
    float WheelLinesPerNotch() { return 3.f; }
    void LogEnvironment(const char*) {}
    void LogCursorNotMoving(long, POINT) {}
}
void TouchKeyboard::Toggle() { CHECK(false); }

std::vector<std::wstring> HidDevice::Enumerate(uint16_t vid, uint16_t pid, uint16_t page, uint16_t usage) {
    return rigs_paths(vid,pid,page,usage);
}
bool HidDevice::Open(const std::wstring& path) {
    CHECK(!IsOpen());
    ++mock::handles;
    m_path = path;
    m_classic = path.find(L"pid_1102") != std::wstring::npos || path.find(L"pid_1142") != std::wstring::npos;
    m_handle = this; // non-OS sentinel
    return true;
}
bool HidDevice::Adopt(HANDLE, const std::wstring&) { CHECK(false); return false; }
void HidDevice::Close() {
    if (IsOpen()) --mock::handles;
    m_handle = INVALID_HANDLE_VALUE;
}
bool HidDevice::Reopen(DWORD flags) {
    if ((flags & FILE_SHARE_WRITE)==0) {
        if (mock::empty(m_path)) ++mock::emptyClaims;
        if (mock::shared) return false;
    }
    return true;
}
bool HidDevice::SendOutputReport(const uint8_t*,size_t) {
    CHECK(!Classic());
    if (mock::empty(m_path)) ++mock::emptyWrites;
    return true;
}
bool HidDevice::WriteOutputReport(const uint8_t* data,size_t n) {
    return SendOutputReport(data,n);
}
bool HidDevice::SendFeatureReport(const uint8_t* data,size_t n) {
    CHECK(n >= 3);
    if (Classic()) CHECK(rigs::classicCommand(data,n));
    else CHECK(data[0]==1);
    if (mock::empty(m_path)) ++mock::emptyWrites;
    switch (data[1]) {
    case 0x81: ++mock::clears; break;
    case 0x85: ++mock::restores; break;
    case 0x8e: ++mock::defaults; break;
    case 0x9f: ++mock::powerOff; break;
    case 0x87: break;
    default: CHECK(false);
    }
    return true;
}
size_t HidDevice::ReadInputReport(uint8_t* data,size_t n,uint32_t) {
    if (mock::empty(m_path)) return 0;
    if (mock::silent) {
        std::this_thread::sleep_for(4ms);
        return 0;
    }
    std::this_thread::sleep_for(3ms);
    CHECK(n >= 54);
    memset(data,0,n);
    if (Classic()) {
        CHECK(n==65);
        data[1] = data[3] = 1;
        data[4] = 60;
        data[9] = static_cast<uint8_t>(mock::buttons.load());
        data[10] = static_cast<uint8_t>(mock::extras.load());
        return mock::shortFrame ? 24u : 65u;
    }
    data[0] = 0x42;
    data[2] = static_cast<uint8_t>(mock::buttons.load());
    data[4] = static_cast<uint8_t>(mock::extras.load());
    if (m_path.find(L"#second") != std::wstring::npos) {
        data[2] = 2;
        data[7] = 0x40; // left trigger at 50%
        data[11] = 0x20;
    }
    return mock::shortFrame ? 1u : 54u;
}
namespace ViGEmBusInfo {
    std::vector<Bus> Enumerate() { return std::vector<Bus>(mock::bus ? 1 : 0); }
    std::wstring Describe(const std::vector<Bus>&) { return L"simulation"; }
}
extern "C" {
PVIGEM_CLIENT vigem_alloc() { static int c; return reinterpret_cast<PVIGEM_CLIENT>(&c); }
void vigem_free(PVIGEM_CLIENT) {}
VIGEM_ERROR vigem_connect(PVIGEM_CLIENT) { return mock::bus ? VIGEM_ERROR_NONE : VIGEM_ERROR_BUS_NOT_FOUND; }
void vigem_disconnect(PVIGEM_CLIENT) {}
PVIGEM_TARGET vigem_target_x360_alloc() { static int t; return reinterpret_cast<PVIGEM_TARGET>(&t); }
PVIGEM_TARGET vigem_target_ds4_alloc() { return vigem_target_x360_alloc(); }
void vigem_target_free(PVIGEM_TARGET) {}
VIGEM_ERROR vigem_target_add(PVIGEM_CLIENT,PVIGEM_TARGET) { ++mock::targets; return VIGEM_ERROR_NONE; }
VIGEM_ERROR vigem_target_remove(PVIGEM_CLIENT,PVIGEM_TARGET) { --mock::targets; return VIGEM_ERROR_NONE; }
VIGEM_ERROR vigem_target_x360_register_notification(PVIGEM_CLIENT,PVIGEM_TARGET,PFN_VIGEM_X360_NOTIFICATION,LPVOID) {
    return VIGEM_ERROR_NONE;
}
void vigem_target_x360_unregister_notification(PVIGEM_TARGET) {}
VIGEM_ERROR vigem_target_x360_update(PVIGEM_CLIENT,PVIGEM_TARGET,XUSB_REPORT r) {
    mock::output = r.wButtons;
    ++mock::reports;
    return VIGEM_ERROR_NONE;
}
VIGEM_ERROR vigem_target_ds4_update_ex(PVIGEM_CLIENT,PVIGEM_TARGET,DS4_REPORT_EX report) {
    mock::ds4 = report;
    return VIGEM_ERROR_NONE;
}
VIGEM_ERROR vigem_target_ds4_await_output_report_timeout(PVIGEM_CLIENT,PVIGEM_TARGET,DWORD,PDS4_OUTPUT_BUFFER) {
    std::this_thread::sleep_for(2ms);
    return VIGEM_ERROR_TIMED_OUT;
}
}

void silent_and_short_frames() {
    using namespace mock;
    auto b = puck();
    silent = true;
    CHECK(rigs_sync(b,false)==1);
    silent = false;
    shortFrame = true;
    CHECK(rigs_sync(b,false)==1);
    CHECK(clears == 0 && restores == 0 && targets == 0);
    rigs_stop(b);
    reset();
}

void puck_profile_and_release() {
    using namespace mock;
    auto b = puck();
    auto& p = b->profile;
    p.mainButtons[0] = 1;
    p.back.l4 = BackButtonBinding::FromKey(VK_F9);
    b->manager.SetProfile(p);
    CHECK(rigs_sync(b,false)==0);
    wait([]{return reports >= 2;});
    CHECK(clears >= 1 && targets == 1 && handles == 4);
    buttons = 1;
    extras = 2;
    wait([]{return output == XUSB_GAMEPAD_B && heldKeys == 1;});
    int32_t rows[9]{};
    CHECK(rigs_meter(b,rows,1)==1 && rows[7]==1);
    p.back.l4 = BackButtonBinding::FromKey(VK_F10);
    b->manager.SetProfile(p);
    CHECK(heldKeys == 0);
    buttons = extras = 0;
    wait([]{return output == 0;});
    extras = 2;
    wait([]{return heldKeys == 1;});
    CHECK(rigs_sync(b,false)==0 && targets == 1);
    silent = true;
    wait([]{return heldKeys == 0;});
    extras = buttons = 0;
    const auto previous = reports.load();
    silent = false;
    wait([&]{return reports.load() > previous + 1;});
    extras = 2;
    wait([]{return heldKeys == 1;});
    // Same destruction as the Rust worker when Steam starts.
    rigs_stop(b);
    CHECK(restores == 1 && defaults == 1);
    reset();
}

void shared_access_and_sleep() {
    using namespace mock;
    auto b = puck();
    shared = true;
    CHECK(rigs_sync(b,false)==2);
    CHECK(clears==0 && targets==0);
    CHECK(rigs_sync(b,true)==0);
    CHECK(b->manager.IsGameModeShared());
    wait([]{return reports >= 1;});
    extras = 1;
    buttons = 8; // Steam + Y
    wait([]{return powerOff == 1;});
    rigs_reset_paths();
    CHECK(rigs_sync(b,true)==1);
    CHECK(targets==0 && handles==0 && output==0);
    rigs_stop(b);
    reset();
}

void missing_driver_and_desktop() {
    using namespace mock;
    auto b = puck();
    bus = false;
    CHECK(rigs_sync(b,false)==3);
    CHECK(targets==0 && restores==1 && defaults==1);
    auto& p = b->profile;
    p.platform = ControllerPlatform::Desktop;
    p.mainButtons[0] = BackButtonBinding::FromKey(VK_SPACE).Pack();
    b->manager.SetProfile(p);
    CHECK(rigs_sync(b,false)==0 && targets==0);
    std::this_thread::sleep_for(40ms);
    buttons = 1;
    wait([]{return heldKeys == 1;});
    rigs_stop(b);
    CHECK(restores == 2 && defaults == 2);
    reset();
}

void sony_and_wgi() {
    using namespace mock;
    auto* b = rigs_start();
    b->profile.platform = ControllerPlatform::PlayStation;
    b->profile.back.r4 = BackButtonBinding::FromAction(BackButtonAction::Y);
    auto* pad = rigs_other_start(b);
    CHECK(pad && targets == 1);
    int16_t axes[6]{0,0,0,0,32767,0};
    int16_t sensors[13]{505,42,18,-400,50,60,70,1024,501,47,0,0,-1};
    CHECK(rigs_other_feed(b,pad,0x8001,axes,4,sensors,60)==0);
    const auto& r = ds4.Report;
    CHECK(r.wGyroX==42 && r.wAccelZ==70 && r.wTimestamp==505);
    CHECK((r.wButtons & DS4_BUTTON_CROSS) && (r.wButtons & DS4_BUTTON_TRIANGLE));
    CHECK((r.bSpecial & DS4_SPECIAL_BUTTON_TOUCHPAD) && r.bTriggerL==255);
    CHECK(r.sCurrentTouch.bIsUpTrackingNum1==47 && r.sCurrentTouch.bIsUpTrackingNum2==0x80);
    b->profile.sonyTouch = 1;
    b->profile.sonyMotion = false;
    rigs_other_reset(pad);
    rigs_other_feed(b,pad,0,axes,0,sensors,60);
    sensors[7] += 20;
    rigs_other_feed(b,pad,0,axes,0,sensors,60);
    CHECK(moves==1 && ds4.Report.wGyroX==0 && (ds4.Report.sCurrentTouch.bIsUpTrackingNum1 & 0x80));
    rigs_other_stop(pad);
    b->profile.platform = ControllerPlatform::Xbox;
    pad = rigs_other_start(b);
    CHECK(pad && targets == 1);
    rigs_other_feed(b,pad,0,axes,4,nullptr,-1);
    CHECK(output==XUSB_GAMEPAD_Y);
    rigs_other_stop(pad);
    rigs_stop(b);
    reset();
}

void classic_layout_and_session() {
    using namespace mock;
    rigs::ClassicInput decoder;
    uint8_t raw[65]{}, state[32]{};
    CHECK(decoder.read(raw,65,state,32)==0);
    raw[1]=raw[3]=1;
    raw[4]=60;
    raw[17]=42;
    raw[18]=11;
    raw[12]=128;
    raw[13]=255;
    raw[9]=0x80;
    CHECK(decoder.read(raw,64,state,32)==0);
    CHECK(decoder.read(raw,65,state,29)==0);
    CHECK(decoder.read(raw,65,state,32)==30);
    CHECK(state[2]==1 && state[10]==42 && state[11]==11 && state[18]==0);
    CHECK(state[9]==127 && state[8]==255 && state[7]==64);
    raw[11]=0x98; // left pad sample interleaved with stick, plus right contact
    raw[17]=88;
    raw[21]=111;
    CHECK(decoder.read(raw,65,state,32)==30);
    CHECK(state[10]==42 && state[18]==88 && state[24]==111 && state[22]!=0 && state[28]!=0);
    raw[11]=0x94; // stick sample plus right click
    raw[17]=12;
    CHECK(decoder.read(raw,65,state,32)==30);
    CHECK(state[10]==12 && state[18]==88 && (state[5]&2));
    rigs::ClassicInput::rightStick(state,30);
    CHECK(state[14]==111 && (state[2]&0x20));
    raw[11]=2;
    CHECK(decoder.read(raw,65,state,32)==30);
    CHECK((state[3]&0x80) && !(state[5]&4) && state[22]==0);
    const uint8_t unexpected[] = {1,0x87,3,7,0,0};
    CHECK(!rigs::classicCommand(unexpected,sizeof(unexpected)));
    const uint8_t flash[] = {0,0x9f,0};
    CHECK(!rigs::classicCommand(flash,sizeof(flash)));
    for (auto pid : {0x1102,0x1142}) {
        auto b = rigs_start();
        if (pid==0x1142) CHECK(rigs_path(0x1142,L"pid_1142&mi_04#empty-0"));
        CHECK(rigs_path(uint16_t(pid),pid==0x1102?L"pid_1102&mi_02#active":L"pid_1142&mi_01#active"));
        shortFrame=true;
        CHECK(rigs_sync(b,false)==1);
        CHECK(clears==0 && targets==0);
        shortFrame=false;
        b->profile.back.l4=BackButtonBinding::FromKey(VK_F8);
        b->manager.SetProfile(b->profile);
        CHECK(rigs_sync(b,false)==0);
        wait([]{return reports>1;});
        buttons=0x80;
        extras=0x80;
        wait([]{return output==XUSB_GAMEPAD_A && heldKeys==1;});
        CHECK(targets==1 && clears==1);
        rigs_stop(b);
        CHECK(restores==1 && defaults==1);
        reset();
    }
}

static uint16_t simulatedHeld = 0;
bool RigsSimulatedKeyDown(uint16_t vk) { return simulatedHeld == vk; }

void overlapping_modifiers() {
    using namespace mock;
    using K = BackButtonBinding;
    const auto ctrl = K::FromKey(VK_LCONTROL);
    const auto chord = K::FromKey('C', K::ModCtrl);
    const auto other = K::FromKey('C', K::ModCtrl);
    CHECK(heldKeys == 0);
    SendPaddleInput(ctrl,true);
    CHECK(heldKeys == 1);
    SendPaddleInput(chord,true);
    SendPaddleInput(other,true);
    CHECK(heldKeys == 2);
    SendPaddleInput(ctrl,false);
    SendPaddleInput(chord,false);
    CHECK(heldKeys == 2);
    SendPaddleInput(other,false);
    CHECK(heldKeys == 0);
    // Never release a key owned by the user.
    simulatedHeld = VK_LCONTROL;
    SendPaddleInput(chord,true);
    CHECK(heldKeys == 1);
    SendPaddleInput(chord,false);
    simulatedHeld = 0;
    CHECK(heldKeys == 0);
    reset();
}

void separate_slots() {
    using namespace mock;
    auto b = rigs_start();
    CHECK(rigs_path(0x1304,L"pid_1304#live"));
    CHECK(rigs_path(0x1304,L"pid_1304#second"));
    buttons=1;
    CHECK(rigs_sync(b,false)==0);
    int32_t rows[19]{};
    rows[18]=8765;
    wait([&]{return rigs_meter(b,rows,2)==2 && rows[7]!=0 && rows[16]!=0;});
    CHECK(rows[18]==8765);
    int first=rows[7]==1 ? 0 : 9;
    int second=9-first;
    CHECK(rows[first+7]==1 && rows[first]==0 && rows[first+4]==0);
    CHECK(rows[second+7]==2 && rows[second]==0x2000 && rows[second+4]==0x4000);
    rows[9]=42;
    CHECK(rigs_meter(b,rows,1)==2 && rows[9]==42);
    rigs_stop(b);
    reset();
}

int main() {
    overlapping_modifiers();
    separate_slots();
    classic_layout_and_session();
    silent_and_short_frames();
    puck_profile_and_release();
    shared_access_and_sleep();
    missing_driver_and_desktop();
    sony_and_wgi();
}
