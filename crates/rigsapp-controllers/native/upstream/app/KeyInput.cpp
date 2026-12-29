#include "KeyInput.h"
#include "InputInjection.h"
#include <Windows.h>
#include <iterator>

namespace {

// The navigation cluster shares scan codes with the numpad and is told apart
// only by the 0xE0 extended prefix — drop it and an Up arrow arrives as numpad
// 8. MapVirtualKey is documented to report that prefix under MAPVK_VK_TO_VSC_EX
// but does not actually do so for these keys, so the set is spelled out here.
bool IsExtendedKey(uint16_t vk) {
    switch (vk) {
    case VK_RCONTROL: case VK_RMENU:
    case VK_INSERT:   case VK_DELETE:
    case VK_HOME:     case VK_END:
    case VK_PRIOR:    case VK_NEXT:
    case VK_UP:       case VK_DOWN:
    case VK_LEFT:     case VK_RIGHT:
    case VK_NUMLOCK:  case VK_DIVIDE:
    case VK_SNAPSHOT:
    case VK_VOLUME_MUTE: case VK_VOLUME_UP: case VK_VOLUME_DOWN:
    case VK_MEDIA_PLAY_PAUSE: case VK_MEDIA_NEXT_TRACK:
    case VK_MEDIA_PREV_TRACK: case VK_MEDIA_STOP:
    case VK_LWIN:     case VK_RWIN:  case VK_APPS:
        return true;
    default:
        return false;
    }
}

struct ScanCode { WORD scan; bool extended; };

ScanCode ScanCodeFor(uint16_t vk) {
    // MapVirtualKey answers with the legacy SysRq scan code 0x54 for Print
    // Screen, and IsExtendedKey then prefixes it into 0xE054, which resolves to
    // no virtual key at all. The key itself sends 0xE037.
    if (vk == VK_SNAPSHOT) return { 0x37, true };

    // _EX is still the right lookup for the scan code itself: it distinguishes
    // left from right modifiers, which the plain mapping collapses.
    const UINT mapped = MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX);
    return { static_cast<WORD>(mapped & 0xFF), IsExtendedKey(vk) };
}

}  // namespace

namespace {

// The physical key each modifier flag sends. Left-hand keys throughout:
// applications test the merged state, and a left modifier is what a user
// pressing the shortcut themselves would almost always produce.
struct ModifierKey { BackButtonBinding::Modifier flag; uint16_t vk; };
constexpr ModifierKey kModifierKeys[] = {
    { BackButtonBinding::ModCtrl,  VK_LCONTROL },
    { BackButtonBinding::ModAlt,   VK_LMENU },
    { BackButtonBinding::ModShift, VK_LSHIFT },
    { BackButtonBinding::ModWin,   VK_LWIN },
};

// The same physical key may be both a standalone binding and part of a chord.
// Always separate left and right keys. A press on one side must not release
// the other. The input dispatcher serializes these operations across slots.
constexpr uint16_t directKeys[] = {VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
                                   VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN};
struct Hold { unsigned count = 0; bool ours = false; };
Hold modifierHolds[std::size(directKeys)]{};

size_t modifierIndex(uint16_t vk) {
    switch (vk) {
    case VK_CONTROL: return 0;
    case VK_MENU: return 1;
    case VK_SHIFT: return 2;
    default: break;
    }
    for (size_t i = 0; i < std::size(directKeys); ++i)
        if (directKeys[i] == vk) return i;
    return std::size(directKeys);
}
}  // namespace

#ifdef RIGSAPP_SIMULATED_KEYS
extern bool RigsSimulatedKeyDown(uint16_t vk);
#endif

bool IsBindingModifier(uint16_t vk) {
    return modifierIndex(vk) < std::size(directKeys);
}

void SendBindingModifier(uint16_t vk, bool down) {
    const auto i = modifierIndex(vk);
    if (i == std::size(directKeys)) return;
    auto& hold = modifierHolds[i];
    const uint16_t key = directKeys[i];
    if (down) {
        if (hold.count++ > 0) return;
#ifdef RIGSAPP_SIMULATED_KEYS
        hold.ours = !RigsSimulatedKeyDown(key);
#else
        hold.ours = (GetAsyncKeyState(key) & 0x8000) == 0;
#endif
        if (hold.ours) SendKeyInput(key, true);
    } else {
        if (hold.count == 0 || --hold.count > 0 || !hold.ours) return;
        hold.ours = false;
        SendKeyInput(key, false);
    }
}

void SendModifiers(uint8_t mods, bool down) {
    for (const auto& m : kModifierKeys)
        if (mods & m.flag) SendBindingModifier(m.vk, down);
}

void SendKeyInput(uint16_t vk, bool down) {
    if (vk == 0) return;

    ScanCode sc = ScanCodeFor(vk);
    if (sc.scan == 0) return;

    // Windows flags NumLock extended — which is what makes GetKeyNameText
    // label it — but the key sends a plain 0x45, and 0xE045 is nothing.
    if (vk == VK_NUMLOCK) sc.extended = false;

    INPUT input = {};
    input.type       = INPUT_KEYBOARD;
    input.ki.wVk     = 0;  // ignored, and must be zero, when sending a scan code
    input.ki.wScan   = sc.scan;
    input.ki.dwFlags = KEYEVENTF_SCANCODE;
    if (sc.extended) input.ki.dwFlags |= KEYEVENTF_EXTENDEDKEY;
    if (!down)       input.ki.dwFlags |= KEYEVENTF_KEYUP;
    InputInjection::Send(input, "key");
}

std::chrono::milliseconds KeyRepeatDelay() {
    // 0-3, meaning roughly 250ms to 1000ms in 250ms steps.
    DWORD setting = 1;
    if (!SystemParametersInfoW(SPI_GETKEYBOARDDELAY, 0, &setting, 0) || setting > 3)
        setting = 1;
    return std::chrono::milliseconds(250 * (static_cast<int>(setting) + 1));
}

std::chrono::milliseconds KeyRepeatInterval() {
    // 0-31, meaning roughly 2.5 to 30 repeats per second. Windows documents only
    // the endpoints, so interpolate the rate between them.
    DWORD setting = 31;
    if (!SystemParametersInfoW(SPI_GETKEYBOARDSPEED, 0, &setting, 0) || setting > 31)
        setting = 31;
    const double perSecond = 2.5 + (30.0 - 2.5) * (static_cast<double>(setting) / 31.0);
    return std::chrono::milliseconds(static_cast<long long>(1000.0 / perSecond + 0.5));
}
