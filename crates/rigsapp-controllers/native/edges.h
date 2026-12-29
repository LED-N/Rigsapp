#pragma once
#include "app/BackButtonConfig.h"
#include <array>
#include <cstdint>

// All HID slot readers and the WGI/Sony poller share the same OS keyboard.
// The dispatcher serializes modifier bookkeeping across those threads.
bool SendPaddleInput(const BackButtonBinding& binding, bool down);

// Do not synthesize a press for a key already held on entry to a profile.
// Always release the original key, including disconnects and Steam handoff.
// The test adapter records edges without calling any operating-system input API.
template<size_t N, auto emit = SendPaddleInput>
class BindingEdges {
    std::array<BackButtonBinding,N> held{};
    uint32_t previous = 0;
    bool initialized = false;
public:
    BindingEdges() = default;
    BindingEdges(const BindingEdges&) = delete;
    BindingEdges& operator=(const BindingEdges&) = delete;
    ~BindingEdges() { Reset(); }

    void Reset() noexcept {
        for (auto& action : held) {
            if (action != BackButtonBinding{}) emit(action, false);
            action = {};
        }
        initialized = false;
    }

    void Update(uint32_t pressed, const std::array<uint32_t,N>& bindings) {
        const auto changed = initialized ? (previous ^ pressed) : 0;
        previous = pressed;
        initialized = true;
        if (!changed) return;
        // A release precedes a new press, including Ctrl+A -> B in one frame.
        for (size_t i = 0; i < N; ++i) {
            if (!(changed & ~pressed & (1u << i))) continue;
            if (held[i] != BackButtonBinding{}) emit(held[i], false);
            held[i] = {};
        }
        for (size_t i = 0; i < N; ++i) {
            if (!(changed & pressed & (1u << i))) continue;
            auto next = BackButtonBinding::Unpack(bindings[i]);
            if (emit(next, true)) held[i] = next;
        }
    }
};
