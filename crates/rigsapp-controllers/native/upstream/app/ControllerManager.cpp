#include "buttons.h"
#include "edges.h"
#include "ControllerManager.h"
#include "desktop.h"
#include "EventLog.h"
#include "InputInjection.h"
#include "ViGEmBusInfo.h"
#include "VirtualController.h"
#include "TrackpadInput.h"
#include "KeyInput.h"
#include "TouchKeyboard.h"
#include "steam/SteamController.h"
#include <Windows.h>
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <iterator>
#include <memory>
#include <string>
#include <thread>
#include <utility>

// ---------------------------------------------------------------------------
// Slot
// ---------------------------------------------------------------------------


// Milliseconds since a steady_clock mark. steady_clock is QPC-backed on
// Windows, so this resolves well below the millisecond it reports in.
static double ElapsedMs(std::chrono::steady_clock::time_point since) {
    return std::chrono::duration<double, std::milli>(
               std::chrono::steady_clock::now() - since).count();
}

// A Win32 error as the system words it, for a log line that has to stand on its
// own: "1167" says nothing to the person reading a report, "The device is not
// connected." says what failed. Empty for a code the system has no text for.
static std::wstring Win32ErrorText(DWORD error) {
    wchar_t text[256] = {};
    const DWORD len = FormatMessageW(
        FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS, nullptr, error, 0,
        text, static_cast<DWORD>(std::size(text)), nullptr);
    std::wstring out(text, len);
    while (!out.empty() && (out.back() == L'\r' || out.back() == L'\n' || out.back() == L' '))
        out.pop_back();
    return out;
}

struct ControllerManager::Slot {
    std::wstring                       path;
    SteamController::Transport         transport = SteamController::Transport::Unknown;
    std::unique_ptr<SteamController>   sc;
    std::unique_ptr<VirtualController> vc;
    // One per physical pad — they are configured independently.
    TrackpadInput                      leftPad;
    TrackpadInput                      rightPad;
    std::thread                        readThread;
    std::atomic<uint64_t> lastState{0};
    std::atomic<uint16_t> buttons{0};
    BindingEdges<15> mainEdges;
    DesktopInput desktop;
    std::atomic<bool>                  readRunning{false};
    bool                               gameModeActive = false;
    // Game mode came up on a shared handle: another process (in practice Steam)
    // holds a write handle too, so both of us are driving this controller. Only
    // meaningful while gameModeActive — it is what the tray reports.
    bool                               sharedHandle = false;
    std::atomic<int>                   lastBatteryPercent{-1};  // -1 = never reported; read by the tray menu

    // Steam + Y powers the controller off, as it does under Steam. Set once the
    // firmware has accepted the command, so the silence and the disconnect that
    // follow are read as what the user asked for rather than as a fault. Atomic
    // because the read thread sets it and the device sync reads it.
    std::atomic<bool>                  powerOffRequested{false};
    // Read thread only. When the command went out, and whether the chord was
    // already down last frame — it fires on the press, not on every frame held.
    std::chrono::steady_clock::time_point powerOffAt{};
    bool                               powerChordDown = false;

    // What each bindable button is currently holding down, so leaving game
    // mode mid-press releases it instead of stranding the input down. Records
    // what the press actually sent rather than reading the binding again on
    // release, so rebinding mid-hold still releases cleanly.
    //
    // Indices 0-3 are the paddles (L4, L5, R4, R5); everything after them
    // belongs to the trackpads, which are ordinary bindings dispatched down
    // this same path. 4-5 are the pad clicks, 6-7 the pad touches, and 8-15
    // the four directions of each pad in turn. 16-17 are the full presses of
    // the left and right triggers when they are dual-stage. 18 is the "..."
    // button, appended so nothing above it moves.
    static constexpr size_t kBindableCount = 19;
    BackButtonBinding paddleHeld[kBindableCount];

    // What each pad's directions were last frame. Unlike every other edge
    // dispatched here these are not bits in the report — they are resolved
    // from a position, so the previous report cannot be re-read for them and
    // the answer has to be carried. Written every frame, including the first,
    // so a direction cannot be stranded down across a mode change.
    uint8_t prevLeftDirs  = DirNone;
    uint8_t prevRightDirs = DirNone;

    // Tap detection, and the previous answer for the same reason as the
    // directions above.
    //
    // The report's touch bit means "pad active", which a press sets on its way
    // down — the finger lands, force builds, and only then does the click bit
    // follow. A binding dispatched off the raw bit therefore fired on every
    // press, before the press itself, in every mode. Touch is not an
    // independent signal: a click always implies one.
    //
    // Waiting a fixed time to see whether a click follows does not rescue it.
    // Measured with TrackpadZoneProbe over 148 presses, the finger is down for
    // a median of 59 frames before the click and sometimes thousands — a
    // thumb is planted and then pressed. Any window short enough for a tap to
    // feel responsive fires before nearly every press.
    //
    // So a tap is decided on the lift instead, where it is not a guess at all:
    // a contact that ended without a click, was brief, and did not travel.
    // That is what a tap is, and all three are known by then. It reports as a
    // short pulse rather than a hold, because the event being reported is over
    // by the time it is known to have happened.
    static constexpr int kTapMaxFrames  = 50;    // ~200ms — a tap is quick
    static constexpr int kTapMaxTravel  = 3000;  // and lands in one place
    static constexpr int kTapPulseFrames = 12;   // ~48ms, long enough to register
    struct TapState {
        int     frames   = 0;      // frames the finger has been down
        bool    sawClick = false;
        int16_t startX   = 0;
        int16_t startY   = 0;
        int     travel   = 0;      // furthest it has strayed from where it landed
        int     pulse    = 0;      // frames left in the pulse a tap fires

        // Returns whether the tap binding should be held this frame.
        bool Update(bool touching, bool clicked, int16_t x, int16_t y) {
            if (!touching) {
                if (frames > 0 && !sawClick
                        && frames <= kTapMaxFrames && travel <= kTapMaxTravel)
                    pulse = kTapPulseFrames;
                frames   = 0;
                sawClick = false;
                travel   = 0;
            } else {
                if (frames == 0) { startX = x; startY = y; travel = 0; }
                if (clicked) sawClick = true;
                ++frames;
                const int dx = x - startX, dy = y - startY;
                const int d  = static_cast<int>(std::sqrt(
                    static_cast<double>(dx) * dx + static_cast<double>(dy) * dy));
                if (d > travel) travel = d;
            }
            if (pulse > 0) { --pulse; return true; }
            return false;
        }
    };
    TapState leftTap;
    TapState rightTap;
    bool prevLeftTap  = false;
    bool prevRightTap = false;

    // Is the pad being pressed? Worked out from contact area rather than taken
    // from the firmware's click bit — see kPadPressArea. The click bit is still
    // consulted, because when it does fire it is right; it just misses more
    // than half of what a thumb does.
    struct PressState {
        bool pressed = false;
        int  above   = 0;
        int  below   = 0;

        bool Update(uint16_t area, bool clickBit) {
            const bool raw = area >= kPadPressArea || clickBit;
            if (raw) { ++above; below = 0; } else { ++below; above = 0; }
            if (!pressed && above >= kPadPressFrames)      pressed = true;
            else if (pressed && below >= kPadPressFrames)  pressed = false;
            return pressed;
        }
    };
    PressState leftPress;
    PressState rightPress;
    bool prevLeftPressed  = false;
    bool prevRightPressed = false;

    // Whether each trigger is past its full-press point (#75), with the
    // hysteresis that keeps a finger resting near the point from chattering. The
    // previous answer is carried here for the same reason as the pads' — it is
    // resolved from an analog value, not a bit in the previous report — and
    // doubles as the edge both the binding and the click haptic act on.
    TriggerFullPress leftTrigger;
    TriggerFullPress rightTrigger;
    bool prevLeftTriggerFull  = false;
    bool prevRightTriggerFull = false;
    // Where each trigger is right now (raw 0..0x7FFF), published for the
    // settings window, with a separate set of controls for each slot.
    std::atomic<int> triggerRaw[2] = { 0, 0 };
    // Where each stick is as the controller reports it, before any deadzone:
    // left X, left Y, right X, right Y, each -32768..32767. For the settings
    // window's live preview, so what it shows is what the deadzone is up against.
    std::atomic<int> stickRaw[4] = { 0, 0, 0, 0 };

    // Auto-repeat for held key bindings. When the next repeat is due, and the
    // gap to use after that — both captured at press time from the user's
    // keyboard settings, so the rate cannot shift mid-hold.
    std::chrono::steady_clock::time_point paddleRepeatAt[kBindableCount]{};
    std::chrono::milliseconds             paddleRepeatGap[kBindableCount]{};

    // Haptic edge-detection state for touch (movement ticks).
    bool    hapticWasRightTouching = false;
    bool    hapticWasLeftTouching  = false;

    // Click haptic state machine — two states per trackpad.
    // WaitingForPress:   will fire the press haptic the first time the click bit
    //                    goes high; ignores any further highs until release fires.
    // WaitingForRelease: will fire the release haptic the first time the click bit
    //                    goes low; ignores any further lows until next press fires.
    // This fires exactly once per downstroke and once per upstroke regardless of
    // how many times the click bit chatters around the threshold.
    enum class ClickState { WaitingForPress, WaitingForRelease };
    ClickState hapticRightClickState = ClickState::WaitingForPress;
    ClickState hapticLeftClickState  = ClickState::WaitingForPress;

    // Previous trackpad positions and accumulated travel for distance-based haptic.
    int16_t hapticPrevRightX       = 0;
    int16_t hapticPrevRightY       = 0;
    float   hapticRightDistAccum   = 0.0f;
    int16_t hapticPrevLeftX        = 0;
    int16_t hapticPrevLeftY        = 0;
    float   hapticLeftDistAccum    = 0.0f;

    // Grace period after first touch — suppresses movement ticks while the press
    // gesture completes so it can't bleed a TICK in just before the CLICK fires.
    // Counts down from TOUCH_GRACE_FRAMES to 0; ticks only fire when it is 0.
    static constexpr int kTouchGraceFrames = 12;  // ~48ms at 250Hz
    int hapticRightTouchGrace = 0;
    int hapticLeftTouchGrace  = 0;

