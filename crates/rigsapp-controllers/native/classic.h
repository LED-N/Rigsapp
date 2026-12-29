#pragma once
// Original 2015 Steam Controller (wired USB and 1142 receiver only).
// Public packet layout from Valve's controller headers, SDL and Linux hid-steam.
// This adapter never treats an arbitrary 64-byte vendor report as a pad.
#include <cstddef>
#include <cstdint>
#include <cstring>

namespace rigs {
class ClassicInput {
    uint8_t stick[4]{};
    uint8_t left[4]{};

    static void trigger(uint8_t* out, uint8_t input, bool full) {
        const unsigned int level = full ? 32767u : unsigned(input) * 32767u / 255u;
        out[0] = uint8_t(level);
        out[1] = uint8_t(level >> 8);
    }

public:
    // The Windows HID API includes a leading zero for reports without an ID.
    // Normalize to the in-memory layout already used by the mapping engine.
    size_t read(const uint8_t* bytes, size_t count, uint8_t* out, size_t capacity) {
        if (count != 65 || capacity < 30 || bytes[0] != 0) return 0;
        const auto* p = bytes + 1;
        if (p[0] != 1 || p[1] != 0 || p[2] != 1 || p[3] < 20 || p[3] > 60) return 0;
        const uint8_t a = p[8], b = p[9], c = p[10];
        const bool padData = (c & 8) != 0;
        const bool alternating = (c & 128) != 0;
        const bool onLeft = padData || alternating;
        const bool onRight = (c & 16) != 0;
        const bool pressLeft = (c & 2) != 0;
        const bool pressRight = (c & 4) != 0;
        const bool stickPress = (c & 64) != 0 || (!onLeft && pressLeft);
        // The left pad and physical stick occupy the same four bytes. When
        // both are active the controller sends alternating samples.
        if (padData) {
            std::memcpy(left, p+16, 4);
            if (!alternating) std::memset(stick,0,4);
        } else {
            std::memcpy(stick, p+16, 4);
            if (!alternating) std::memset(left,0,4);
        }
        std::memset(out,0,30);
        out[0] = 0x42;
        out[1] = p[4];
        // ABXY, Menu, right grip.
        out[2] = uint8_t(((a >> 7) & 1) | ((a & 0x20) >> 4) | ((a & 0x40) >> 4)
                 | ((a & 0x10) >> 1) | (b & 0x40) | ((c & 1) << 7));
        // Right bumper, directional buttons, View and left stick click.
        out[3] = uint8_t(((a & 4) >> 1) | ((b & 8) >> 1) | ((b & 2) << 2)
                 | ((b & 4) << 2) | ((b & 1) << 5) | ((b & 0x10) << 2)
                 | (stickPress ? 128 : 0));
        // Steam, left grip, left bumper, right pad and digital end stops.
        out[4] = uint8_t(((b & 0x20) >> 5) | ((b & 0x80) >> 6) | (a & 8)
                 | (onRight ? 32 : 0) | (pressRight ? 64 : 0) | ((a & 1) << 7));
        out[5] = uint8_t((onLeft ? 2 : 0) | ((onLeft && pressLeft) ? 4 : 0) | ((a & 2) << 2));
        trigger(out+6, p[11], (a & 2) != 0);
        trigger(out+8, p[12], (a & 1) != 0);
        std::memcpy(out+10, stick, 4);
        if (onLeft) {
            std::memcpy(out+18,left,4);
            out[22] = 1;
        }
        if (onRight) {
            std::memcpy(out+24,p+20,4);
            out[28] = 1;
        }
        return 30;
    }

    // The classic controller has no physical right stick. An otherwise unused
    // right pad supplies that stick. Choosing a pad mode takes it out of this path.
    static void rightStick(uint8_t* data, size_t n) {
        if (n < 30 || !(data[4] & 0x20)) return;
        std::memcpy(data+14, data+24, 4);
        if (data[4] & 0x40) data[2] |= 0x20;
        data[4] &= uint8_t(~0x60);
    }
};

// Only the documented temporary mapping commands. The trackpad register
// values differ from 2026. Never send IMU, power, haptic or flash commands.
inline bool classicCommand(const uint8_t* report, size_t size) {
    if (!report || size < 3 || report[0] != 0) return false;
    if (report[1] == 0x81 || report[1] == 0x85 || report[1] == 0x8e) return report[2] == 0;
    constexpr uint8_t clearPads[] = {0,0x87,6,7,7,0,8,7,0};
    return size >= sizeof(clearPads) && !std::memcmp(report,clearPads,sizeof(clearPads));
}
}
