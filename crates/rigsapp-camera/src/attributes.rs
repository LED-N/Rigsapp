//! What Windows reads about one of the module's outputs: a copy of what the camera says of its
//! own stream, and the way to the stream's controls.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3). Every function only
//! hands its arguments, which Windows vouches for, to the object that does the work.

#![allow(unsafe_code)]

use std::ffi::c_void;

use windows::Win32::Media::KernelStreaming::{IKsControl, IKsControl_Impl, KSIDENTIFIER};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFAttributes_Impl, MF_ATTRIBUTE_TYPE, MF_ATTRIBUTES_MATCH_TYPE, MFCreateAttributes,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{BOOL, Error, GUID, IUnknown, Interface, PCWSTR, PWSTR, Ref, Result, implement};

#[implement(IMFAttributes, IKsControl)]
struct StreamAttributes {
    store: IMFAttributes,
    control: Option<IKsControl>,
}

/// `fallback`: the camera's controls, for a stream without its own.
pub fn of_stream(stream: &IMFAttributes, fallback: Option<&IKsControl>) -> Result<IMFAttributes> {
    let mut store = None;
    // SAFETY: a valid out-pointer, then two live stores.
    unsafe {
        MFCreateAttributes(&raw mut store, 8)?;
        let store: IMFAttributes = store.ok_or_else(Error::empty)?;
        stream.CopyAllItems(&store)?;
        let control = stream.cast().ok().or_else(|| fallback.cloned());
        Ok(StreamAttributes { store, control }.into())
    }
}

/// `forward!(name(arguments) -> result)`: the method of the store.
macro_rules! forward {
    ($($name:ident($($argument:ident: $kind:ty),*) -> $result:ty;)*) => {
        $(fn $name(&self, $($argument: $kind),*) -> Result<$result> {
            // SAFETY: the caller's arguments, as they came, to a live store.
            unsafe { self.store.$name($($argument),*) }
        })*
    };
}

#[allow(non_snake_case)]
impl IMFAttributes_Impl for StreamAttributes_Impl {
    forward! {
        GetItemType(key: *const GUID) -> MF_ATTRIBUTE_TYPE;
        CompareItem(key: *const GUID, value: *const PROPVARIANT) -> BOOL;
        GetUINT32(key: *const GUID) -> u32;
        GetUINT64(key: *const GUID) -> u64;
        GetDouble(key: *const GUID) -> f64;
        GetGUID(key: *const GUID) -> GUID;
        GetStringLength(key: *const GUID) -> u32;
        GetAllocatedString(key: *const GUID, value: *mut PWSTR, length: *mut u32) -> ();
        GetBlobSize(key: *const GUID) -> u32;
        GetAllocatedBlob(key: *const GUID, value: *mut *mut u8, size: *mut u32) -> ();
        SetItem(key: *const GUID, value: *const PROPVARIANT) -> ();
        DeleteItem(key: *const GUID) -> ();
        DeleteAllItems() -> ();
        SetUINT32(key: *const GUID, value: u32) -> ();
        SetUINT64(key: *const GUID, value: u64) -> ();
        SetDouble(key: *const GUID, value: f64) -> ();
        SetGUID(key: *const GUID, value: *const GUID) -> ();
        LockStore() -> ();
        UnlockStore() -> ();
        GetCount() -> u32;
    }

    fn GetItem(&self, key: *const GUID, value: *mut PROPVARIANT) -> Result<()> {
        // SAFETY: as in `forward!`; null when only the presence is asked.
        unsafe { self.store.GetItem(key, (!value.is_null()).then_some(value)) }
    }

    fn Compare(&self, theirs: Ref<IMFAttributes>, how: MF_ATTRIBUTES_MATCH_TYPE) -> Result<BOOL> {
        // SAFETY: as in `forward!`.
        unsafe { self.store.Compare(theirs.as_ref(), how) }
    }

    fn GetString(&self, key: *const GUID, value: PWSTR, size: u32, length: *mut u32) -> Result<()> {
        // SAFETY: the caller's buffer of `size` characters.
        unsafe { (Interface::vtable(&self.store).GetString)(self.store.as_raw(), key, value, size, length).ok() }
    }

    fn GetBlob(&self, key: *const GUID, value: *mut u8, size: u32, length: *mut u32) -> Result<()> {
        // SAFETY: the caller's buffer of `size` bytes.
        unsafe { (Interface::vtable(&self.store).GetBlob)(self.store.as_raw(), key, value, size, length).ok() }
    }

    fn GetUnknown(&self, key: *const GUID, kind: *const GUID, value: *mut *mut c_void) -> Result<()> {
        // SAFETY: as in `forward!`; the interface asked for is the caller's to name.
        unsafe { (Interface::vtable(&self.store).GetUnknown)(self.store.as_raw(), key, kind, value).ok() }
    }

    fn SetString(&self, key: *const GUID, value: &PCWSTR) -> Result<()> {
        // SAFETY: as in `forward!`.
        unsafe { self.store.SetString(key, *value) }
    }

    fn SetBlob(&self, key: *const GUID, value: *const u8, size: u32) -> Result<()> {
        // SAFETY: the caller's `size` bytes.
        unsafe { (Interface::vtable(&self.store).SetBlob)(self.store.as_raw(), key, value, size).ok() }
    }

    fn SetUnknown(&self, key: *const GUID, value: Ref<IUnknown>) -> Result<()> {
        // SAFETY: as in `forward!`.
        unsafe { self.store.SetUnknown(key, value.as_ref()) }
    }

    fn GetItemByIndex(&self, index: u32, key: *mut GUID, value: *mut PROPVARIANT) -> Result<()> {
        // SAFETY: as in `forward!`; null when only the key is asked.
        unsafe {
            self.store
                .GetItemByIndex(index, key, (!value.is_null()).then_some(value))
        }
    }

    fn CopyAllItems(&self, to: Ref<IMFAttributes>) -> Result<()> {
        // SAFETY: as in `forward!`.
        unsafe { self.store.CopyAllItems(to.as_ref()) }
    }
}

/// Passes a request on to `control`, or says that there is none.
macro_rules! ask {
    ($control:expr, $name:ident, $($argument:expr),*) => {
        match $control {
            // SAFETY: the caller's arguments, as they came, to the camera's live object.
            Some(control) => unsafe { control.$name($($argument),*) },
            None => Err(windows::Win32::Foundation::E_NOTIMPL.into()),
        }
    };
}
pub(crate) use ask;

#[allow(non_snake_case)]
impl IKsControl_Impl for StreamAttributes_Impl {
    fn KsProperty(
        &self,
        id: *const KSIDENTIFIER,
        size: u32,
        data: *mut c_void,
        length: u32,
        read: *mut u32,
    ) -> Result<()> {
        ask!(&self.control, KsProperty, id, size, data, length, read)
    }

    fn KsMethod(
        &self,
        id: *const KSIDENTIFIER,
        size: u32,
        data: *mut c_void,
        length: u32,
        read: *mut u32,
    ) -> Result<()> {
        ask!(&self.control, KsMethod, id, size, data, length, read)
    }

    fn KsEvent(
        &self,
        id: *const KSIDENTIFIER,
        size: u32,
        data: *mut c_void,
        length: u32,
        read: *mut u32,
    ) -> Result<()> {
        ask!(&self.control, KsEvent, id, size, data, length, read)
    }
}