    // Click haptic latch. Press: the firmware click bit must hold true for a
    // couple frames (filters single-frame glitches), then the press haptic
    // fires. Release: the click bit must hold false for a few more, then the
    // release haptic fires and the latch re-arms. Both edges are the same
    // idea — believe the click bit once it has held an answer long enough to
    // not be threshold chatter.
    //
    // Release used to wait on contact area falling to an absolute idle level
    // instead, on the reasoning that the click bit chatters around the
    // firmware's force threshold and area does not. It does not chatter, but
    // it also never falls that far unless the thumb leaves the pad: measured
    // with TrackpadZoneProbe, a thumb resting between two rapid taps sits
    // around 2500, and the lowest a real tap gap reached was 1236 against a
    // threshold of 1000. So every press after the first in a burst found the
    // latch still waiting and fired no haptic at all — which is fine for a
    // pad being clicked like a mouse button, and useless for one being
    // tapped like a d-pad.
    //
    // Duration is what separates chatter from a release, and area is actively
    // misleading for it: grinding a hard press dips area to 1000-2000, which
    // is LOWER than the planted thumb between taps that has to count as a
    // release. The same probe measured a real gap holding the click bit low
    // for 18 frames, so four is a wide margin below anything deliberate.
    static constexpr int kPressConfirmFrames   = 2;  // ~8ms at 250Hz
    static constexpr int kReleaseConfirmFrames = 4;  // ~16ms at 250Hz
    int hapticRightClickTrueFrames  = 0;
    int hapticLeftClickTrueFrames   = 0;
    int hapticRightClickLowFrames   = 0;
    int hapticLeftClickLowFrames    = 0;

    // Movement-accumulator idle reset: if the finger stays still (below the
    // motion deadzone) this many frames, discard accumulated travel so a
    // primed accumulator can't discharge a spurious TICK from press wobble.
    static constexpr int kIdleResetFrames = 30;  // ~120ms at 250Hz
    int hapticRightIdleFrames = 0;
    int hapticLeftIdleFrames  = 0;

    // Post-release grace — after the release haptic fires, the finger is
    // still peeling off / settling; the centroid jumps hundreds of units per
    // frame during that window, which reads as motion but isn't swiping.
    static constexpr int kPostReleaseGraceFrames = 45;  // ~180ms at 250Hz
    int hapticRightReleaseGrace = 0;
    int hapticLeftReleaseGrace  = 0;

    Slot() = default;
    Slot(const Slot&) = delete;
    Slot& operator=(const Slot&) = delete;
};

// ---------------------------------------------------------------------------
// Rising-edge capture: returns true (and sets 'out') when any of the 16
// mappable XInput buttons transitions from not-pressed to pressed.
// Back paddles (L4/L5/R4/R5) are excluded — they are what we are remapping,
// not valid capture targets.
// ---------------------------------------------------------------------------

static bool DetectCapture(const uint8_t* cur, const uint8_t* prev,
                          BackButtonAction& out)
{
    // Controller input only ever yields a built-in action; the caller wraps the
    // result. Keyboard and mouse capture arrive through the UI, not this loop.
    using BA = BackButtonAction;

    // Helper: rising edge on a single bit in a byte.
    auto rose = [&](int byteIdx, uint8_t mask) -> bool {
        return (cur[byteIdx] & mask) && !(prev[byteIdx] & mask);
    };

    // Triggers use 16-bit analog — fire on crossing 25% (0x2000).
    auto trigRose = [&](int byteIdx) -> bool {
        int16_t c, p;
        memcpy(&c, cur  + byteIdx, 2);
        memcpy(&p, prev + byteIdx, 2);
        return c > 0x2000 && p <= 0x2000;
    };

    // Check each mappable button in priority order.
    // Byte offsets match SteamController.h for the 0x45 report.
    if (rose(2, SteamController::BTN_A))        { out = BA::A;         return true; }
    if (rose(2, SteamController::BTN_B))        { out = BA::B;         return true; }
    if (rose(2, SteamController::BTN_X))        { out = BA::X;         return true; }
    if (rose(2, SteamController::BTN_Y))        { out = BA::Y;         return true; }
    if (rose(4, SteamController::BTN_LB))       { out = BA::LB;        return true; }
    if (rose(3, SteamController::BTN_RB))       { out = BA::RB;        return true; }
    if (trigRose(6))                            { out = BA::LT;        return true; }
    if (trigRose(8))                            { out = BA::RT;        return true; }
    if (rose(3, SteamController::BTN_DPAD_UP))  { out = BA::DPadUp;    return true; }
    if (rose(3, SteamController::BTN_DPAD_DN))  { out = BA::DPadDown;  return true; }
    if (rose(3, SteamController::BTN_DPAD_LT))  { out = BA::DPadLeft;  return true; }
    if (rose(3, SteamController::BTN_DPAD_RT))  { out = BA::DPadRight; return true; }
    if (rose(2, SteamController::BTN_MENU))     { out = BA::Menu;      return true; }
    if (rose(3, SteamController::BTN_VIEW))     { out = BA::View;      return true; }
    if (rose(3, SteamController::BTN_LS))       { out = BA::L3;        return true; }
    if (rose(2, SteamController::BTN_RS))       { out = BA::R3;        return true; }

    return false;
}

// Lifecycle
// ---------------------------------------------------------------------------

ControllerManager::ControllerManager(StateChangedFn onStateChanged)
    : m_onStateChanged(std::move(onStateChanged))
{
}

