// C ABI for the single-thread-owned gamepad worker. Only fixed-size POD values
// cross the boundary. All resources (including virtual targets) are RAII-owned.
#include "buttons.h"
#include "edges.h"
#include "app/ControllerManager.h"
#include "app/VirtualController.h"
#include "desktop.h"
#include "sony.h"
#include "steam/SteamController.h"
#include "app/ViGEmBusInfo.h"
#include <algorithm>
#include <cstring>

namespace {
thread_local std::vector<std::pair<uint16_t, std::wstring>> paths;
using Binding = BackButtonBinding;

ControllerProfile parse(const uint32_t* words) {
    auto next = [&] { return *words++; };
    ControllerProfile p;
    const auto platform = next();
    p.platform = platform == 2 ? ControllerPlatform::Desktop :
        platform == 1 ? ControllerPlatform::PlayStation : ControllerPlatform::Xbox;
    p.rumble = next();
    for (auto& b : p.mainButtons) b = next();
    for (auto* b : {&p.back.l4, &p.back.l5, &p.back.r4, &p.back.r5, &p.back.qam})
        *b = Binding::Unpack(next());
    for (auto* pad : {&p.leftPad, &p.rightPad}) {
        pad->mode = TrackpadModeFromDword(next());
        pad->scrollDir = ScrollDirectionFromDword(next());
        pad->scrollSpeed = ClampScrollSpeed(next());
        pad->diagonals = DiagonalModeFromDword(next());
        for (auto* b : {&pad->click,&pad->touch,&pad->up,&pad->down,&pad->left,&pad->right})
            *b = Binding::Unpack(next());
    }
    for (auto* trigger : {&p.leftTrigger, &p.rightTrigger}) {
        trigger->mode = TriggerModeFromDword(next());
        trigger->press = ClampTriggerPress(next());
        trigger->release = ClampTriggerRelease(next(), trigger->press);
        trigger->haptic = TriggerHapticFromDword(next());
        trigger->full = Binding::Unpack(next());
    }
    for (auto* stick : {&p.leftStick, &p.rightStick}) {
        stick->mode = StickDeadzoneModeFromDword(next());
        stick->inner = next();
        stick->outer = next();
        ClampStickRange(stick->inner, stick->outer);
    }
    for (auto& m : p.desktopModes) m = next();
    p.desktopSpeed = next();
    for (auto& a : p.desktopActions) a = next();
    p.sonyTouch = next();
    p.sonySpeed = next();
    p.sonyClick = next();
    p.sonyMic = next();
    p.sonyMotion = next() != 0;
    return p;
}

struct Bridge {
    ControllerManager manager{[](bool,bool,bool,bool) {}};
    ControllerProfile profile;
};

struct Other {
    std::atomic<uint32_t> rumble{0};
    TriggerFullPress left, right;
    BindingEdges<15> main;
    BindingEdges<8> extra;
    SonySurface surface;
    DesktopInput desktop;
    VirtualController output;
    explicit Other(ControllerPlatform platform)
        : output(platform, [this](uint8_t l, uint8_t r) {
            rumble.store(static_cast<uint32_t>(l) | (static_cast<uint32_t>(r)<<8));
        }) {}
};
}

std::vector<std::wstring> rigs_paths(uint16_t vid, uint16_t pid, uint16_t page, uint16_t usage) {
    std::vector<std::wstring> found;
    if (vid == 0x28de && ((pid >= 0x1302 && pid <= 0x1305) || pid == 0x1102 || pid == 0x1142)
        && page == 0xff00 && usage == 1) {
        for (const auto& pair : paths) if (pair.first == pid) found.push_back(pair.second);
    }
    return found;
}

namespace {
thread_local uint32_t recorded = 0;
bool record_edge(const Binding& binding, bool down) {
    recorded = recorded * 10 + (binding.code == 'A' ? 1 : 3) + (down ? 0 : 1);
    return true;
}
}

