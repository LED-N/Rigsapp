namespace { template<class... T> void rigs_silent(T&&...) noexcept {} }
#define WIN32_LEAN_AND_MEAN
#include <Windows.h>
#include <hidsdi.h>
#include <hidpi.h>
#include <setupapi.h>
#include <algorithm>
#include <cstdio>
#include <cstring>
#include <memory>
#include <vector>
#include "HidDevice.h"
#include "classic.h"

// ---------------------------------------------------------------------------
// Enumeration
// ---------------------------------------------------------------------------

// Rigsapp supplies only matching Valve vendor collections from passive PnP.
extern std::vector<std::wstring> rigs_paths(uint16_t, uint16_t, uint16_t, uint16_t);
std::vector<std::wstring> HidDevice::Enumerate(uint16_t vid, uint16_t pid,
                                               uint16_t page, uint16_t usage) {
    return rigs_paths(vid, pid, page, usage);
}

// Move semantics
// ---------------------------------------------------------------------------

HidDevice::HidDevice(HidDevice&& o) noexcept
    : m_handle(o.m_handle), m_event(o.m_event), m_classic(o.m_classic), m_outputReportLen(o.m_outputReportLen),
      m_featureReportLen(o.m_featureReportLen), m_inputReportLen(o.m_inputReportLen),
      m_path(std::move(o.m_path)), m_read(std::move(o.m_read)) {
    o.m_handle = INVALID_HANDLE_VALUE;
    o.m_event  = INVALID_HANDLE_VALUE;
}

HidDevice& HidDevice::operator=(HidDevice&& o) noexcept {
    if (this != &o) {
        Close();
        m_handle          = o.m_handle;
        m_event           = o.m_event;
        m_classic         = o.m_classic;
        m_path            = std::move(o.m_path);
        m_featureReportLen = o.m_featureReportLen;
        m_outputReportLen = o.m_outputReportLen;
        m_inputReportLen  = o.m_inputReportLen;
        m_read            = std::move(o.m_read);
        o.m_handle = INVALID_HANDLE_VALUE;
        o.m_event  = INVALID_HANDLE_VALUE;
    }
    return *this;
}

// ---------------------------------------------------------------------------
// Open / Close
// ---------------------------------------------------------------------------

bool HidDevice::Open(const std::wstring& path) {
    Close();

    // Shared open for idle tracking — Steam can coexist while game mode is off.
    // ClaimGameModeAccess() prefers FILE_SHARE_READ when game mode activates,
    // blocking Steam from obtaining write access when the OS permits it.
    m_handle = CreateFileW(path.c_str(),
                           GENERIC_READ | GENERIC_WRITE,
                           FILE_SHARE_READ | FILE_SHARE_WRITE,
                           nullptr,
                           OPEN_EXISTING,
                           FILE_FLAG_OVERLAPPED,
                           nullptr);

    if (m_handle == INVALID_HANDLE_VALUE) {
        rigs_silent(L"CreateFileW failed for %s: error %lu\n", path.c_str(), GetLastError());
        return false;
    }

    return FinishOpen(path);
}

bool HidDevice::Adopt(HANDLE handle, const std::wstring& path) {
    if (handle == INVALID_HANDLE_VALUE) return false;
    Close();
    m_handle = handle;
    return FinishOpen(path);
}

// Shared tail of Open and Adopt: the event the overlapped reads use, and the
// report sizes the feature and output writes have to match exactly.
bool HidDevice::FinishOpen(const std::wstring& path) {
    m_path  = path;
    m_event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    if (!m_event) {
        m_event = INVALID_HANDLE_VALUE;
        Close();
        return false;
    }

    // Validate the actual opened handle as well as the original PnP snapshot.
    // Unknown report layouts and the receiver's dock are not command channels.
    HIDD_ATTRIBUTES attrs{};
    attrs.Size = sizeof(attrs);
    PHIDP_PREPARSED_DATA preparsed = nullptr;
    if (!HidD_GetAttributes(m_handle,&attrs) || attrs.VendorID != 0x28de ||
        !((attrs.ProductID >= 0x1302 && attrs.ProductID <= 0x1305)
          || attrs.ProductID == 0x1102 || attrs.ProductID == 0x1142) ||
        !HidD_GetPreparsedData(m_handle, &preparsed)) {
        Close();
        return false;
    }
    HIDP_CAPS caps{};
    const auto status = HidP_GetCaps(preparsed, &caps);
    HidD_FreePreparsedData(preparsed);
    if (status != HIDP_STATUS_SUCCESS || caps.UsagePage != 0xff00 || caps.Usage != 1 ||
        caps.InputReportByteLength < 18 || caps.InputReportByteLength > 4096 ||
        caps.FeatureReportByteLength < 9 || caps.FeatureReportByteLength > 4096 ||
        caps.OutputReportByteLength > 4096) {
        Close();
        return false;
    }
    const bool classic = attrs.ProductID == 0x1102 || attrs.ProductID == 0x1142;
    if (classic) {
        auto id = path;
        std::transform(id.begin(), id.end(), id.begin(), [](wchar_t c) { return wchar_t(towlower(c)); });
        const bool validInterface = attrs.ProductID == 0x1102
            ? id.find(L"pid_1102&mi_02") != std::wstring::npos
            : (id.find(L"pid_1142&mi_01") != std::wstring::npos || id.find(L"pid_1142&mi_02") != std::wstring::npos
            || id.find(L"pid_1142&mi_03") != std::wstring::npos || id.find(L"pid_1142&mi_04") != std::wstring::npos);
        if (!validInterface || caps.InputReportByteLength != 65 || caps.FeatureReportByteLength != 65) {
            Close();
            return false;
        }
    }
    m_classic = classic;
    m_outputReportLen  = caps.OutputReportByteLength;
    m_featureReportLen = caps.FeatureReportByteLength;
    m_inputReportLen   = caps.InputReportByteLength;
    return true;
}

