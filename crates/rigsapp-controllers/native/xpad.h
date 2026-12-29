#pragma once
// XInput, loaded by hand: Windows' own copy, and its function 108, which also tells the maker and
// the model of a controller (documented by SDL, not by Microsoft). Without it, no controller is
// paired and nothing here is used.
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace rigs {
constexpr int PLAYERS = 4;
// What ViGEm's virtual controllers say they are, and an old wired Xbox 360 one too.
constexpr uint32_t VIRTUAL = 0x045E028E;

struct XPad {
    WORD buttons;
    BYTE left, right;
    SHORT axes[4];
};
struct XState {
    DWORD packet;
    XPad pad;
};
struct XMotors {
    WORD low, high;
};
struct XCapabilities {
    BYTE type, subtype;
    WORD flags;
    XPad pad;
    XMotors motors;
    WORD vendor, product, version, unknown;
    DWORD reserved;
};

// For each controller of `wanted`, its place in `models` (0: nobody there), or -1. Paired when
// both sides have one of that model only, or when each side has a single controller in all.
inline std::vector<int> pair(std::vector<uint32_t> const& wanted, std::array<uint32_t, PLAYERS> const& models) {
    std::vector<int> players(wanted.size(), -1);
    // Neither Steam's virtual one, nor Sony's, which the engine reads another way.
    const auto real = [](uint32_t model) {
        return model != 0 && model != VIRTUAL && model >> 16 != 0x28DE && model >> 16 != 0x054C;
    };
    const auto count = std::count_if(models.begin(), models.end(), real);
    for (size_t i = 0; i < wanted.size(); ++i) {
        const auto twins = std::count(wanted.begin(), wanted.end(), wanted[i]);
        const auto same = std::count(models.begin(), models.end(), wanted[i]);
        for (int player = 0; player < PLAYERS; ++player) {
            const bool only = wanted.size() == 1 && count == 1 && real(models[player]);
            if (only || (twins == 1 && same == 1 && models[player] == wanted[i])) players[i] = player;
        }
    }
    return players;
}

class XInput {
    using GetState = DWORD(WINAPI*)(DWORD, XState*);
    using SetState = DWORD(WINAPI*)(DWORD, XMotors*);
    using GetModel = DWORD(WINAPI*)(DWORD, DWORD, DWORD, XCapabilities*);
    GetState state = nullptr;
    SetState shake = nullptr;
    GetModel model = nullptr;

public:
    XInput() noexcept {
        // Never freed: the engine is a small program of its own.
        const HMODULE library = LoadLibraryExW(L"xinput1_4.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!library) return;
        state = reinterpret_cast<GetState>(reinterpret_cast<void*>(GetProcAddress(library, "XInputGetState")));
        shake = reinterpret_cast<SetState>(reinterpret_cast<void*>(GetProcAddress(library, "XInputSetState")));
        model = reinterpret_cast<GetModel>(reinterpret_cast<void*>(GetProcAddress(library, MAKEINTRESOURCEA(108))));
    }
    // Who is there: maker and model, 0 for nobody or an unknown one.
    std::array<uint32_t, PLAYERS> models() const noexcept {
        std::array<uint32_t, PLAYERS> found{};
        if (!state || !shake || !model) return found;
        for (DWORD player = 0; player < PLAYERS; ++player) {
            XCapabilities said{};
            if (model(1, player, 0, &said) == ERROR_SUCCESS && said.vendor && said.product)
                found[player] = static_cast<uint32_t>(said.vendor) << 16 | said.product;
        }
        return found;
    }
    // The buttons in the engine's order.
    bool read(int player, int16_t* axes, int* buttons) const noexcept {
        XState now{};
        if (!state || state(static_cast<DWORD>(player), &now) != ERROR_SUCCESS) return false;
        for (int i = 0; i < 4; ++i) axes[i] = std::max<int16_t>(now.pad.axes[i], -32767);
        axes[4] = static_cast<int16_t>(now.pad.left * 32767 / 255);
        axes[5] = static_cast<int16_t>(now.pad.right * 32767 / 255);
        // A, B, X, Y, shoulders, up, down, left, right, menu, view, sticks.
        constexpr WORD order[] = {0x1000, 0x2000, 0x4000, 0x8000, 0x0100, 0x0200, 0x0001,
                                  0x0002, 0x0004, 0x0008, 0x0010, 0x0020, 0x0040, 0x0080};
        *buttons = 0;
        for (int i = 0; i < 14; ++i)
            if (now.pad.buttons & order[i]) *buttons |= 1 << i;
        return true;
    }
    bool vibrate(int player, uint16_t value) const noexcept {
        XMotors motors{static_cast<WORD>((value & 255) * 257), static_cast<WORD>((value >> 8) * 257)};
        return shake && shake(static_cast<DWORD>(player), &motors) == ERROR_SUCCESS;
    }
};

inline XInput const& xinput() noexcept {
    static const XInput once;
    return once;
}
}  // namespace rigs
