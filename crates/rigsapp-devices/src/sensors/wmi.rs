//! Optional local LibreHardwareMonitor/OpenHardwareMonitor WMI bridges.
//! No remote host, process launch, privilege elevation or driver installation.
#![allow(unsafe_code)]
use super::{Sensor, sensor};
use windows::Win32::System::{
    Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
    Variant::{VARIANT, VT_BSTR, VT_R4, VT_R8},
    Wmi::{
        IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY,
        WBEM_FLAG_RETURN_IMMEDIATELY, WbemLocator,
    },
};
use windows::core::{BSTR, PCWSTR, w};

struct Apartment(std::marker::PhantomData<std::rc::Rc<()>>);
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this type is thread-affine and follows successful CoInitializeEx.
        unsafe { CoUninitialize() }
    }
}

pub(super) struct Provider {
    service: IWbemServices,
    _apartment: Apartment,
}
fn property(obj: &IWbemClassObject, key: PCWSTR) -> Option<VARIANT> {
    let mut value = VARIANT::default();
    // SAFETY: the name is a static UTF-16 literal and value is initialized,
    // owned and automatically cleared by the windows crate.
    unsafe { obj.Get(key, 0, &raw mut value, None, None) }.ok()?;
    Some(value)
}

fn reading(obj: &IWbemClassObject) -> Option<Sensor> {
    let name = property(obj, w!("Name"))?;
    let kind = property(obj, w!("SensorType"))?;
    let value = property(obj, w!("Value"))?;
    if name.vt() != VT_BSTR || kind.vt() != VT_BSTR || !matches!(value.vt(), VT_R4 | VT_R8) {
        return None;
    }
    sensor(&kind.to_string(), &name.to_string(), f64::try_from(&value).ok()?)
}

impl Provider {
    pub fn open() -> Option<Self> {
        // SAFETY: MTA on a dedicated worker and one matching uninitialize.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().ok()?;
        let apartment = Apartment(std::marker::PhantomData);
        // SAFETY: fixed system CLSID, local in-process locator on this apartment.
        let locator: IWbemLocator = unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }.ok()?;
        for namespace in [r"ROOT\LibreHardwareMonitor", r"ROOT\OpenHardwareMonitor"] {
            let empty = BSTR::new();
            // SAFETY: only fixed local namespace names, no custom credentials.
            if let Ok(service) = unsafe {
                locator.ConnectServer(
                    &BSTR::from(namespace),
                    &empty,
                    &empty,
                    &empty,
                    WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                    &empty,
                    None,
                )
            } {
                return Some(Self {
                    service,
                    _apartment: apartment,
                });
            }
        }
        None
    }

    pub fn read(&self) -> Vec<Sensor> {
        let mut sensors = Vec::new();
        // SAFETY: fixed query and flags, consumed before the provider is dropped.
        let Ok(rows) = (unsafe {
            self.service.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(
                    "SELECT Name,SensorType,Value FROM Sensor WHERE SensorType='Temperature' OR SensorType='Fan'",
                ),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        }) else {
            return sensors;
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(450);
        for _ in 0..96 {
            if std::time::Instant::now() >= deadline {
                break;
            }
            let mut item = [None];
            let mut count = 0;
            // SAFETY: the projected array bounds the result count. Do not wait
            // for a stalled external sensor process indefinitely.
            if unsafe { rows.Next(80, &mut item, &raw mut count) }.is_err() || count == 0 {
                break;
            }
            if let Some(value) = item[0].as_ref().and_then(reading) {
                sensors.push(value)
            }
        }
        sensors
    }
}
