#pragma once
#include "app/TrackpadConfig.h"
#include "app/InputInjection.h"
#include <cmath>

// Relative movement from the first contact only. Never join two fingers,
// resume across a lost packet or replay a large delta after a profile change.
struct SonySurface {
    int id = -1;
    int x = 0, y = 0;
    double remainderX = 0, remainderY = 0;

    INPUT move(const ControllerProfile& profile, const int16_t* samples) {
        INPUT out{};
        out.type = INPUT_MOUSE;
        if (!samples || samples[9] < 0 || (profile.sonyTouch != 1 && profile.sonyTouch != 2)) {
            *this = {};
            return out;
        }
        const int dx = samples[7] - x, dy = samples[8] - y;
        const bool start = id != samples[9] || std::abs(dx) > 400 || std::abs(dy) > 300;
        x = samples[7]; y = samples[8]; id = samples[9];
        if (start) {
            remainderX = remainderY = 0;
            return out;
        }
        const double gain = profile.sonySpeed / 100.;
        if (profile.sonyTouch == 1) {
            remainderX += gain * dx;
            remainderY += gain * dy;
            out.mi.dx = static_cast<LONG>(remainderX);
            out.mi.dy = static_cast<LONG>(remainderY);
            remainderX -= out.mi.dx;
            remainderY -= out.mi.dy;
            if (out.mi.dx || out.mi.dy) out.mi.dwFlags = MOUSEEVENTF_MOVE;
        } else {
            remainderY -= gain * dy / 90.;
            const int ticks = static_cast<int>(remainderY);
            remainderY -= ticks;
            out.mi.mouseData = static_cast<DWORD>(ticks * WHEEL_DELTA);
            if (ticks) out.mi.dwFlags = MOUSEEVENTF_WHEEL;
        }
        return out;
    }
    void update(const ControllerProfile& p, const int16_t* samples) {
        auto event = move(p, samples);
        if (event.mi.dwFlags) InputInjection::Send(event, "playstation-touch");
    }
};
