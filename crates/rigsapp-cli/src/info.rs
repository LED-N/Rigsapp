//! `list`, `info` and `features`: what is plugged in and what it is.

use rigsapp_core::device_db::DeviceDb;
use rigsapp_hid::listing::{Collection, HidList};
use rigsapp_hid::logitech_hidpp20::DEVICE_INDEX_CORDED;

use crate::CliResult;
use crate::device::{Endpoint, OpenDevice, optional, print_field, print_onboard_status, reachable_devices};

pub fn catalog(args: &[&str]) -> CliResult {
    use rigsapp_core::{catalog, trusted};
    match args {
        [] => {}
        ["import", file] => {
            let bytes = trusted::read_bounded(std::path::Path::new(file), trusted::MAX_DOCUMENT)?;
            catalog::install(&bytes)?;
            println!("The service will see the new labels on its next hardware scan.");
        }
        _ => return Err(crate::usage_error()),
    }
    let catalog = catalog::current()?;
    println!(
        "Catalog revision {} · {} published or bundled definitions",
        catalog.revision,
        catalog.models.len()
    );
    Ok(())
}
/// The instance key is for matching rows locally, never a serial or a hardware path.
pub fn diagnostic(args: &[&str]) -> CliResult {
    use rigsapp_devices::{diagnostics, inventory};
    let mut entries = inventory::hid()?;
    entries.extend(inventory::audio()?);
    match args {
        [] => println!("{}", diagnostics::report(&entries)?),
        [file] => diagnostics::write_new(&entries, std::path::Path::new(file))?,
        _ => return Err(crate::usage_error()),
    }
    Ok(())
}
pub fn adaptive(args: &[&str]) -> CliResult {
    use rigsapp_devices::adaptive;
    match args {
        [] => {
            for m in adaptive::scan()? {
                println!(
                    "{}  {}  slot {}  {} DPI ({})  {}",
                    m.key,
                    m.name,
                    m.slot,
                    m.dpi,
                    m.available,
                    if m.writable { "live edits" } else { "read only" }
                );
            }
        }
        ["dpi", key, n] => println!("{} DPI", adaptive::set_dpi(key, n.parse()?)?),
        _ => return Err(crate::usage_error()),
    }
    Ok(())
}
#[cfg(windows)]
pub fn mixer(args: &[&str]) -> CliResult {
    let snapshot = rigsapp_audio::mixer::snapshot()?;
    match args {
        [] => {
            for c in &snapshot.channels {
                println!(
                    "{:3}% {}  {}  ->  {}",
                    c.volume,
                    if c.mute { "muted" } else { "     " },
                    if c.system { "System" } else { &c.name },
                    c.output
                );
            }
        }
        ["summary"] => {}
        _ => return Err(crate::usage_error()),
    }
    println!(
        "{} sessions, {} outputs, {} eligible application sessions",
        snapshot.channels.len(),
        snapshot.outputs.len(),
        snapshot.channels.iter().filter(|c| c.can_copy).count()
    );
    Ok(())
}
#[cfg(windows)]
pub fn sensors() -> CliResult {
    let mut monitor = rigsapp_devices::sensors::Monitor::default();
    std::thread::sleep(std::time::Duration::from_millis(400));
    let frame = monitor.sample();
    println!(
        "CPU: {} | load: {} | RAM: {} / {} MiB",
        frame.cpu,
        frame.cpu_load.map_or_else(|| "-".into(), |v| format!("{v} %")),
        frame.used_mib,
        frame.total_mib
    );
    for gpu in frame.graphics {
        print!("GPU: {} | {} MiB", gpu.name, gpu.dedicated_mib);
        if let Some(v) = gpu.load {
            print!(" | {v} %")
        }
        if let Some(v) = gpu.temperature {
            print!(" | {v} °C")
        }
        if let Some(v) = gpu.watts {
            print!(" | {v:.1} W")
        }
        if let Some(v) = gpu.fan_target {
            print!(" | fan target {v} %")
        }
        println!();
    }
    for reading in frame.extra {
        println!("{}: {:.1} {:?}", reading.name, reading.value, reading.kind);
    }
    Ok(())
}
pub fn cooling() -> CliResult {
    for r in rigsapp_devices::cooling::read()? {
        println!(
            "H100i Platinum: {:.1} °C, fans {} / {} RPM, pump {} RPM, duty {:?} %",
            r.liquid_c, r.rpm[0], r.rpm[1], r.rpm[2], r.duty
        );
    }
    Ok(())
}
#[cfg(windows)]
pub fn openrgb() -> CliResult {
    let mut sdk = rigsapp_devices::lighting::openrgb::Session::default();
    sdk.scan()
        .map_err(|e| format!("Local OpenRGB server unavailable: {e}"))?;
    for light in sdk.lights() {
        let access = if light.direct { "Direct" } else { "Read only" };
        println!("{}  {} LEDs  {access}", light.name, light.leds);
    }
    Ok(())
}