ControllerManager::~ControllerManager() {
    ReleaseDevices();
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

bool ControllerManager::IsGameModeActive() const {
    return std::any_of(m_slots.begin(), m_slots.end(),
        [](const auto& s) { return s->gameModeActive; });
}

unsigned ControllerManager::ReadMeters(int32_t* out, unsigned capacity) {
    std::lock_guard frame(m_frame);
    unsigned count = 0;
    for (const auto& slot : m_slots) {
        if (!slot->gameModeActive) continue;
        if (count++ >= capacity) continue;
        for (int i = 0; i < 4; ++i) out[i] = slot->stickRaw[i].load(std::memory_order_relaxed);
        out[4] = slot->triggerRaw[0].load(std::memory_order_relaxed);
        out[5] = slot->triggerRaw[1].load(std::memory_order_relaxed);
        out[6] = slot->lastBatteryPercent.load();
        out[7] = slot->buttons.load();
        out[8] = slot->sharedHandle ? 1 : 0;
        out += 9;
    }
    return count;
}

bool ControllerManager::IsGameModeShared() const {
    return std::any_of(m_slots.begin(), m_slots.end(),
        [](const auto& s) { return s->gameModeActive && s->sharedHandle; });
}

void ControllerManager::OnDeviceChange() {
    // The puck stays present when a controller goes to sleep. Drop its
    // target and any held keys until fresh state reports appear again.
    for (auto& slot : m_slots)
        if (slot->gameModeActive && GetTickCount64() > slot->lastState.load() + 1800)
            DisableGameModeSlot(*slot);
    SyncDevices();
}

ControllerManager::GameModeOutcome ControllerManager::EnableGameMode(uint32_t stateWaitMs,
                                                                     bool allowShared) {
    // Once the absence of a bus driver is established, re-establish it the
    // cheap way. Finding out by attempting an enable costs the user's
    // controller: each attempt claims the device exclusively and toggles
    // lizard mode off and back on, and the retry that waits for a driver to
    // be installed would otherwise do that every 30 seconds for as long as
    // the machine goes without one. Enumerating touches no device at all.
    if (m_profile.platform != ControllerPlatform::Desktop && m_lastPadDriverMissing && ViGEmBusInfo::Enumerate().empty()) {
        NotifyStateChanged(true);
        return GameModeOutcome::VirtualPadUnavailable;
    }

    // Never claim a silent interface. The receiver publishes one interface
    // per slot, including unused slots. Probe only with shared reads.
    bool anyPadUnavailable = false;
    bool anyBlocked = false;
    bool anyEnabled = false;
    for (auto& slot : m_slots) {
        switch (EnableGameModeSlot(*slot, anyPadUnavailable, allowShared, stateWaitMs)) {
        case GameModeOutcome::Enabled: anyEnabled = true; break;
        case GameModeOutcome::Blocked: anyBlocked = true; break;
        case GameModeOutcome::VirtualPadUnavailable:
        case GameModeOutcome::NoActiveController: break;
        }
    }

    NotifyStateChanged(anyPadUnavailable);
    if (anyEnabled) return GameModeOutcome::Enabled;
    if (anyBlocked)        return GameModeOutcome::Blocked;
    if (anyPadUnavailable) return GameModeOutcome::VirtualPadUnavailable;
    return GameModeOutcome::NoActiveController;
}

void ControllerManager::DisableGameMode() {
    for (auto& slot : m_slots)
        DisableGameModeSlot(*slot);
    NotifyStateChanged();
}

void ControllerManager::ReleaseDevices() {
    if (!m_slots.empty())
        EventLog::Write("RELEASE: closing all device handles (intentional handoff)");
    // Disable game mode first — enables lizard mode and tears down ViGEm while
    // we still hold write access to the device.
    DisableGameMode();
    // Close all device handles. Slot destructors call SteamController::Close()
    // which closes the HID handle, allowing another process to open it.
    m_slots.clear();
    NotifyStateChanged();
}


// One pad, in the terms a bug report is written in.
//
// Scroll reports its speed as a fraction of the calibrated feel, because that
// is exactly what it is. The correction and the machine's lines-per-notch
// cancel:
//
//   wheel units  W = D x SCROLL_SENSITIVITY x correction x speed/100
//   lines        L = W / WHEEL_DELTA x linesPerNotch
//   correction     = kCalibratedWheelLines / linesPerNotch
//   so           L = D x SCROLL_SENSITIVITY x kCalibratedWheelLines x speed/100
//                    / WHEEL_DELTA
//
// linesPerNotch is gone, which is the whole point of correcting for it — the
// same swipe covers the same ground everywhere, and the speed setting alone
// says how far. This line used to also report speed x correction as a "net"
// figure, which is the multiplier on the wheel units we send and NOT what the
// scroll feels like; it read as 8% for a pad that was in fact scrolling at 25%
// of calibrated. The correction is still worth printing, since it explains why
// two machines showing the same speed send different wheel numbers, but it is
// not a second thing to multiply by.
static std::string DescribePad(const TrackpadSettings& pad) {
    switch (pad.mode) {
    case TrackpadMode::MousePointer: {
        char buf[48];
        snprintf(buf, sizeof(buf), "pointer (speed %u%%)", pad.scrollSpeed);
        return buf;
    }
    case TrackpadMode::DS4Touchpad:   return "ds4 touchpad";
    case TrackpadMode::SingleButton:   return "single button";
    case TrackpadMode::DirectionalPad:
        return std::string("dpad (")
             + (pad.diagonals == DiagonalMode::FourWay ? "4-way" : "8-way") + ")";
    case TrackpadMode::ScrollWheel: {
        const float correction =
            InputInjection::WheelCorrection(InputInjection::WheelLinesPerNotch());
        const char* dir = pad.scrollDir == ScrollDirection::Reversed ? "reversed"
                                                                    : "natural";
        char buf[160];
        // Nothing to explain on a machine left at the Windows default, where
        // the correction is 1.0 and printing it only invites the question of
        // what to multiply by.
        if (std::fabs(correction - 1.0f) < 0.005f)
            snprintf(buf, sizeof(buf), "scroll (%s, speed %u%% of calibrated)",
                     dir, pad.scrollSpeed);
        else
            snprintf(buf, sizeof(buf),
                     "scroll (%s, speed %u%% of calibrated, wheel correction x%.2f)",
                     dir, pad.scrollSpeed, static_cast<double>(correction));
        return buf;
    }
    default: return "none";
    }
}

// One trigger, in the terms a bug report is written in: where it presses, where
// it lets go, what it holds and whether it clicks. A binding is its wire id
// ("key:75", "leftMouse") because that is unambiguous and the log is read by
// people comparing it against a profile.
static std::string DescribeTrigger(const TriggerSettings& t) {
    if (!t.IsDualStage()) return "standard";
    const char* clicks = t.haptic == TriggerHaptic::Off   ? "no click"
                       : t.haptic == TriggerHaptic::Press ? "click on press"
                                                          : "click on press and release";
    char buf[160];
    snprintf(buf, sizeof(buf), "dual-stage (press %u%%, release %u%%, full=%s, %s)",
             ClampTriggerPress(t.press),
             ClampTriggerRelease(t.release, ClampTriggerPress(t.press)),
             t.full.Id().c_str(), clicks);
    return buf;
}

// One stick's deadzone, in the same terms the settings window uses. The first
// thing to check when someone says a stick feels dead or drifts.
static std::string DescribeStick(const StickSettings& s) {
    if (s.mode == StickDeadzoneMode::Default) return "default";
    char buf[64];
    snprintf(buf, sizeof(buf), "%s (inner %u%%, outer %u%%)",
             StickDeadzoneModeId(s.mode), s.inner, s.outer);
    return buf;
}

void ControllerManager::LogPadSettings() {
    std::string line = "PADS: left=" + DescribePad(m_profile.leftPad)
                     + " right="     + DescribePad(m_profile.rightPad)
                     + " | TRIGGERS: left="  + DescribeTrigger(m_profile.leftTrigger)
                     + " right="             + DescribeTrigger(m_profile.rightTrigger)
                     + " | RUMBLE: "         + std::to_string(ClampRumble(m_profile.rumble)) + "%"
                     + " | STICKS: left="    + DescribeStick(m_profile.leftStick)
                     + " right="             + DescribeStick(m_profile.rightStick);

    // The failure this exists to make visible: settings changed with game mode
    // off do nothing at all, and until now nothing said so. Two #95 sessions
    // were spent that way — one where the pad was never claimed, one where it
    // was configured after the claim.
    if (!IsGameModeActive())
        line += " — game mode is off, so these are not driving anything yet";

    if (line == m_lastPadDescription) return;
    m_lastPadDescription = line;
    // %s rather than the line as a format: it contains per-cent signs.
    EventLog::Write("%s", line.c_str());
}

void ControllerManager::ApplyPadSettings(Slot& slot) {
    slot.leftPad.SetPad(true);
    slot.rightPad.SetPad(false);
    slot.leftPad.SetMode(m_profile.leftPad.mode);
    slot.rightPad.SetMode(m_profile.rightPad.mode);
    slot.leftPad.SetScrollDirection(m_profile.leftPad.scrollDir);
    slot.rightPad.SetScrollDirection(m_profile.rightPad.scrollDir);
    slot.leftPad.SetScrollSpeed(m_profile.leftPad.scrollSpeed);
    slot.rightPad.SetScrollSpeed(m_profile.rightPad.scrollSpeed);
    slot.leftPad.SetDiagonals(m_profile.leftPad.diagonals);
    slot.rightPad.SetDiagonals(m_profile.rightPad.diagonals);
    // The virtual controller reads pad modes straight off the profile it is
    // handed every frame, so there is nothing to push to it here.
}

void ControllerManager::SetProfile(const ControllerProfile& profile) {
    if (profile == m_profile) return;
    // A platform switch needs a new virtual target. Reacquire on the next
    // policy check, never while holding the frame lock or joining a reader.
    if (profile.platform != m_profile.platform) DisableGameMode();
    std::lock_guard lock(m_frame);
    for (auto& slot : m_slots) {
        if (!slot->gameModeActive) continue;
        ReleaseHeldPaddleInputs(*slot);
        slot->leftPad.Reset();
        slot->rightPad.Reset();
    }
    m_profile = profile;
    ApplyRumbleStrength();
    for (auto& slot : m_slots) {
        if (slot->gameModeActive) ApplyPadSettings(*slot);
    }
}

void ControllerManager::ApplyRumbleStrength() {
    const uint32_t percent = ClampRumble(m_profile.rumble);
    const uint32_t before  = m_rumbleStrength.exchange(percent, std::memory_order_relaxed);
    // Muting stops whatever is already running: a game that last asked for a
    // steady rumble would otherwise keep it going until it asked for another.
    // Only on the change, since this runs on every foreground switch.
    if (percent != 0 || before == 0) return;
    for (auto& slot : m_slots)
        if (slot->gameModeActive && slot->sc && slot->sc->IsOpen())
            slot->sc->SetRumble(0, 0);
}

// Sends the key or mouse event a binding stands for. Gamepad actions reach the
// virtual pad instead and are ignored here. Returns whether anything was sent.
bool SendPaddleInput(const BackButtonBinding& binding, bool down) {
    // All pad slots, including Sony and WGI, share the injected modifier state.
    static std::mutex inputMutex;
    std::lock_guard lock(inputMutex);
    // Multiple controllers or two bindings may hold the same physical key.
    // Send only the first down and final up. Each binding still counts modifiers.
    static std::array<unsigned,261> holds{};
    auto edge = [&](unsigned index) {
        auto& n = holds.at(index);
        return down ? (n++ == 0) : (n && --n == 0);
    };
    auto sendMouse = [](DWORD flags) {
        INPUT inp{};
        inp.type       = INPUT_MOUSE;
        inp.mi.dwFlags = flags;
        InputInjection::Send(inp, "paddle-mouse");
    };

    switch (binding.kind) {
    case BackButtonBinding::Kind::Key:
        // Modifiers wrap the key: down before it so the application sees them
        // already held when the key arrives, up after it so the shortcut is
        // never briefly the unmodified key on the way out.
        if (binding.code > 254) return false;
        if (down) {
            SendModifiers(binding.mods, true);
            if (IsBindingModifier(binding.code)) SendBindingModifier(binding.code, true);
            else if (edge(binding.code)) SendKeyInput(binding.code, true);
        } else {
            if (IsBindingModifier(binding.code)) SendBindingModifier(binding.code, false);
            else if (edge(binding.code)) SendKeyInput(binding.code, false);
            SendModifiers(binding.mods, false);
        }
        return true;

    case BackButtonBinding::Kind::MouseButton: {
        INPUT inp{};
        inp.type = INPUT_MOUSE;
        switch (static_cast<BackButtonBinding::MouseButtonCode>(binding.code)) {
        case BackButtonBinding::MouseButtonCode::Middle:
            inp.mi.dwFlags = down ? MOUSEEVENTF_MIDDLEDOWN : MOUSEEVENTF_MIDDLEUP;
            break;
        // The thumb buttons share one event pair and are told apart by mouseData.
        case BackButtonBinding::MouseButtonCode::X1:
            inp.mi.dwFlags   = down ? MOUSEEVENTF_XDOWN : MOUSEEVENTF_XUP;
            inp.mi.mouseData = XBUTTON1;
            break;
        case BackButtonBinding::MouseButtonCode::X2:
            inp.mi.dwFlags   = down ? MOUSEEVENTF_XDOWN : MOUSEEVENTF_XUP;
            inp.mi.mouseData = XBUTTON2;
            break;
        default:
            return false;
        }
        if (edge(258 + binding.code)) InputInjection::Send(inp, "paddle-mouse");
        return true;
    }

    case BackButtonBinding::Kind::Action:
        if (binding.IsAction(BackButtonAction::LeftMouseButton)) {
            if (edge(256)) sendMouse(down ? MOUSEEVENTF_LEFTDOWN : MOUSEEVENTF_LEFTUP);
            return true;
        }
        if (binding.IsAction(BackButtonAction::RightMouseButton)) {
            if (edge(257)) sendMouse(down ? MOUSEEVENTF_RIGHTDOWN : MOUSEEVENTF_RIGHTUP);
            return true;
        }
        if (binding.IsAction(BackButtonAction::TouchKeyboard)) {
            // A toggle, not a held input: the press acts and the release has
            // nothing to undo. It still reports true so the caller records it
            // as held, which is what keeps the release path and
            // ReleaseHeldPaddleInputs symmetric with every other binding —
            // both land back here and do nothing. Auto-repeat cannot reach it
            // either, being restricted to Kind::Key, so leaning on the paddle
            // will not flap the keyboard.
            if (down) TouchKeyboard::Toggle();
            return true;
        }
        return false;
    }
    return false;
}

void ControllerManager::ReleaseHeldPaddleInputs(Slot& slot) {
    slot.mainEdges.Reset();
    slot.desktop.Reset();
    for (auto& held : slot.paddleHeld) {
        SendPaddleInput(held, false);
        held = BackButtonBinding{};
    }
    // The triggers' own state goes with what they were holding. Left set, a
    // trigger already past its press point when the loop restarts would carry
    // that into the first frame as if it had just been pressed.
    slot.leftTrigger.Reset();
    slot.rightTrigger.Reset();
    slot.prevLeftTriggerFull  = false;
    slot.prevRightTriggerFull = false;
}

void ControllerManager::StartButtonCapture(std::function<void(const BackButtonBinding&)> callback) {
    std::lock_guard<std::mutex> lk(m_captureMutex);
    m_captureCallback = std::move(callback);
    m_capturing = true;
}

void ControllerManager::StopButtonCapture() {
    m_capturing = false;
    std::lock_guard<std::mutex> lk(m_captureMutex);
    m_captureCallback = nullptr;
}

// ---------------------------------------------------------------------------
// Device management
// ---------------------------------------------------------------------------


void ControllerManager::SyncDevices() {
    const auto enumStart = std::chrono::steady_clock::now();
    auto livePaths = SteamController::EnumerateAll();
    m_timing.enumerateMs += ElapsedMs(enumStart);
    ++m_timing.enumerates;

    auto it = m_slots.begin();
    while (it != m_slots.end()) {
        bool alive = (*it)->sc->IsOpen() && std::any_of(livePaths.begin(), livePaths.end(),
            [&](const auto& p) { return p == (*it)->path; });
        if (!alive) {
            EventLog::Write("DISCONNECT: OS removed device (transport=%s, gameMode=%d, lastBattery=%d%%) %ls",
                            SteamController::TransportName((*it)->transport),
                            (*it)->gameModeActive ? 1 : 0,
                            (*it)->lastBatteryPercent.load(), (*it)->path.c_str());
            // Alert only when the controller was in active use; deliberate
            // unplugs while idle (and our own device cycles, which release
            // slots before cycling) stay quiet.
            // Nor when the user switched it off with Steam + Y.
            if ((*it)->gameModeActive && m_alertFn && !(*it)->powerOffRequested.load()) {
                if ((*it)->transport == SteamController::Transport::Bluetooth)
                    m_alertFn(L"Controller disconnected",
                              L"The Bluetooth connection dropped — the controller "
                              L"powered off, went to sleep, or is out of range. "
                              L"Press the Steam button to reconnect.");
                else
                    m_alertFn(L"Controller disconnected",
                              L"The USB device was removed. Check the cable or dongle — "
                              L"if this happens randomly, Windows USB power saving may be "
                              L"suspending the port.");
            }
            DisableGameModeSlot(**it);
            it = m_slots.erase(it);
        } else {
            ++it;
        }
    }

    for (auto const& path : livePaths) {
        bool already = std::any_of(m_slots.begin(), m_slots.end(),
            [&](const auto& s) { return s->path == path; });
        if (!already)
            OpenSlot(path);
    }

    NotifyStateChanged();
}

void ControllerManager::OpenSlot(const std::wstring& path) {
    auto slot = std::make_unique<Slot>();
    slot->path      = path;
    slot->transport = SteamController::TransportFromPath(path);
    slot->sc        = std::make_unique<SteamController>();
    const auto openStart = std::chrono::steady_clock::now();
    const bool opened = slot->sc->Open(path);
    m_timing.openMs += ElapsedMs(openStart);
    if (!opened) return;

    EventLog::Write("CONNECT: transport=%s %ls",
                    SteamController::TransportName(slot->transport), path.c_str());

    m_slots.push_back(std::move(slot));

    // Only EnableGameMode may claim a verified, live slot.

}

// ---------------------------------------------------------------------------
// Game mode per-slot helpers
// ---------------------------------------------------------------------------

ControllerManager::GameModeOutcome
ControllerManager::EnableGameModeSlot(Slot& slot, bool& padUnavailableOut, bool allowShared,
                                      uint32_t stateWaitMs) {
    if (slot.gameModeActive) return GameModeOutcome::Enabled;
    const auto probeStart = std::chrono::steady_clock::now();
    if (!slot.sc->WaitForStateReport(stateWaitMs))
        return GameModeOutcome::NoActiveController;
    m_timing.probeMs += ElapsedMs(probeStart);
    m_lastLivePath = slot.path;
    const auto claim = slot.sc->ClaimGameModeAccess();
    if (claim == SteamController::AccessClaim::Failed) {
        EventLog::Write("GAMEMODE: device reopen failed %ls", slot.path.c_str());
        return GameModeOutcome::Blocked;
    }
    slot.sharedHandle = (claim == SteamController::AccessClaim::Shared);
    if (claim == SteamController::AccessClaim::Shared) {
        // Respect another owner unless the user chose to keep Rigsapp active.
        // Never restart the device node or invalidate a foreign handle.
        if (!allowShared) {
            EventLog::Write("GAMEMODE: exclusive claim blocked — another process holds a "
                            "write handle %ls",
                            slot.path.c_str());
            slot.sharedHandle = false;
            return GameModeOutcome::Blocked;
        }
        EventLog::Write("GAMEMODE: exclusive claim unavailable; using shared access %ls",
                        slot.path.c_str());
    }
    // Reopening flushes queued reports. Do not act on a stale pre-sleep frame.
    if (!slot.sc->WaitForStateReport(stateWaitMs)) {
        slot.sc->ReleaseToShared();
        slot.sharedHandle = false;
        return GameModeOutcome::NoActiveController;
    }
    if (!slot.sc->DisableLizardMode()) {
        EventLog::Write("GAMEMODE: DisableLizardMode failed %ls", slot.path.c_str());
        slot.sc->EnableLizardMode();
        slot.sc->ReleaseToShared();
        return GameModeOutcome::Blocked;
    }

    slot.vc = std::make_unique<VirtualController>(
        m_profile.platform,
        [this, sc = slot.sc.get()](uint8_t largeMotor, uint8_t smallMotor) {
            const uint32_t strength = m_rumbleStrength.load(std::memory_order_relaxed);
            largeMotor = static_cast<uint8_t>(largeMotor * strength / 100);
            smallMotor = static_cast<uint8_t>(smallMotor * strength / 100);
            if (sc->IsOpen()) sc->SetRumble(largeMotor, smallMotor);
        });
    if (!slot.vc->IsValid()) {
        EventLog::Write("GAMEMODE: ViGEm virtual controller failed (stage=%s, err=0x%08X, driverMissing=%d)",
                        slot.vc->FailStage(), slot.vc->LastError(),
                        slot.vc->IsDriverMissing() ? 1 : 0);
        // The line above says a call failed; this one says what the machine
        // actually looks like. A second bus is the most likely cause of an
        // otherwise inexplicable connect failure and the hardest thing to
        // guess at from the outside, so it goes in the log every time.
        if (!slot.vc->BusReport().empty()) {
            EventLog::Write("GAMEMODE: %ls", slot.vc->BusReport().c_str());
            m_lastBusReport = slot.vc->BusReport();
        }
        m_lastPadDriverMissing = slot.vc->IsDriverMissing();
        padUnavailableOut      = true;
        slot.vc.reset();
        slot.sc->EnableLizardMode();
        // Hand the device back. Without a virtual pad this slot is going
        // nowhere, and an exclusive handle held for nothing locks Steam out
        // and makes the app itself the holder that vetoes its own device
        // cycle — which is the veto the reporter's #65 logs recorded.
        slot.sc->ReleaseToShared();
        return GameModeOutcome::VirtualPadUnavailable;
    }

    // A pad was created, so whatever was missing is not missing now — clear it
    // or the cheap pre-flight above would keep short-circuiting a machine that
    // has since had the driver installed.
    m_lastPadDriverMissing = false;

    if (m_profile.platform == ControllerPlatform::PlayStation)
        slot.sc->SetImuEnabled(true);

    EventLog::Write("GAMEMODE: enabled %ls", slot.path.c_str());
    // Takeover is the moment users report the trackpad arriving dead, and what
    // decides whether injection can land is whatever window happens to be in
    // front right then — so record it here rather than reconstructing it later.
    //
    // Unconditional. It used to fire only when a pad was already claimed for
    // the desktop, which quietly withheld it from the two reports most likely
    // to need it: a pad configured after enabling, and a trackpad that does
    // nothing because no pad is claimed at all. The second is worth a line
    // saying so, not silence.

    slot.gameModeActive = true;
    slot.leftPad.Reset();
    slot.rightPad.Reset();
    ReleaseHeldPaddleInputs(slot);
    ApplyPadSettings(slot);
    // After gameModeActive, so the line does not claim the pads are inert.
    LogPadSettings();
    StartReadLoop(slot);
    return GameModeOutcome::Enabled;
}

void ControllerManager::DisableGameModeSlot(Slot& slot) {
    if (!slot.gameModeActive) return;
    // Forget what was last logged, so the next enable states the pad setup
    // again rather than deduplicating against a previous session's line. Each
    // enable in the log should be readable without scrolling back past it.
    m_lastPadDescription.clear();
    EventLog::Write("GAMEMODE: disabled %ls", slot.path.c_str());
    StopReadLoop(slot);
    if (slot.sc->IsOpen())
        slot.sc->SetRumble(0, 0);
    slot.leftPad.Reset();
    slot.rightPad.Reset();
    ReleaseHeldPaddleInputs(slot);
    // Nothing is reading the triggers any more, and a meter left at its last
    // value would show a pull that ended with the read loop.
    slot.triggerRaw[0].store(0, std::memory_order_relaxed);
    slot.triggerRaw[1].store(0, std::memory_order_relaxed);
    for (auto& s : slot.stickRaw) s.store(0, std::memory_order_relaxed);
    slot.vc.reset();
    slot.sc->EnableLizardMode();
    // Reopen shared so Steam can obtain write access — game mode is no longer active.
    slot.sc->ReleaseToShared();
    slot.gameModeActive = false;
    slot.sharedHandle   = false;
}

// ---------------------------------------------------------------------------
// Read loop
// ---------------------------------------------------------------------------

void ControllerManager::StartReadLoop(Slot& slot) {
    slot.lastState = GetTickCount64();
    slot.buttons = 0;
    slot.readRunning = true;
    slot.readThread  = std::thread(&ControllerManager::ReadLoop, this, &slot);
}

void ControllerManager::StopReadLoop(Slot& slot) {
    slot.readRunning = false;
    if (slot.readThread.joinable())
        slot.readThread.join();
}

// Whether the input a controller reports is still live. A failing keepalive
// with reports still arriving is two very different things: a pad whose frames
// keep changing is working and merely deaf to commands, while one repeating the
// same frame has stopped sampling — which, from the game's side, is a stick
// stuck wherever it was last. The arrival rate cannot tell them apart (a frozen
// stream arrives just as fast), so this compares what the reports say.
//
// Only buf[2..29] is compared: buttons, triggers, sticks and trackpads. Byte 1
// is tracked separately because nothing documents it, and a counter there would
// make every frame look new. The IMU fields beyond are off and would be noise.
class ReportFreezeProbe {
public:
    // Every state report, in order. `failing` says the keepalive is failing now.
    void Observe(const uint8_t* r, size_t n, bool failing) {
        if (n < kEnd) return;
        const bool changed      = m_have && std::memcmp(m_input, r + kFirst, kEnd - kFirst) != 0;
        const bool byte1Changed = m_have && m_byte1 != r[1];
        std::memcpy(m_input, r + kFirst, kEnd - kFirst);
        m_byte1 = r[1];
        std::memcpy(m_last, r, kEnd);
        m_have = true;

        if (failing) {
            ++m_reports;
            if (changed)      ++m_changed;
            if (byte1Changed) ++m_byte1Changed;
            return;
        }
        // Healthy: keep the last full second, so the one before a failure is known.
        const auto now = std::chrono::steady_clock::now();
        if (now - m_windowStart >= std::chrono::seconds(1)) {
            m_priorReports   = m_windowReports;
            m_priorChanged   = m_windowChanged;
            m_windowReports  = 0;
            m_windowChanged  = 0;
            m_windowStart    = now;
        }
        ++m_windowReports;
        if (changed) ++m_windowChanged;
    }

    // The first failed keepalive: count from here.
    void BeginFailure() { m_reports = m_changed = m_byte1Changed = 0; }

    // What normal looks like, for comparison with what follows.
    std::string Before() const {
        char text[96];
        snprintf(text, sizeof(text), "in the last full second before it, %u of %u state "
                 "report(s) carried changed input", m_priorChanged, m_priorReports);
        return text;
    }

    // What the reports have said since, ending in the last frame in hex.
    std::string Since() const {
        char text[256];
        int len = snprintf(text, sizeof(text), "%u of %u state report(s) carried changed input "
                           "(byte 1 changed %u times); last frame:",
                           m_changed, m_reports, m_byte1Changed);
        for (size_t i = 0; i < kEnd && len > 0 && len + 3 < static_cast<int>(sizeof(text)); ++i)
            len += snprintf(text + len, sizeof(text) - len, " %02X", m_last[i]);
        return text;
    }

private:
    static constexpr size_t kFirst = 2;
    static constexpr size_t kEnd   = 30;

    uint8_t  m_input[kEnd - kFirst] = {};
    uint8_t  m_last[kEnd]           = {};
    uint8_t  m_byte1                = 0;
    bool     m_have                 = false;
    uint32_t m_reports = 0, m_changed = 0, m_byte1Changed = 0;
    uint32_t m_windowReports = 0, m_windowChanged = 0;
    uint32_t m_priorReports  = 0, m_priorChanged  = 0;
    std::chrono::steady_clock::time_point m_windowStart = std::chrono::steady_clock::now();
};

void ControllerManager::ReadLoop(Slot* slot) {
    uint8_t buf[64];
    uint8_t prevBuf[64] = {};
    bool    hasPrev     = false;
    bool    loggedShape = false;
    auto    lastKeepalive    = std::chrono::steady_clock::now();
    auto    lastReport       = std::chrono::steady_clock::now();
    bool    stalled          = false;
    bool    keepaliveFailing = false;

    // What a failing keepalive looks like from the read side. Two reports of a
    // controller that "stops working" differ on exactly this: one logged a stall
    // four seconds after the first failed write, the other never did — so reports
    // kept arriving, and the stall check cannot tell a controller that is
    // streaming but deaf to commands from a healthy one. Counting what arrives
    // after the first failure, by kind, is what tells the two apart.
    int      keepaliveFailures = 0;
    uint32_t stateSinceFail    = 0;
    uint32_t otherSinceFail    = 0;
    auto     lastStateReport   = std::chrono::steady_clock::now();
    uint32_t abandonedReads    = slot->sc->AbandonedReads();
    ReportFreezeProbe freeze;

    // No reports for this long while the device is still enumerated means the
    // controller died silently: battery empty, auto-sleep, or wireless drop.
    static constexpr auto kStallThreshold = std::chrono::seconds(4);

    while (slot->readRunning) {
        // Keepalive — the firmware silently reverts to lizard mode (and its
        // autonomous click haptics, which double up with ours as a crunchy
        // burst) after a period without host feature reports. Re-assert the
        // lizard-off state every couple of seconds. Must run before the
        // read-timeout continue below, or an idle controller would starve it.
        const auto nowKa = std::chrono::steady_clock::now();
        if (nowKa - lastKeepalive >= std::chrono::seconds(2)) {
            lastKeepalive = nowKa;
            DWORD writeError = ERROR_SUCCESS;
            const bool ok = slot->sc->SendKeepalive(&writeError);
            if (!ok) {
                ++keepaliveFailures;
                if (!keepaliveFailing) {
                    keepaliveFailing = true;
                    stateSinceFail   = 0;
                    otherSinceFail   = 0;
                    freeze.BeginFailure();
                    EventLog::Write("KEEPALIVE: send failed (device write error %lu: %ls)",
                                    writeError, Win32ErrorText(writeError).c_str());
                    EventLog::Write("KEEPALIVE: for comparison, %s", freeze.Before().c_str());
                } else if (keepaliveFailures == 3 || keepaliveFailures == 15
                           || keepaliveFailures == 60) {
                    // Six seconds in, thirty, then two minutes: long enough to be
                    // the same failure rather than a blip, and early enough to
                    // have been written before anyone gets as far as opening the
                    // log.
                    EventLog::Write("KEEPALIVE: still failing after %d tries (write error %lu: %ls; "
                                    "read error %lu) — since the first failure %u state "
                                    "report(s) and %u other report(s) arrived, the last state "
                                    "report %.1fs ago",
                                    keepaliveFailures, writeError,
                                    Win32ErrorText(writeError).c_str(),
                                    slot->sc->LastReadError(), stateSinceFail, otherSinceFail,
                                    ElapsedMs(lastStateReport) / 1000.0);
                    EventLog::Write("KEEPALIVE: since the first failure, %s", freeze.Since().c_str());
                }
            } else if (keepaliveFailing) {
                EventLog::Write("KEEPALIVE: recovered after %d failed tries", keepaliveFailures);
                keepaliveFailing  = false;
                keepaliveFailures = 0;
            }
        }

        size_t n = slot->sc->ReadReport(buf, sizeof(buf), /*timeoutMs=*/32);

        // A read that the driver would not let go of. The loop used to wait on it
        // forever, which is how an app with a wedged dongle could not be quit.
        if (const uint32_t abandoned = slot->sc->AbandonedReads(); abandoned != abandonedReads) {
            abandonedReads = abandoned;
            EventLog::Write("READ: the device stack did not complete a cancelled read within "
                            "2s, so the read was abandoned (%u so far) — the device stack is "
                            "wedged, not just quiet",
                            abandoned);
        }

        // A sleeping controller can leave its receiver connected. Release
        // held actions promptly instead of waiting for the next hotplug scan.
        if (hasPrev && GetTickCount64() - slot->lastState.load() > 300) {
            std::lock_guard frame(m_frame);
            ReleaseHeldPaddleInputs(*slot);
            slot->leftPad.Reset();
            slot->rightPad.Reset();
            slot->buttons = 0;
            for (auto& level : slot->stickRaw) level.store(0);
            for (auto& level : slot->triggerRaw) level.store(0);
            const uint8_t neutral[18]{};
            if (slot->vc) slot->vc->Update(neutral, sizeof(neutral), m_profile, PadDigital{});
            hasPrev = false;
        }
        if (n == 0) {
            if (!stalled
                    && std::chrono::steady_clock::now() - lastReport > kStallThreshold) {
                stalled = true;
                EventLog::Write("STALL: no reports for 4s (lastBattery=%d%%, last state report "
                                "%.1fs ago, read error %lu) %ls",
                                slot->lastBatteryPercent.load(),
                                ElapsedMs(lastStateReport) / 1000.0,
                                slot->sc->LastReadError(), slot->path.c_str());
                // Silence after Steam + Y is the controller doing as it was told.
                if (m_alertFn && !slot->powerOffRequested.load()) {
                    wchar_t text[256];
                    if (slot->lastBatteryPercent.load() >= 0)
                        swprintf_s(text,
                                   L"No input received for several seconds — the battery may "
                                   L"be dead, the controller may have gone to sleep, or the "
                                   L"wireless signal dropped. Last battery report: %d%%.",
                                   slot->lastBatteryPercent.load());
                    else
                        swprintf_s(text,
                                   L"No input received for several seconds — the battery may "
                                   L"be dead, the controller may have gone to sleep, or the "
                                   L"wireless signal dropped.");
                    m_alertFn(L"Controller not responding", text);
                }
            }
            continue;
        }
        lastReport = std::chrono::steady_clock::now();
        if (SteamController::IsStateReportId(buf[0])) {
            lastStateReport = lastReport;
            freeze.Observe(buf, n, keepaliveFailing);
            if (keepaliveFailing) ++stateSinceFail;
        } else if (keepaliveFailing) {
            ++otherSinceFail;
        }
        if (stalled) {
            stalled = false;
            EventLog::Write("STALL: reports resumed");
        }

        // Battery status — update DS4 battery level; no further processing needed.
        if (buf[0] == SteamController::REPORT_BATTERY_STATUS) {
            if (n >= 3) {
                // Payload is [chargeState, percent] on every transport, not
                // the [percent, chargeState] originally assumed. Confirmed on
                // the dongle too: reports read 1/92 and 1/91 — a constant 1
                // (CHARGE_STATE_DISCHARGING) followed by the real level.
                const uint8_t chargeState = buf[1];
                const uint8_t percent     = buf[2];
                if (slot->vc)
                    slot->vc->SetBatteryState(percent, chargeState);
                if (slot->lastBatteryPercent.load() != static_cast<int>(percent)) {
                    EventLog::Write("BATTERY: %u%% (chargeState=%u)", percent, chargeState);
                    slot->lastBatteryPercent = static_cast<int>(percent);
                }
            }
            continue;
        }

        if (!SteamController::IsStateReportId(buf[0]) || n < 18) continue;
        std::lock_guard frame(m_frame);
        slot->lastState = GetTickCount64();
        if (slot->sc->Classic() && m_profile.rightPad.mode == TrackpadMode::None)
            rigs::ClassicInput::rightStick(buf, n);
        slot->buttons = RigsButtons(buf);

        // Report shape, once per read loop. The trackpad mouse needs a longer
        // report than the haptics do, so a transport that reports short loses
        // cursor movement while every buzz still fires — the same thing a
        // blocked SendInput looks like from the user's side, and only this
        // line tells them apart.
        if (!loggedShape) {
            loggedShape = true;
            EventLog::Write("REPORT: state id=0x%02X len=%zu (transport=%s)",
                            buf[0], n,
                            SteamController::TransportName(slot->transport));
            if (n < 30)
                EventLog::Write("REPORT: %zu bytes is under the 30 the trackpad "
                                "mouse requires — trackpad movement is being "
                                "dropped before it reaches SendInput", n);
        }

        // Steam + Y powers the controller off, the same chord Steam reserves
        // for it. Handled before anything else sees the frame so the game never
        // gets the Guide press or the Y: the virtual pad is released and the
        // frame dropped. Fires on the press of the chord, in either order, and
        // not on a cable — the pad is powered by it and would only ignore the
        // command, after we had frozen input for nothing.
        {
            const bool chord = n > 4
                && (buf[4] & SteamController::BTN_STEAM) != 0
                && (buf[2] & SteamController::BTN_Y) != 0
                && !slot->sc->Classic() && slot->transport != SteamController::Transport::Wired;
            const bool pressed = chord && !slot->powerChordDown;
            slot->powerChordDown = chord;

            if (pressed && !slot->powerOffRequested.load()) {
                if (slot->sc->PowerOff()) {
                    EventLog::Write("POWEROFF: Steam+Y, command sent (transport=%s) %ls",
                                    SteamController::TransportName(slot->transport),
                                    slot->path.c_str());
                    slot->powerOffAt = std::chrono::steady_clock::now();
                    slot->powerOffRequested = true;
                    ReleaseHeldPaddleInputs(*slot);
                    if (slot->vc) {
                        uint8_t idle[64] = {};
                        idle[0] = buf[0];
                        slot->vc->Update(idle, n, m_profile, PadDigital{});
                    }
                } else {
                    EventLog::Write("POWEROFF: Steam+Y, command write failed %ls",
                                    slot->path.c_str());
                }
            }

            if (slot->powerOffRequested.load()) {
                // The pad has a moment to go quiet. One still reporting after
                // that ignored the command, or woke straight back up, so hand
                // it back to the game.
                static constexpr auto kPowerOffGrace = std::chrono::seconds(3);
                if (std::chrono::steady_clock::now() - slot->powerOffAt < kPowerOffGrace) {
                    hasPrev = false;
                    continue;
                }
                slot->powerOffRequested = false;
                EventLog::Write("POWEROFF: still reporting after %lld s, resuming input",
                                static_cast<long long>(kPowerOffGrace.count()));
            }
        }

        // Whether each pad is pressed has to be settled before the pads are
        // updated, because a directional pad resolves its directions from it.
        {
            const uint8_t pb2 = n > 4 ? buf[4] : 0;
            const uint8_t pb3 = n > 5 ? buf[5] : 0;
            uint16_t pLArea = 0, pRArea = 0;
            if (n >= 30) {
                memcpy(&pLArea, buf + 22, 2);
                memcpy(&pRArea, buf + 28, 2);
            }
            slot->leftPress.Update(pLArea,
                (pb3 & SteamController::BTN_TP_LT_CLICK) != 0);
            slot->rightPress.Update(pRArea,
                (pb2 & SteamController::BTN_TP_RT_CLICK) != 0);
        }

        // The pads first: a directional pad's directions are resolved here and
        // the virtual controller is handed them, so updating it first would
        // report last frame's directions — a frame of lag on every press and,
        // worse, a direction still held for a frame after release.
        slot->leftPad.Update(buf, n, slot->leftPress.pressed);
        slot->rightPad.Update(buf, n, slot->rightPress.pressed);
        // Was that contact a tap? Only the lift can say — see Slot::TapState.
        const uint8_t tb2 = n > 4 ? buf[4] : 0;
        const uint8_t tb3 = n > 5 ? buf[5] : 0;
        int16_t tlx = 0, tly = 0, trx = 0, try_ = 0;
        if (n >= 28) {
            memcpy(&tlx,  buf + 18, 2);
            memcpy(&tly,  buf + 20, 2);
            memcpy(&trx,  buf + 24, 2);
            memcpy(&try_, buf + 26, 2);
        }

        // Where each trigger is, as a raw 0..0x7FFF. A report too short to carry
        // them reads as released, which is also what a Standard trigger does
        // with whatever it is given.
        int leftTriggerRaw = 0, rightTriggerRaw = 0;
        if (n >= 10) {
            int16_t l = 0, r = 0;
            memcpy(&l, buf + 6, 2);
            memcpy(&r, buf + 8, 2);
            leftTriggerRaw  = (std::max<int>)(l, 0);
            rightTriggerRaw = (std::max<int>)(r, 0);
        }
        slot->triggerRaw[0].store(leftTriggerRaw,  std::memory_order_relaxed);
        slot->triggerRaw[1].store(rightTriggerRaw, std::memory_order_relaxed);
        if (n >= 18) {
            int16_t stick[4];
            memcpy(stick, buf + 10, sizeof(stick));
            for (int i = 0; i < 4; ++i)
                slot->stickRaw[i].store(stick[i], std::memory_order_relaxed);
        }

        const PadDigital resolved{
            slot->leftPad.Directions(),
            slot->rightPad.Directions(),
            slot->leftPad.ClickInCentre(),
            slot->rightPad.ClickInCentre(),
            // A tap is a contact that never became a press, and "became a
            // press" has to mean the same thing here as everywhere else. Asked
            // of the firmware's click bit instead, a gentle press it failed to
            // report would leave the contact looking like a tap, and firing
            // the tap binding on lift on top of the direction the press had
            // already sent.
            slot->leftTap.Update((tb3 & SteamController::BTN_TP_LT) != 0,
                                 slot->leftPress.pressed, tlx, tly),
            slot->rightTap.Update((tb2 & SteamController::BTN_TP_RT) != 0,
                                  slot->rightPress.pressed, trx, try_),
            slot->leftPress.pressed,
            slot->rightPress.pressed,
            slot->leftTrigger.Update(leftTriggerRaw,   m_profile.leftTrigger),
            slot->rightTrigger.Update(rightTriggerRaw, m_profile.rightTrigger),
        };
        if (slot->vc) {
            slot->mainEdges.Update(RigsButtons(buf), m_profile.mainButtons);
            slot->desktop.Update(m_profile,buf);
            slot->vc->Update(buf, n, m_profile, resolved);
        }

        // The simulated click for a dual-stage trigger. Edge-triggered off the
        // same answer the binding uses, so what is felt and what is sent cannot
        // disagree about when the press happened. Nothing on the first frame:
        // that one is a baseline, not an event. The send itself is queued to the
        // rumble thread and never blocks here.
        if (hasPrev) {
            auto triggerClick = [&](bool left, const TriggerSettings& t, bool now, bool prev) {
                if (now == prev) return;
                if (now ? t.ClicksOnPress() : t.ClicksOnRelease())
                    slot->sc->QueueTriggerClick(left);
            };
            triggerClick(true,  m_profile.leftTrigger,
                         resolved.leftTriggerFull,  slot->prevLeftTriggerFull);
            triggerClick(false, m_profile.rightTrigger,
                         resolved.rightTriggerFull, slot->prevRightTriggerFull);
        }

        // Trackpad haptics.
        {
            // Distance of deliberate travel between movement ticks. A full
            // top-to-bottom swipe (~65k units) should produce roughly 10 ticks.
            static constexpr float TRACKPAD_HAPTIC_TICK_DISTANCE = 6500.0f;
            // Per-frame motion deadzone: deltas smaller than this are sensor
            // jitter or fingertip wobble from pressing, not deliberate motion.
            // Discarding them keeps the accumulator from priming itself while
            // the finger rests or presses, which caused spurious ticks to fire
            // alongside the click haptic on the downstroke.
            static constexpr float TRACKPAD_HAPTIC_MOTION_DEADZONE = 45.0f;

            const uint8_t b2 = n > 4 ? buf[4] : 0;
            const uint8_t b3 = n > 5 ? buf[5] : 0;
            const bool rt = (b2 & SteamController::BTN_TP_RT)       != 0;
            const bool lt = (b3 & SteamController::BTN_TP_LT)       != 0;
            // The press, from contact area rather than the firmware's click
            // bit. Feeding the latch the bit meant the haptic fired for fewer
            // than half the presses a thumb made, which is what "the pad only
            // buzzes sometimes" was.
            const bool rc = resolved.rightPressed;
            const bool lc = resolved.leftPressed;

            int16_t  rx = 0, ry = 0, lx = 0, ly = 0;
            uint16_t rArea = 0, lArea = 0;
            if (n >= 28) {
                memcpy(&rx, buf + 24, 2);
                memcpy(&ry, buf + 26, 2);
                memcpy(&lx, buf + 18, 2);
                memcpy(&ly, buf + 20, 2);
            }
            if (n >= 30) {
                memcpy(&lArea, buf + 22, 2);
                memcpy(&rArea, buf + 28, 2);
            }

            // Click haptic latch — both edges believe the firmware click bit
            // once it has held an answer long enough to not be chatter. See
            // the constants on Slot for why release stopped waiting on contact
            // area: a thumb that stays on the pad between rapid taps never
            // reaches idle, so every tap after the first went unfelt.
            slot->hapticRightClickTrueFrames = rc ? slot->hapticRightClickTrueFrames + 1 : 0;
            slot->hapticLeftClickTrueFrames  = lc ? slot->hapticLeftClickTrueFrames  + 1 : 0;
            slot->hapticRightClickLowFrames  = rc ? 0 : slot->hapticRightClickLowFrames + 1;
            slot->hapticLeftClickLowFrames   = lc ? 0 : slot->hapticLeftClickLowFrames  + 1;

            if (slot->hapticRightClickState == Slot::ClickState::WaitingForPress) {
                if (slot->hapticRightClickTrueFrames >= Slot::kPressConfirmFrames) {
                    slot->sc->PulseTrackpadHaptic(false, true);
                    slot->hapticRightClickState   = Slot::ClickState::WaitingForRelease;
                    slot->hapticPrevRightX        = rx;
                    slot->hapticPrevRightY        = ry;
                    slot->hapticRightDistAccum    = 0.0f;
                }
            } else if (slot->hapticRightClickLowFrames >= Slot::kReleaseConfirmFrames) {
                slot->sc->PulseTrackpadHaptic(false, true);
                slot->hapticRightClickState   = Slot::ClickState::WaitingForPress;
                slot->hapticRightReleaseGrace = Slot::kPostReleaseGraceFrames;
                slot->hapticPrevRightX        = rx;
                slot->hapticPrevRightY        = ry;
                slot->hapticRightDistAccum    = 0.0f;
            }

            if (slot->hapticLeftClickState == Slot::ClickState::WaitingForPress) {
                if (slot->hapticLeftClickTrueFrames >= Slot::kPressConfirmFrames) {
                    slot->sc->PulseTrackpadHaptic(true, true);
                    slot->hapticLeftClickState   = Slot::ClickState::WaitingForRelease;
                    slot->hapticPrevLeftX        = lx;
                    slot->hapticPrevLeftY        = ly;
                    slot->hapticLeftDistAccum    = 0.0f;
                }
            } else if (slot->hapticLeftClickLowFrames >= Slot::kReleaseConfirmFrames) {
                slot->sc->PulseTrackpadHaptic(true, true);
                slot->hapticLeftClickState   = Slot::ClickState::WaitingForPress;
                slot->hapticLeftReleaseGrace = Slot::kPostReleaseGraceFrames;
                slot->hapticPrevLeftX        = lx;
                slot->hapticPrevLeftY        = ly;
                slot->hapticLeftDistAccum    = 0.0f;
            }

            // Movement haptic — tick once per TRACKPAD_HAPTIC_TICK_DISTANCE of travel.
            if (n >= 28) {
                // On first-touch frame, seed positions, reset accumulator, and
                // start grace period so press-gesture motion can't bleed a TICK
                // just before the CLICK fires (~48ms at 250Hz).
                if (rt && !slot->hapticWasRightTouching) {
                    slot->hapticPrevRightX     = rx;
                    slot->hapticPrevRightY     = ry;
                    slot->hapticRightDistAccum = 0.0f;
                    slot->hapticRightTouchGrace = Slot::kTouchGraceFrames;
                }
                if (lt && !slot->hapticWasLeftTouching) {
                    slot->hapticPrevLeftX     = lx;
                    slot->hapticPrevLeftY     = ly;
                    slot->hapticLeftDistAccum = 0.0f;
                    slot->hapticLeftTouchGrace = Slot::kTouchGraceFrames;
                }

                if (slot->hapticRightTouchGrace   > 0) --slot->hapticRightTouchGrace;
                if (slot->hapticLeftTouchGrace    > 0) --slot->hapticLeftTouchGrace;
                if (slot->hapticRightReleaseGrace > 0) --slot->hapticRightReleaseGrace;
                if (slot->hapticLeftReleaseGrace  > 0) --slot->hapticLeftReleaseGrace;

                // No ticks while the finger is pressing down (contact area
                // balloons far past light-touch levels) and no single-frame
                // centroid teleports (partial-contact artifacts) — neither is
                // deliberate swiping, however much distance they report.
                // NOTE: no minimum-area gate — a light gliding finger reads
                // near-zero contact area on this pad, indistinguishable from
                // post-lift ghost drift. Ghosts near clicks are covered by the
                // post-release grace instead.
                static constexpr float TRACKPAD_TICK_MAX_AREA = 900.0f;
                static constexpr float TRACKPAD_TICK_MAX_STEP = 4000.0f;

                // What a movement tick means depends on what the pad is for.
                //
                // A directional pad ticks once per direction change, which is
                // the detent a d-pad gives when the thumb rolls from one
                // direction to the next. Distance means nothing to it: sliding
                // around inside a single direction changes nothing, and would
                // buzz continuously for no event at all.
                //
                // Deliberately outside the distance gates below, all of which
                // would suppress it — directions only change while the click
                // is held, and those gates exist to keep a press from bleeding
                // a tick into the click haptic.
                //
                // Only between two directions: coming from nothing is the
                // press and going back to nothing is the release, and both
                // already fire their own click haptic.
                auto directionTick = [&](bool leftPad, uint8_t prev, uint8_t now) {
                    if (prev != DirNone && now != DirNone && prev != now)
                        slot->sc->TickTrackpadMovement(leftPad);
                };
                const bool rightIsDpad = m_profile.rightPad.IsDirectionalPad();
                const bool leftIsDpad  = m_profile.leftPad.IsDirectionalPad();
                if (rightIsDpad)
                    directionTick(false, slot->prevRightDirs, resolved.rightDirs);
                if (leftIsDpad)
                    directionTick(true, slot->prevLeftDirs, resolved.leftDirs);

                // A single button has no movement to report on at all, and a
                // directional pad has already had its say above.
                const bool rightWantsDistance =
                    !rightIsDpad && m_profile.rightPad.mode != TrackpadMode::SingleButton;
                const bool leftWantsDistance =
                    !leftIsDpad && m_profile.leftPad.mode != TrackpadMode::SingleButton;

                // Gate on the latch state, not the raw click bit — while the
                // click is held (even if the bit chatters low), no ticks.
                if (rightWantsDistance && rt && slot->hapticWasRightTouching && !rc
                        && slot->hapticRightClickState == Slot::ClickState::WaitingForPress
                        && slot->hapticRightTouchGrace == 0) {
                    const float dx   = static_cast<float>(rx - slot->hapticPrevRightX);
                    const float dy   = static_cast<float>(ry - slot->hapticPrevRightY);
                    const float dist = std::hypot(dx, dy);
                    if (slot->hapticRightReleaseGrace > 0
                            || static_cast<float>(rArea) > TRACKPAD_TICK_MAX_AREA
                            || dist > TRACKPAD_TICK_MAX_STEP) {
                        // Settling after a release, pressing down, or a centroid
                        // teleport — pause, don't punish: skip the frame without
                        // accumulating it, but keep travel already earned so a
                        // brief excursion mid-swipe doesn't zero the progress.
                        // No tick can fire from a gated frame, and the press
                        // haptic still resets the accumulator when a click lands.
                        slot->hapticPrevRightX = rx;
                        slot->hapticPrevRightY = ry;
                    } else if (dist >= TRACKPAD_HAPTIC_MOTION_DEADZONE) {
                        // Below the deadzone: don't accumulate, and don't advance
                        // the reference point — slow creep past the deadzone still
                        // counts. If the finger stays still long enough, discard
                        // accumulated travel (idle reset below).
                        slot->hapticRightIdleFrames = 0;
                        slot->hapticRightDistAccum += dist;
                        if (slot->hapticRightDistAccum >= TRACKPAD_HAPTIC_TICK_DISTANCE) {
                            if (slot->sc->TickTrackpadMovement(false)) {
                                slot->hapticRightDistAccum = 0.0f;
                            } else {
                                // Rate-limited: hold at threshold so the tick
                                // fires as soon as the limiter reopens.
                                slot->hapticRightDistAccum = TRACKPAD_HAPTIC_TICK_DISTANCE;
                            }
                        }
                        slot->hapticPrevRightX = rx;
                        slot->hapticPrevRightY = ry;
                    } else if (++slot->hapticRightIdleFrames >= Slot::kIdleResetFrames) {
                        slot->hapticRightDistAccum = 0.0f;
                        slot->hapticPrevRightX     = rx;
                        slot->hapticPrevRightY     = ry;
                    }
                }
                if (leftWantsDistance && lt && slot->hapticWasLeftTouching && !lc
                        && slot->hapticLeftClickState == Slot::ClickState::WaitingForPress
                        && slot->hapticLeftTouchGrace == 0) {
                    const float dx   = static_cast<float>(lx - slot->hapticPrevLeftX);
                    const float dy   = static_cast<float>(ly - slot->hapticPrevLeftY);
                    const float dist = std::hypot(dx, dy);
                    if (slot->hapticLeftReleaseGrace > 0
                            || static_cast<float>(lArea) > TRACKPAD_TICK_MAX_AREA
                            || dist > TRACKPAD_TICK_MAX_STEP) {
                        slot->hapticPrevLeftX = lx;
                        slot->hapticPrevLeftY = ly;
                    } else if (dist >= TRACKPAD_HAPTIC_MOTION_DEADZONE) {
                        slot->hapticLeftIdleFrames = 0;
                        slot->hapticLeftDistAccum += dist;
                        if (slot->hapticLeftDistAccum >= TRACKPAD_HAPTIC_TICK_DISTANCE) {
                            if (slot->sc->TickTrackpadMovement(true))
                                slot->hapticLeftDistAccum = 0.0f;
                            else
                                slot->hapticLeftDistAccum = TRACKPAD_HAPTIC_TICK_DISTANCE;
                        }
                        slot->hapticPrevLeftX = lx;
                        slot->hapticPrevLeftY = ly;
                    } else if (++slot->hapticLeftIdleFrames >= Slot::kIdleResetFrames) {
                        slot->hapticLeftDistAccum = 0.0f;
                        slot->hapticPrevLeftX     = lx;
                        slot->hapticPrevLeftY     = ly;
                    }
                }
            }

            slot->hapticWasRightTouching = rt;
            slot->hapticWasLeftTouching  = lt;
        }

        // Deliver back paddles and pad clicks bound to a key or a mouse button.
        // These go out through SendInput rather than the virtual pad.
        // Edge-detected so each press sends exactly one down and each release
        // exactly one up.
        //
        // Pad clicks ride this same path rather than living in TrackpadInput,
        // which is what makes a pad's click independent of its movement mode —
        // the click used to be hardcoded to a left button and only fired while
        // that pad was driving the mouse.
        if (hasPrev) {
            // A pad set to feed the DS4 touchpad has no click binding to
            // dispatch — its press is the touchpad press. EffectiveClick
            // returns nothing in that case, so a binding left behind by an
            // earlier mode cannot fire from behind the hidden UI.
            const BackButtonBinding leftPadClick  = m_profile.leftPad.EffectiveClick();
            const BackButtonBinding rightPadClick = m_profile.rightPad.EffectiveClick();

            // A directional pad's click is only its click binding when the
            // press landed in the middle — out in the ring the same press is a
            // direction, and letting both through is the one physical press
            // meaning two things that the zone split exists to prevent. The
            // zone is latched for the press's whole life, so this cannot flip
            // mid-hold and strand a binding down. Every other mode answers
            // "centre", so they gate to exactly what they did before.
            const bool leftClickInCentre  = resolved.leftClickInCentre;
            const bool rightClickInCentre = resolved.rightClickInCentre;

            const uint8_t lDirs = resolved.leftDirs,  lPrevDirs = slot->prevLeftDirs;
            const uint8_t rDirs = resolved.rightDirs, rPrevDirs = slot->prevRightDirs;
            const auto& lPad = m_profile.leftPad;
            const auto& rPad = m_profile.rightPad;

            // Held by value rather than by reference: half of these bindings
            // are returned by value from the Effective* accessors, and a
            // reference member would be bound to a temporary.
            struct PaddleEdge { bool cur; bool prev; BackButtonBinding binding; };
            const PaddleEdge edges[] = {
                { n>4 && (buf[4]&SteamController::BTN_L4)!=0, (prevBuf[4]&SteamController::BTN_L4)!=0, m_profile.back.l4 },
                { n>4 && (buf[4]&SteamController::BTN_L5)!=0, (prevBuf[4]&SteamController::BTN_L5)!=0, m_profile.back.l5 },
                { n>2 && (buf[2]&SteamController::BTN_R4)!=0, (prevBuf[2]&SteamController::BTN_R4)!=0, m_profile.back.r4 },
                { n>3 && (buf[3]&SteamController::BTN_R5)!=0, (prevBuf[3]&SteamController::BTN_R5)!=0, m_profile.back.r5 },
                // Pressed comes from contact area, not the report's click bit,
                // so like the directions its previous answer is carried on the
                // slot rather than re-read from the previous report.
                { resolved.leftPressed  && leftClickInCentre,  slot->prevLeftPressed  && leftClickInCentre,  leftPadClick },
                { resolved.rightPressed && rightClickInCentre, slot->prevRightPressed && rightClickInCentre, rightPadClick },
                // A tap is not zoned — it cannot collide with a direction,
                // which comes from the click, and a thumb crosses zones
                // constantly while sliding. It is decided on the lift rather
                // than read from the report, though, so like the directions
                // its previous answer is carried on the slot.
                { resolved.leftTap,  slot->prevLeftTap,  lPad.EffectiveTouch() },
                { resolved.rightTap, slot->prevRightTap, rPad.EffectiveTouch() },
                // Directions are resolved rather than read, so their previous
                // state is the one carried on the slot, not a bit in prevBuf.
                { (lDirs&DirUp)!=0,    (lPrevDirs&DirUp)!=0,    lPad.EffectiveDirection(DirUp) },
                { (lDirs&DirDown)!=0,  (lPrevDirs&DirDown)!=0,  lPad.EffectiveDirection(DirDown) },
                { (lDirs&DirLeft)!=0,  (lPrevDirs&DirLeft)!=0,  lPad.EffectiveDirection(DirLeft) },
                { (lDirs&DirRight)!=0, (lPrevDirs&DirRight)!=0, lPad.EffectiveDirection(DirRight) },
                { (rDirs&DirUp)!=0,    (rPrevDirs&DirUp)!=0,    rPad.EffectiveDirection(DirUp) },
                { (rDirs&DirDown)!=0,  (rPrevDirs&DirDown)!=0,  rPad.EffectiveDirection(DirDown) },
                { (rDirs&DirLeft)!=0,  (rPrevDirs&DirLeft)!=0,  rPad.EffectiveDirection(DirLeft) },
                { (rDirs&DirRight)!=0, (rPrevDirs&DirRight)!=0, rPad.EffectiveDirection(DirRight) },
                // A dual-stage trigger's full press. Resolved from the analog
                // value with hysteresis, so like the directions its previous
                // answer is carried on the slot. EffectiveFull is empty outside
                // dual-stage mode, and the detector reports false there too,
                // which is what releases a press still held when the mode is
                // changed.
                { resolved.leftTriggerFull,  slot->prevLeftTriggerFull,
                  m_profile.leftTrigger.EffectiveFull() },
                { resolved.rightTriggerFull, slot->prevRightTriggerFull,
                  m_profile.rightTrigger.EffectiveFull() },
                // The "..." button, a plain bit in the report like the paddles.
                { n>2 && (buf[2]&SteamController::BTN_QAM)!=0, (prevBuf[2]&SteamController::BTN_QAM)!=0, m_profile.back.qam },
            };
            static_assert(std::size(edges) == Slot::kBindableCount,
                          "paddleHeld must have one entry per edge-dispatched binding");
            for (size_t i = 0; i < std::size(edges); ++i) {
                const auto& e = edges[i];
                if (e.cur == e.prev) continue;
                if (e.cur) {
                    if (SendPaddleInput(e.binding, true)) {
                        slot->paddleHeld[i]     = e.binding;
                        slot->paddleRepeatGap[i] = KeyRepeatInterval();
                        slot->paddleRepeatAt[i]  =
                            std::chrono::steady_clock::now() + KeyRepeatDelay();
                    }
                } else {
                    // Release what the press sent, not what the binding says
                    // now — the two differ if the user rebound mid-hold.
                    SendPaddleInput(slot->paddleHeld[i], false);
                    slot->paddleHeld[i] = BackButtonBinding{};
                }
            }
        }

        // Auto-repeat held keys. A physical keyboard repeats because its own
        // firmware keeps sending the key, not because Windows tracks the key as
        // down, so injected input has to reproduce that itself. Keys only —
        // mice do not repeat when held, and gamepad bindings are held state in
        // the pad report, where a repeat would be meaningless.
        for (size_t i = 0; i < std::size(slot->paddleHeld); ++i) {
            const auto& held = slot->paddleHeld[i];
            if (held.kind != BackButtonBinding::Kind::Key || IsBindingModifier(held.code)) continue;
            if (held.code == VK_CAPITAL || held.code == VK_NUMLOCK || held.code == VK_SCROLL ||
                held.code == VK_VOLUME_MUTE || (held.code >= VK_MEDIA_NEXT_TRACK && held.code <= VK_MEDIA_PLAY_PAUSE))
                continue;

            const auto now = std::chrono::steady_clock::now();
            if (now < slot->paddleRepeatAt[i]) continue;

            // The base key only. Modifiers stay held across the repeat, which
            // is exactly what a real keyboard does — holding Ctrl+K repeats
            // the K, it does not re-press Ctrl.
            SendKeyInput(held.code, true);
            slot->paddleRepeatAt[i] = now + slot->paddleRepeatGap[i];
        }

        // Button capture for the remap window (press-to-bind).
        // Only fires on a rising edge to avoid repeat-triggering on hold.
        if (m_capturing.load() && hasPrev) {
            BackButtonAction captured;
            if (DetectCapture(buf, prevBuf, captured)) {
                m_capturing = false;
                std::lock_guard<std::mutex> lk(m_captureMutex);
                if (m_captureCallback)
                    m_captureCallback(BackButtonBinding::FromAction(captured));
            }
        }

        // Deliberately outside the hasPrev guard above, alongside the report
        // it is the equivalent of: the first frame of a read loop establishes
        // a baseline rather than dispatching against a stale one, and every
        // later frame leaves behind what the next will compare with. Skipping
        // it on any frame would stand a direction up or down for good.
        slot->prevLeftDirs  = resolved.leftDirs;
        slot->prevRightDirs = resolved.rightDirs;
        slot->prevLeftTap  = resolved.leftTap;
        slot->prevRightTap = resolved.rightTap;
        slot->prevLeftPressed  = resolved.leftPressed;
        slot->prevRightPressed = resolved.rightPressed;
        slot->prevLeftTriggerFull  = resolved.leftTriggerFull;
        slot->prevRightTriggerFull = resolved.rightTriggerFull;

        memcpy(prevBuf, buf, n);
        hasPrev = true;
    }
}

void ControllerManager::NotifyStateChanged(bool padUnavailable) {
    m_onStateChanged(!m_slots.empty(), IsGameModeActive(), IsGameModeShared(), padUnavailable);
}