void HidDevice::Close() {
    if (m_handle != INVALID_HANDLE_VALUE) {
        CancelIo(m_handle);
        CloseHandle(m_handle);
        m_handle = INVALID_HANDLE_VALUE;
    }
    if (m_event != INVALID_HANDLE_VALUE) {
        CloseHandle(m_event);
        m_event = INVALID_HANDLE_VALUE;
    }
    // Nothing is pending by now: the handle is closed and a healthy read drains
    // before it returns. One that did not was abandoned and is no longer ours.
    m_read.reset();
    m_path.clear();
}

bool HidDevice::Reopen(DWORD shareMode) {
    if (m_path.empty()) return false;
    std::wstring savedPath = m_path;

    // Cancel pending I/O before closing so the read thread's overlapped op
    // drains cleanly. The caller must ensure the read thread is not running.
    if (m_handle != INVALID_HANDLE_VALUE) {
        CancelIo(m_handle);
        CloseHandle(m_handle);
        m_handle = INVALID_HANDLE_VALUE;
    }

    m_handle = CreateFileW(savedPath.c_str(),
                           GENERIC_READ | GENERIC_WRITE,
                           shareMode,
                           nullptr,
                           OPEN_EXISTING,
                           FILE_FLAG_OVERLAPPED,
                           nullptr);
    if (m_handle == INVALID_HANDLE_VALUE) {
        rigs_silent(L"Reopen failed for %s (shareMode=0x%lX): error %lu\n",
                savedPath.c_str(), shareMode, GetLastError());
        return false;
    }

    if (m_event != INVALID_HANDLE_VALUE) {
        CloseHandle(m_event);
        m_event = INVALID_HANDLE_VALUE;
    }
    m_read.reset();
    return FinishOpen(savedPath);
}

// ---------------------------------------------------------------------------
// I/O
// ---------------------------------------------------------------------------

bool HidDevice::SendOutputReport(const uint8_t* data, size_t size) {
    if (m_classic) return false;
    if (!IsOpen() || !size || size > m_outputReportLen) return false;
    // HidD_SetOutputReport requires the buffer to be exactly OutputReportByteLength.
    // Pad with zeros if the caller provided a shorter buffer (e.g. a 7-byte report
    // when the device's max output report is 64 bytes).
    if (size < m_outputReportLen) {
        std::vector<uint8_t> padded(m_outputReportLen, 0);
        std::memcpy(padded.data(), data, size);
        BOOLEAN ok = HidD_SetOutputReport(m_handle, padded.data(), m_outputReportLen);
        DWORD err = ok ? ERROR_SUCCESS : GetLastError();
        if (!ok)
            rigs_silent("SendOutputReport(0x%02X) failed: error %lu\n", data[0], err);
        return ok == TRUE;
    }

    BOOLEAN ok = HidD_SetOutputReport(m_handle,
                                       const_cast<PVOID>(static_cast<const void*>(data)),
                                       static_cast<ULONG>(size));
    DWORD err = ok ? ERROR_SUCCESS : GetLastError();
    if (!ok)
        rigs_silent("SendOutputReport(0x%02X) failed: error %lu\n", data[0], err);
    return ok == TRUE;
}