#[cfg(windows)]
pub fn lights() -> CliResult {
    for light in rigsapp_devices::lighting::Desk::new()?.list()? {
        println!("{}  {}", light.key, light.name);
    }
    Ok(())
}

pub fn inventory() -> CliResult {
    use rigsapp_devices::inventory;
    let mut failed = false;
    for (source, result) in [("HID", inventory::hid()), ("Audio", inventory::audio())] {
        let entries = match result {
            Ok(entries) => entries,
            Err(error) => {
                eprintln!("{source}: {error}");
                failed = true;
                continue;
            }
        };
        println!("{source} ({})", entries.len());
        print_inventory(entries);
    }
    if failed {
        return Err("incomplete inventory".into());
    }
    Ok(())
}

pub fn print_inventory(entries: Vec<rigsapp_core::inventory::Entry>) {
    for entry in entries {
        println!(
            "  {}  {}  {}  {:?}  {}",
            entry.instance,
            entry.kind,
            entry.model.as_deref().unwrap_or("-"),
            entry.support,
            entry.name
        );
        if entry.verified {
            println!("    Checked on device");
        }
        if entry.collections > 0 {
            println!("    {} HID collection(s)", entry.collections);
        }
        for (feature, access) in entry.capabilities {
            println!("    {feature:?}  {access:?}");
        }
    }
}

pub fn list(all: bool) -> CliResult {
    let db = DeviceDb::builtin()?;
    if all { list_all(&db) } else { list_supported(&db) }
}

fn list_supported(db: &DeviceDb) -> CliResult {
    let listed = rigsapp_devices::open::list(db)?;
    let plugged = reachable_devices(&listed, db)?;
    for (spec, endpoint) in &plugged {
        let details = match endpoint {
            Endpoint::Hidpp(endpoint) => {
                let reports: Vec<&str> = [
                    (endpoint.short_path.is_some(), "short"),
                    (endpoint.long_path.is_some(), "long"),
                ]
                .into_iter()
                .filter_map(|(present, name)| present.then_some(name))
                .collect();
                format!(
                    "interface {} ({} reports)",
                    endpoint.interface_number,
                    reports.join(" + ")
                )
            }
            Endpoint::CorsairNxp(_) | Endpoint::CorsairLive(_) => crate::keyboard::collections(),
            Endpoint::Apex(endpoint) => crate::apex::collections(endpoint.interface_number),
            Endpoint::Streak(endpoint) => crate::fnatic::collections(endpoint),
            Endpoint::Rongyuan(place) => if place.behind_receiver() {
                "by its receiver"
            } else {
                "by its cable"
            }
            .to_owned(),
            Endpoint::Paired(paired) => format!(
                "slot {} of receiver {:04X}:{:04X}",
                paired.slot, paired.receiver.vendor_id, paired.receiver.product_id
            ),
        };
        println!(
            "{:<6}{}  {}  {}  {}  {details}",
            spec.id,
            spec.name,
            spec.usb_id(),
            spec.kind,
            spec.protocol
        );
    }
    if plugged.is_empty() {
        println!("No supported device found. `rigsapp-cli list --all` shows every HID collection.");
    }
    Ok(())
}

