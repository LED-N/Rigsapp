#pragma once
#include <Windows.h>
#include <string>

// Do not follow network, mapped, offline or redirected device paths while
// looking for local applications. The manual .exe rule is always available.
inline bool rigs_local(const std::wstring& path) {
    if (path.size() < 3 || !iswalpha(path[0]) || path[1] != L':' ||
        (path[2] != L'\\' && path[2] != L'/')) return false;
    wchar_t root[]{path[0], L':', L'\\', 0};
    const UINT type = GetDriveTypeW(root);
    return type == DRIVE_FIXED || type == DRIVE_REMOVABLE || type == DRIVE_RAMDISK;
}
