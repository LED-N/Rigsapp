//! `rigsapp_camera.dll`: Windows' camera service loads it between a webcam and the programs that
//! film (a "Device MFT", Microsoft's way for a camera's maker to change its picture; no driver).
//! The webcam stays the same one in every program.
//!
//! It is loaded only for the webcams the user chose (`rigsapp-setup.exe --camera-effects`), and
//! only while a program films. With no effect, pictures go through untouched.
//!
//! This code runs in a Windows service: it must never panic, wait for long, or trust the files
//! it reads (`rigsapp_backdrop::settings`). When a picture cannot be treated, it is dropped or
//! passed on as it is, and the camera goes on.

#[cfg(windows)]
mod attributes;
#[cfg(windows)]
mod format;
#[cfg(windows)]
mod journal;
#[cfg(windows)]
mod module;
#[cfg(windows)]
mod pictures;

#[cfg(windows)]
pub use module::{CLASS, DllCanUnloadNow, DllGetClassObject};