fn list_all(db: &DeviceDb) -> CliResult {
    let listed = HidList::all()?;
    let mut collections: Vec<&Collection> = listed.collections().collect();
    collections.sort_by_key(|info| {
        (
            info.vendor_id,
            info.product_id,
            info.interface_number,
            info.usage_page,
            info.usage,
        )
    });
    println!(
        "{:<11}{:<11}{:<7}{:<36}Known as",
        "USB ID", "Page:Usage", "Iface", "Product"
    );
    for info in collections {
        let known = db
            .find(info.vendor_id, info.product_id)
            .map_or("", |spec| spec.name.as_str());
        println!(
            "{:04X}:{:04X}  {:04X}:{:04X}  {:<7}{:<36}{known}",
            info.vendor_id,
            info.product_id,
            info.usage_page,
            info.usage,
            info.interface_number,
            info.product.as_deref().unwrap_or("-"),
        );
    }
    Ok(())
}

/// Prints the identity lines shared by `info` and `features`.
fn print_identity(device: &mut OpenDevice) -> CliResult {
    let protocol = device.hidpp.protocol_version()?;
    print_field("Device", &device.spec.name);
    let through = match device.hidpp.device_index() {
        DEVICE_INDEX_CORDED => String::new(),
        slot => format!(
            ", slot {slot} of receiver {:04X}:{:04X}",
            device.endpoint.vendor_id, device.endpoint.product_id
        ),
    };
    print_field(
        "USB ID",
        format!(
            "{} ({}{through}, HID++ on interface {})",
            device.spec.usb_id(),
            device.spec.kind,
            device.endpoint.interface_number
        ),
    );
    print_field("Protocol", format!("HID++ {protocol}"));
    if protocol.major < 2 {
        return Err("this device speaks HID++ 1.0, which Rigsapp does not support yet".into());
    }
    if let Some(name) = optional(device.hidpp.device_name())? {
        match optional(device.hidpp.device_type())? {
            Some(kind) => print_field("Name", format!("{name} ({kind})")),
            None => print_field("Name", name),
        }
    }
    Ok(())
}

pub fn info(device: &mut OpenDevice) -> CliResult {
    print_identity(device)?;
    if let Some(entities) = optional(device.hidpp.firmware_entities())? {
        // Some mice also list entities without a name or a version.
        let named = entities
            .iter()
            .filter(|entity| !entity.prefix.is_empty() || (entity.number, entity.revision, entity.build) != (0, 0, 0));
        for (position, entity) in named.enumerate() {
            let label = if position == 0 { "Firmware" } else { "" };
            let active = if entity.active { " (active)" } else { "" };
            print_field(label, format!("{}: {entity}{active}", entity.kind));
        }
    }
    if let Some(Some(unit_id)) = optional(device.hidpp.unit_id())? {
        print_field("Unit ID", unit_id);
    }
    print_onboard_status(&mut device.hidpp)?;
    Ok(())
}

pub fn features(device: &mut OpenDevice) -> CliResult {
    print_identity(device)?;
    let features = device.hidpp.features()?;
    println!();
    println!("{:<7}{:<8}{:<5}{:<40}Flags", "Index", "ID", "Ver", "Name");
    for feature in &features {
        println!(
            "0x{:02X}   0x{:04X}  {:<5}{:<40}{}",
            feature.index,
            feature.id,
            feature.version,
            feature.name().unwrap_or("?"),
            feature.flags
        );
    }
    println!("{} features (Root included)", features.len());
    Ok(())
}
