#pragma once
#include <array>
#include <cstdint>

// Physical order shared with Rust's gamepad::BUTTONS and WGI. Describe the
// upstream state layout once. Remap in a second buffer so swaps and chords work.
struct RigsButton { uint8_t offset, mask, action; };
inline constexpr RigsButton rigs_buttons[] = {
    {2,1,0}, {2,2,1}, {2,4,2}, {2,8,3}, {4,8,4}, {3,2,5},
    {3,32,8}, {3,4,9}, {3,16,10}, {3,8,11},
    {2,64,15}, {3,64,16}, {3,128,17}, {2,32,18}, {4,1,20},
};

inline uint16_t RigsButtons(const uint8_t* buf) {
    uint16_t bits = 0;
    for (unsigned i = 0; i < 15; ++i)
        if (buf[rigs_buttons[i].offset] & rigs_buttons[i].mask) bits |= 1u << i;
    return bits;
}

inline void RigsSetButtons(uint8_t* dst, uint16_t bits, const std::array<uint32_t,15>& map) {
    for (auto b : rigs_buttons) dst[b.offset] &= ~b.mask;
    for (unsigned i = 0; i < 15; ++i) {
        if (!(bits & (1u << i))) continue;
        for (auto b : rigs_buttons) if (b.action == map[i]) dst[b.offset] |= b.mask;
    }
}
