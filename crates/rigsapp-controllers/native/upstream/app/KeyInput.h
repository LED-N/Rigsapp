#pragma once
#include <chrono>
#include <cstdint>
#include "BackButtonConfig.h"

// Input is captured by the focused Slint editor. This layer only handles
// the virtual key and modifier flags stored by Rigsapp or imported profiles.

// Presses or releases a key. Sends a scan code rather than a virtual key, and
// flags the extended keys, because software that reads scan codes directly
// (games, in particular) sees nothing useful otherwise.
//
// Holding a key down does not repeat on its own: auto-repeat comes from the
// keyboard's own typematic behaviour, not from Windows noticing a key is held,
// and injected input has no firmware behind it. A caller that wants a held key
// to repeat has to re-send the press itself, paced by the two values below.
void SendKeyInput(uint16_t vk, bool down);

// Presses or releases the modifiers of a binding around its base key.
//
// Two things make this more than a loop over SendKeyInput.
//
// A modifier the user is physically holding must be left alone. Windows
// tracks one global state per key, so releasing Ctrl on a binding's behalf
// while the real Ctrl is still down tells every application the key came up,
// and the keyboard behaves oddly until the user taps it again.
//
// And two bindings can want the same modifier at once — paddles bound to
// Ctrl+C and Ctrl+V, pressed overlapping. Releasing the first must not drop
// the Ctrl the second is still relying on, so presses are counted and the key
// is released on the last one out.
void SendModifiers(uint8_t mods, bool down);

// A standalone Shift / Ctrl / Alt assignment and a chord on another pad
// share ownership. Call on the same serialized dispatch path as SendModifiers.
bool IsBindingModifier(uint16_t vk);
void SendBindingModifier(uint16_t vk, bool down);

// The user's Windows keyboard settings: how long a key must be held before it
// starts repeating, and the gap between repeats after that. Read fresh rather
// than cached at startup so a change in Control Panel is picked up.
std::chrono::milliseconds KeyRepeatDelay();
std::chrono::milliseconds KeyRepeatInterval();
