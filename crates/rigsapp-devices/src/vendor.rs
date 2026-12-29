//! The vendors' own software (G HUB, iCUE), which drives the same devices. Permanent writes
//! are refused while it runs: see [`Safeguards`](crate::safeguards::Safeguards).

use rigsapp_core::conflicts;

use crate::Error;

/// The name of the vendor's software running for devices of `vendor_id`, if any.
pub fn running_vendor_app(vendor_id: u16) -> Result<Option<&'static str>, Error> {
    let apps = conflicts::running_vendor_apps(vendor_id)
        .map_err(|error| format!("could not check for vendor software: {error}"))?;
    Ok(apps.first().map(|running| running.app.name))
}