extern "C" {
// Synthetic input only. Capture press/release order with a fake sink.
uint32_t rigs_test_edges() noexcept {
    recorded = 0;
    const std::array<uint32_t,2> map{Binding::FromKey('A',1).Pack(), Binding::FromKey('B').Pack()};
    {
        BindingEdges<2,record_edge> edges;
        edges.Update(1, map); // ignore an already held key
        edges.Update(0, map);
        edges.Update(1, map);
        edges.Update(1, map);
        edges.Update(2, map);
        edges.Reset(); // release B on profile switch
        edges.Update(2, map);
        edges.Update(0, map);
        edges.Update(1, map);
    } // release A on disconnect
    return recorded;
}
bool rigs_bus() noexcept {
    try { return !ViGEmBusInfo::Enumerate().empty(); } catch (...) { return false; }
}
Bridge* rigs_start() noexcept {
    try { paths.clear(); return new Bridge; } catch (...) { return nullptr; }
}
void rigs_stop(Bridge* b) noexcept { delete b; paths.clear(); }
void rigs_reset_paths() noexcept { paths.clear(); }
bool rigs_path(uint16_t pid, const wchar_t* path) noexcept {
    try { paths.emplace_back(pid, path); return true; } catch (...) { return false; }
}
bool rigs_configure(Bridge* b, const uint32_t* words, uint32_t size) noexcept {
    if (!b || !words || size != 76) return false;
    try {
        b->profile = parse(words);
        b->manager.SetProfile(b->profile);
        return true;
    } catch (...) { return false; }
}
int rigs_sync(Bridge* b, bool shared) noexcept {
    try {
        b->manager.OnDeviceChange();
        if (!b->manager.IsConnected()) return paths.empty() ? 1 : 2;
        return static_cast<int>(b->manager.EnableGameMode(35, shared));
    } catch (...) { return -1; }
}
uint32_t rigs_meter(Bridge* b, int32_t* out, uint32_t capacity) noexcept {
    return b->manager.ReadMeters(out, capacity);
}
Other* rigs_other_start(Bridge* b) noexcept {
    try {
        auto other = std::make_unique<Other>(b->profile.platform);
        if (!other->output.IsValid()) return nullptr;
        return other.release();
    } catch (...) { return nullptr; }
}
void rigs_other_stop(Other* obj) noexcept { delete obj; }
void rigs_other_reset(Other* obj) noexcept {
    obj->rumble.store(0);
    obj->desktop.Reset();
    obj->surface = {};
    obj->main.Reset();
    obj->extra.Reset();
    obj->left.Reset();
    obj->right.Reset();
}
// Values are signed X/Y, signed X/Y, positive LT, RT. Synthesize the upstream
// format in memory only. Sony and WGI sources never receive Valve commands.
int32_t rigs_other_feed(Bridge* b, Other* obj, uint16_t buttons, const int16_t* axes,
                        uint8_t extra, const int16_t* samples, int32_t battery) noexcept {
    try {
        uint8_t buf[30]{};
        constexpr std::array<uint32_t,15> identity{0,1,2,3,4,5,8,9,10,11,15,16,17,18,20};
        RigsSetButtons(buf,buttons,identity);
        if (extra & 1) buf[4] |= SteamController::BTN_L4;
        if (extra & 2) buf[4] |= SteamController::BTN_L5;
        if (extra & 4) buf[2] |= SteamController::BTN_R4;
        if (extra & 8) buf[3] |= SteamController::BTN_R5;
        obj->surface.update(b->profile,samples);
        memcpy(buf+6,axes+4,4);
        memcpy(buf+10,axes,8);
        PadDigital input{};
        input.leftTriggerFull=obj->left.Update(axes[4],b->profile.leftTrigger);
        input.rightTriggerFull=obj->right.Update(axes[5],b->profile.rightTrigger);
        obj->desktop.Update(b->profile,buf);
        obj->main.Update(buttons & 0x7fff, b->profile.mainButtons);
        const uint32_t down = ((buttons >> 15) & 1u) |
            (input.leftTriggerFull ? 2u : 0u) | (input.rightTriggerFull ? 4u : 0u);
        const auto& back = b->profile.back;
        obj->extra.Update(down | ((extra & 31u) << 3), { b->profile.sonyClick,
            b->profile.leftTrigger.EffectiveFull().Pack(),
            b->profile.rightTrigger.EffectiveFull().Pack(),
            back.l4.Pack(), back.l5.Pack(), back.r4.Pack(), back.r5.Pack(), b->profile.sonyMic });
        if (battery >= 0 && battery <= 100) obj->output.SetBatteryState(static_cast<uint8_t>(battery),0);
        const uint8_t sonyButtons = ((buttons >> 15) & 1u) | ((extra & 16u) >> 3);
        obj->output.Update(buf,sizeof(buf),b->profile,input,samples,sonyButtons);
        return static_cast<int32_t>(obj->rumble.load());
    } catch (...) { return -1; }
}
// Relative contact deltas only. The test never calls InputInjection.
bool rigs_test_surface(Bridge* b) noexcept {
    SonySurface surface;
    int16_t sample[13]{};
    auto p = b->profile;
    sample[9] = 28;
    if (surface.move(p, sample).mi.dwFlags) return false;
    sample[7] = 100;
    sample[8] = 23;
    const auto motion = surface.move(p, sample);
    if (motion.mi.dwFlags != MOUSEEVENTF_MOVE || motion.mi.dx != 200 || motion.mi.dy != 46) return false;
    sample[9] = 29;
    sample[7] = 89;
    if (surface.move(p, sample).mi.dwFlags) return false;
    sample[9] = -1;
    if (surface.move(p, sample).mi.dwFlags) return false;
    p.sonyTouch = 2;
    sample[9] = 30;
    if (surface.move(p, sample).mi.dwFlags) return false;
    sample[8] += 45;
    const auto wheel = surface.move(p, sample);
    return wheel.mi.dwFlags == MOUSEEVENTF_WHEEL && static_cast<LONG>(wheel.mi.mouseData) == -WHEEL_DELTA;
}
// Pure motion calculation for the test adapter. No keyboard or mouse events.
uint32_t rigs_test_motion(Bridge* b, const int16_t* axes, int32_t* pointer) noexcept {
    DesktopMotion motion;
    motion.frame(b->profile,axes,0.010);
    pointer[0] = static_cast<int32_t>(motion.x);
    pointer[1] = static_cast<int32_t>(motion.y);
    return motion.buttons;
}
// Hardware-free check of the actual native map, ABI and analog curves.
uint16_t rigs_test(Bridge* b, uint16_t buttons, int16_t* axes) noexcept {
    uint8_t buf[18]{};
    RigsSetButtons(buf, buttons, b->profile.mainButtons);
    auto l = ApplyStick(axes[0],axes[1],b->profile.leftStick);
    auto r = ApplyStick(axes[2],axes[3],b->profile.rightStick);
    axes[0]=l.x; axes[1]=l.y; axes[2]=r.x; axes[3]=r.y;
    return RigsButtons(buf);
}
}
