// WinRT Gamepad normalises Xbox USB, wireless and Bluetooth layouts. A fresh
// snapshot preserves object identity across hotplug. No raw device ID leaves
// this worker. Ignore ViGEm's output IDs even if another mapper created them.
//
// Windows gives the readings of Windows.Gaming.Input to the program in front only, says its
// documentation, and this engine has no window. A controller that XInput knows too is therefore
// read and shaken through XInput, which has no such rule.
#define NOMINMAX
#include "xpad.h"
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Gaming.Input.h>
#include <winrt/Windows.Devices.Power.h>
#include <chrono>
#include <cmath>
#include <algorithm>
#include <cstdint>
#include <memory>
#include <vector>

using namespace winrt::Windows::Gaming::Input;
namespace {
struct Slot {
    Gamepad gamepad;
    uint64_t id;
    uint16_t vibration = 0;
    int battery = -1;
    uint32_t model = 0;
    // The same controller for XInput; -1: only WGI reads it.
    int player = -1;
    std::chrono::steady_clock::time_point nextBattery{};
    void refreshBattery() noexcept {
        const auto now = std::chrono::steady_clock::now();
        if (now < nextBattery) return;
        nextBattery = now + std::chrono::seconds(30);
        battery = -1;
        try {
            auto info = gamepad.try_as<IGameControllerBatteryInfo>();
            if (!info) return;
            auto report = info.TryGetBatteryReport();
            if (!report) return;
            const auto full = report.FullChargeCapacityInMilliwattHours();
            const auto left = report.RemainingCapacityInMilliwattHours();
            if (full && left && full.Value() > 0 && left.Value() >= 0)
                battery = static_cast<int>(std::min(100., 100. * left.Value() / full.Value()));
        } catch (...) {}
    }
    void motors(uint16_t value) noexcept {
        if (value==vibration) return;
        if (player>=0) {
            if (rigs::xinput().vibrate(player,value)) vibration=value;
            return;
        }
        try {
            GamepadVibration v{};
            v.LeftMotor = (value & 255) / 255.0;
            v.RightMotor = (value >> 8) / 255.0;
            gamepad.Vibration(v);
            vibration=value;
        } catch (...) {}
    }
};

struct Source {
    std::vector<Slot> slots;
    uint64_t next = 1;
    Slot* find(uint64_t id) {
        for (auto& s : slots) if (s.id == id) return &s;
        return nullptr;
    }
    ~Source() { for (auto& s : slots) s.motors(0); }
};

// Its maker's and its model's numbers; 0: not for us.
uint32_t usable(Gamepad const& pad) {
    auto raw=RawGameController::FromGameController(pad);
    if (!raw) return 0;
    auto vid=raw.HardwareVendorId(), pid=raw.HardwareProductId();
    // Steam is managed via vendor collections. Sony has its own read-only HID source.
    if (!vid || !pid || vid==0x28de || vid==0x054c || (vid==0x045e && pid==0x028e)) return 0;
    return static_cast<uint32_t>(vid)<<16 | pid;
}

// Which player each slot is for XInput. Only when there can be no mistake: a virtual controller
// read back would press its own buttons.
void pair(std::vector<Slot>& slots) {
    auto const models=rigs::xinput().models();
    std::vector<uint32_t> wanted;
    for (auto const& s : slots) wanted.push_back(s.model);
    auto const players=rigs::pair(wanted,models);
    for (size_t i=0;i<slots.size();++i) {
        if (slots[i].player==players[i]) continue;
        slots[i].motors(0);
        slots[i].player=players[i];
    }
}
}

extern "C" {
Source* rigs_wgi_start() noexcept {
    try {
        auto source = std::make_unique<Source>();
        winrt::init_apartment(winrt::apartment_type::multi_threaded);
        return source.release();
    } catch (...) { return nullptr; }
}
void rigs_wgi_stop(Source* source) noexcept {
    delete source;
    winrt::uninit_apartment();
}
int rigs_wgi_list(Source* source, uint64_t* ids, unsigned capacity) noexcept {
    try {
        std::vector<Slot> next;
        for (auto const& pad : Gamepad::Gamepads()) {
            if (next.size()>=capacity) break;
            try {
                auto const model=usable(pad);
                if (!model) continue;
                auto existing=std::find_if(source->slots.begin(),source->slots.end(),
                    [&](auto const& s){ return s.gamepad==pad; });
                next.push_back(existing==source->slots.end() ? Slot{pad,source->next++} : *existing);
                next.back().model=model;
                next.back().refreshBattery();
            } catch (...) { continue; }
        }
        next.swap(source->slots);
        for (auto& old:next) if (!source->find(old.id)) old.motors(0);
        pair(source->slots);
        unsigned n=0;
        for (auto const& s : source->slots) ids[n++]=s.id;
        return static_cast<int>(n);
    } catch (...) { return -1; }
}
int rigs_wgi_read(Source* source, uint64_t id, int16_t* axes, int* battery) noexcept {
    try {
        auto* slot=source->find(id);
        if (!slot) return -1;
        auto r=slot->gamepad.GetCurrentReading();
        *battery = slot->battery;
        auto axis=[](double x){
            return std::isfinite(x) ? static_cast<int16_t>(std::clamp(x,-1.,1.)*32767) : int16_t{0};
        };
        axes[0]=axis(r.LeftThumbstickX); axes[1]=axis(r.LeftThumbstickY);
        axes[2]=axis(r.RightThumbstickX); axes[3]=axis(r.RightThumbstickY);
        axes[4]=axis(r.LeftTrigger); axes[5]=axis(r.RightTrigger);
        using B=GamepadButtons;
        constexpr B all[] = {B::A,B::B,B::X,B::Y,B::LeftShoulder,B::RightShoulder,
            B::DPadUp,B::DPadDown,B::DPadLeft,B::DPadRight,B::Menu,B::View,
            B::LeftThumbstick,B::RightThumbstick};
        int bits=0;
        for (unsigned i=0;i<14;++i) if ((r.Buttons & all[i]) != B::None) bits |= 1<<i;
        constexpr B paddles[] = {B::Paddle1,B::Paddle2,B::Paddle3,B::Paddle4};
        for (unsigned i=0;i<4;++i) if ((r.Buttons & paddles[i]) != B::None) bits |= 1<<(16+i);
        int seen=0;
        if (slot->player>=0 && rigs::xinput().read(slot->player,axes,&seen)) bits=(bits & ~0xFFFF) | seen;
        return bits;
    } catch (...) { return -1; }
}
// The twins, the virtual one and the one alone of its kind (a bit for each that is wrong).
int rigs_test_pair() noexcept {
    constexpr uint32_t one=0x045E0B12, other=0x0E6F0001, unknown=0x045E02FF;
    using Players=std::vector<int>;
    int wrong=0;
    if (rigs::pair({one},{rigs::VIRTUAL,one,0,0})!=Players{1}) wrong|=1;
    if (rigs::pair({one},{rigs::VIRTUAL,0,0,0})!=Players{-1}) wrong|=2;
    if (rigs::pair({one,one},{one,one,0,0})!=Players{-1,-1}) wrong|=4;
    if (rigs::pair({one,other},{other,unknown,0,0})!=Players{-1,0}) wrong|=8;
    if (rigs::pair({one},{unknown,rigs::VIRTUAL,0,0})!=Players{0}) wrong|=16;
    if (rigs::pair({one},{0x28DE11FF,0,0,0})!=Players{-1}) wrong|=32;
    return wrong;
}
void rigs_wgi_vibrate(Source* source, uint64_t id, uint16_t value) noexcept {
    if (auto* s=source->find(id)) s->motors(value);
}
}
