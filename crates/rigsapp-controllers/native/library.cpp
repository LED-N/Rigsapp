// Read-only game discovery. Only explicitly selecting Browse opens a dialog.
// Nothing found here is executed, opened as a document, or used as a command.
#include "local.h"
#include "app/GameLibrary.h"
#include "app/SteamAppLocator.h"
#include "app/ProcessIdentity.h"
#include <commdlg.h>
#include <shlwapi.h>

using Sink = void (*)(void*, const wchar_t*, size_t, const wchar_t*, size_t, int);
extern "C" bool rigs_games(int mode, Sink sink, void* context) noexcept {
    try {
        auto send = [&](const std::wstring& name, const std::wstring& id, int source = 0) {
            sink(context, name.data(), name.size(), id.data(), id.size(), source);
        };
        if (mode == 4) {
            const auto focused = ProcessIdentity::ForWindow(GetForegroundWindow());
            send(focused.aumid, focused.exePath);
        } else if (mode == 3) {
            SteamAppLocator manifests;
            manifests.Refresh();
            for (const auto& [id, folder] : manifests.Folders()) send(id, folder);
        } else if (mode == 2) {
            std::vector<wchar_t> path(32768);
            OPENFILENAMEW dialog{};
            dialog.lStructSize = sizeof(dialog);
            dialog.lpstrFilter = L"Applications (*.exe)\0*.exe\0\0";
            dialog.lpstrFile = path.data();
            dialog.nMaxFile = static_cast<DWORD>(path.size());
            dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR |
                           OFN_DONTADDTORECENT | OFN_EXPLORER;
            if (!GetOpenFileNameW(&dialog)) return CommDlgExtendedError() == 0;
            const std::wstring exe(path.data());
            if (!rigs_local(exe) || GameLibrary::IsSystemProgram(exe) ||
                _wcsicmp(PathFindExtensionW(exe.c_str()), L".exe") != 0) return false;
            send(GameLibrary::NameForExecutable(exe), exe, static_cast<int>(GameSource::Manual));
        } else if (mode == 0 || mode == 1) {
            const auto games = mode == 0 ? GameLibrary::EnumerateRunning() : GameLibrary::EnumerateInstalled();
            for (const auto& game : games) send(game.name,game.id,static_cast<int>(game.source));
        } else return false;
        return true;
    } catch (...) { return false; }
}
