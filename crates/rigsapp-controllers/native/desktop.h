#pragma once
#include "edges.h"
#include "app/TrackpadConfig.h"
#include "app/InputInjection.h"
#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstring>

// Time-based pointer motion and digital axes. Both HID and WGI use the same
// units (positive Y up). No input is sent until the user selects Desktop.
struct DesktopMotion {
    double x = 0, y = 0;
    uint32_t buttons = 0;

    static double curve(double v) {
        const double magnitude = std::clamp((std::abs(v) / 32767.0 - .06) / .94, 0., 1.);
        return std::copysign(magnitude * magnitude, v);
    }
    void threshold(unsigned i, int v, int high, int low) {
        const uint32_t bit = 1u << i;
        if (v >= high) buttons |= bit;
        if (v <= low) buttons &= ~bit;
    }
    void frame(const ControllerProfile& p, const int16_t* axes, double seconds) {
        // A stall or standby must never turn into a large pointer jump.
        const double distance = std::clamp(seconds,0.,.040) * 9.0 * p.desktopSpeed;
        for (unsigned i=0; i<2; ++i) {
            const auto v = ApplyStick(axes[2*i], axes[2*i+1], i ? p.rightStick : p.leftStick);
            if (p.desktopModes[i] == 2) {
                x += curve(v.x) * distance;
                y -= curve(v.y) * distance;
            }
            if (p.desktopModes[i] == 1) {
                const int values[] = {v.y, -int(v.y), -int(v.x), v.x};
                for (unsigned d=0; d<4; ++d)
                    threshold(i*4+d,values[d],13107,8192);
            } else buttons &= ~(15u << (4*i));
            threshold(8+i,axes[4+i],9830,6553);
        }
    }
};

class DesktopInput {
    using Clock = std::chrono::steady_clock;
    Clock::time_point last{};
    DesktopMotion motion;
    BindingEdges<10> edges;
public:
    void Reset() {
        motion = {};
        edges.Reset();
        last = {};
    }

    void Update(const ControllerProfile& p, const uint8_t* buf) {
        if (p.platform != ControllerPlatform::Desktop) return;
        int16_t axes[6]{};
        memcpy(axes,buf+10,8);
        memcpy(axes+4,buf+6,4);
        const auto now = Clock::now();
        const double dt = last == Clock::time_point{} ? 0. : std::chrono::duration<double>(now-last).count();
        last = now;
        motion.frame(p,axes,dt);
        edges.Update(motion.buttons,p.desktopActions);
        const LONG dx = static_cast<LONG>(motion.x), dy = static_cast<LONG>(motion.y);
        if (!dx && !dy) return;
        motion.x -= dx;
        motion.y -= dy;
        INPUT input{};
        input.type = INPUT_MOUSE;
        input.mi.dwFlags = MOUSEEVENTF_MOVE;
        input.mi.dx = dx;
        input.mi.dy = dy;
        InputInjection::Send(input, "gamepad-stick");
    }
};