bool HidDevice::WriteOutputReport(const uint8_t* data, size_t size) {
    if (m_classic) return false;
    if (!IsOpen() || !size || size > m_outputReportLen) return false;
    auto writeOnce = [&](const uint8_t* buffer, size_t len) -> bool {
        HANDLE event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (!event)
            return false;

        OVERLAPPED ov{};
        ov.hEvent = event;

        DWORD bytesWritten = 0;
        BOOL ok = WriteFile(m_handle, buffer, static_cast<DWORD>(len), &bytesWritten, &ov);
        if (!ok && GetLastError() == ERROR_IO_PENDING) {
            DWORD wait = WaitForSingleObject(event, 1000);
            if (wait == WAIT_OBJECT_0) {
                ok = GetOverlappedResult(m_handle, &ov, &bytesWritten, FALSE);
            } else {
                // CancelIo is asynchronous — the kernel can still complete the IRP
                // and write into `ov` after it returns. Block until the cancelled
                // (or already-completed) I/O drains before `ov` leaves scope.
                CancelIo(m_handle);
                ok = GetOverlappedResult(m_handle, &ov, &bytesWritten, TRUE);
            }
        }

        DWORD err = ok ? ERROR_SUCCESS : GetLastError();
        CloseHandle(event);

        if (!ok)
            rigs_silent("WriteOutputReport(0x%02X, %zu bytes) failed: error %lu\n", data[0], len, err);
        return ok == TRUE;
    };

    if (size < m_outputReportLen) {
        std::vector<uint8_t> padded(m_outputReportLen, 0);
        std::memcpy(padded.data(), data, size);
        return writeOnce(padded.data(), padded.size());
    }

    return writeOnce(data, size);
}

bool HidDevice::SendFeatureReport(const uint8_t* data, size_t size) {
    if (m_classic && !rigs::classicCommand(data,size)) return false;
    if (!IsOpen() || size < 3 || size_t(data[2]) + 3 > (std::min)(size, size_t(m_featureReportLen))) return false;
    std::vector<uint8_t> buf(m_featureReportLen, 0);
    size_t copyLen = size < m_featureReportLen ? size : m_featureReportLen;
    std::memcpy(buf.data(), data, copyLen);
    BOOLEAN ok = HidD_SetFeature(m_handle, buf.data(), m_featureReportLen);
    const DWORD err = ok ? ERROR_SUCCESS : GetLastError();
    m_lastWriteError.store(err, std::memory_order_relaxed);
    if (!ok)
        rigs_silent("SendFeatureReport(reportId=0x%02X cmd=0x%02X) failed: error %lu\n",
               buf[0], buf[1], err);
    return ok == TRUE;
}

size_t HidDevice::ReadInputReport(uint8_t* buffer, size_t size, uint32_t timeoutMs) {
    // How long a cancelled read gets to complete. A working driver does it in
    // microseconds, so this is only ever spent on a device stack that is stuck.
    static constexpr DWORD kCancelDrainMs = 2000;

    // The kernel writes into the OVERLAPPED and the buffer whenever the request
    // finally completes, which for a wedged device may be never — so both live
    // on the heap, where giving up on them is safe, rather than on this stack.
    if (!IsOpen() || m_event == INVALID_HANDLE_VALUE) {
        Sleep((std::min)(timeoutMs, 50u));
        return 0;
    }
    if (!m_read)
        m_read = std::make_unique<ReadState>();
    ReadState& rs = *m_read;
    const size_t need = (std::max)({ size, static_cast<size_t>(m_inputReportLen), size_t{ 64 } });
    if (rs.data.size() < need)
        rs.data.resize(need);
    rs.ov = {};
    rs.ov.hEvent = m_event;
    ResetEvent(m_event);

    DWORD bytesRead = 0;
    if (!ReadFile(m_handle, rs.data.data(), m_inputReportLen, &bytesRead, &rs.ov)) {
        const DWORD err = GetLastError();
        if (err != ERROR_IO_PENDING) {
            // Failed outright, as a device that has gone away does. Say so, and
            // pace the caller as a timeout would: its loop treats 0 as "nothing
            // yet" and would otherwise spin a core on a read that cannot succeed.
            m_lastReadError.store(err, std::memory_order_relaxed);
            Sleep((std::min)(timeoutMs, 50u));
            return 0;
        }

        DWORD wait = WaitForSingleObject(m_event, timeoutMs);
        if (wait != WAIT_OBJECT_0) {
            // CancelIo is asynchronous: the request can still complete into rs
            // afterwards, so it has to be drained before rs is reused.
            CancelIo(m_handle);
            if (WaitForSingleObject(m_event, kCancelDrainMs) != WAIT_OBJECT_0) {
                // The driver will not complete the cancel. Waiting longer is what
                // used to hang the read thread, and with it the app's exit, until
                // the dongle was replugged. Give up the request: the kernel still
                // owns rs and the event, so neither may be freed.
                (void)m_read.release();
                m_event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
                if (!m_event)
                    m_event = INVALID_HANDLE_VALUE;
                m_abandonedReads.fetch_add(1, std::memory_order_relaxed);
                return 0;
            }
            GetOverlappedResult(m_handle, &rs.ov, &bytesRead, FALSE);
            return 0;
        }
        if (!GetOverlappedResult(m_handle, &rs.ov, &bytesRead, FALSE)) {
            m_lastReadError.store(GetLastError(), std::memory_order_relaxed);
            return 0;
        }
    }

    m_lastReadError.store(ERROR_SUCCESS, std::memory_order_relaxed);
    const size_t got = (std::min)(static_cast<size_t>(bytesRead), size);
    std::memcpy(buffer, rs.data.data(), got);
    return got;
}
