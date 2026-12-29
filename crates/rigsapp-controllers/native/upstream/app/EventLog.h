#pragma once
// Do not log paths or input. Only structured status goes to Rigsapp.
namespace EventLog { inline void Write(const char*, ...) noexcept {} }
