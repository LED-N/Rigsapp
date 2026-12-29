//! `battery`: the battery of the wireless devices plugged in, and `--report`, everything found
//! raw, for a friend to send when a device is not read right. The work is in
//! `rigsapp_devices::battery`; reads only.
//!
//! When the service runs, `battery` asks it: it listens to the devices, and knows what an
//! asleep one said last. `--report` always reads here: it wants everything, raw.

use std::time::Duration;

use rigsapp_devices::battery::{
    self, DongleCollection, HYPERX, Power, Scanned, ScannedDongle, Via, Wireless, report_hex,
};
use rigsapp_hid::logitech_hidpp20::{BatteryReading, Found, FoundState, Survey, feature_name};
use rigsapp_ipc::{Battery, Charge, ReplyBody, RequestBody};

use crate::CliResult;
use crate::service;

/// How long the service may take: it reads each connected device again.
const SERVICE_TIME: Duration = Duration::from_secs(30);

pub fn run(report: bool) -> CliResult {
    if !report && let Some(mut client) = service::running()? {
        return match client.request_waiting(RequestBody::Batteries, SERVICE_TIME)? {
            ReplyBody::Batteries { batteries } => {
                print_from_service(&batteries);
                Ok(())
            }
            ReplyBody::Error { message } => Err(message.into()),
            other => Err(format!("unexpected answer from the service: {other:?}").into()),
        };
    }
    let scanned = battery::scan(report)?;
    let (dongles, collections) = battery::scan_hyperx()?;
    if report {
        print_report(&scanned);
        print_hyperx_report(&dongles, &collections);
    } else {
        let mut devices = battery::wireless(&scanned);
        devices.extend(battery::dongle_wireless(&dongles));
        devices.extend(battery::snapshot(true).into_iter().map(|b| Wireless {
            power: b.status.map_or(Power::NoAnswer, Power::Battery),
            kind: b.kind(),
            name: b.name,
            via: b.via,
        }));
        print_list(&devices, &scanned);
    }
    Ok(())
}

/// What is found when nothing is: which devices Rigsapp knows how to read.
const NONE_FOUND: &str = "No wireless battery found (Logitech HID++, HyperX Cloud III or Cloud Alpha Wireless, Keychron 8K, Attack Shark X3 Pro or connected Bluetooth devices with a Windows battery level).";

fn print_list(devices: &[Wireless], scanned: &[Scanned]) {
    if devices.is_empty() {
        println!("{NONE_FOUND}");
    }
    let rows: Vec<[String; 4]> = devices
        .iter()
        .map(|device| {
            [
                device.name.clone(),
                device.kind.map(|kind| kind.to_string()).unwrap_or_default(),
                match (&device.via, &device.power) {
                    (Via::Bluetooth, Power::Battery(s)) => s.level.to_string(),
                    _ => power_text(&device.power),
                },
                via_text(&device.via),
            ]
        })
        .collect();
    let width = |column: usize| rows.iter().map(|row| row[column].chars().count()).max().unwrap_or(0) + 2;
    let (name_width, kind_width, power_width) = (width(0), width(1), width(2));
    for [name, kind, power, via] in &rows {
        println!("{name:<name_width$}{kind:<kind_width$}{power:<power_width$}{via}");
    }
    if devices.iter().any(|device| device.power == Power::NoAnswer) {
        println!();
        println!("A device that does not answer is asleep, switched off or out of range: move it, then try again.");
    }
    let unreadable = scanned.iter().filter(|endpoint| endpoint.survey.is_err()).count();
    if unreadable > 0 {
        println!();
        println!("{unreadable} Logitech endpoint(s) could not be read: `rigsapp-cli battery --report` says why.");
    }
}

/// What the service knows, read again for the connected devices.
fn print_from_service(batteries: &[Battery]) {
    if batteries.is_empty() {
        println!("{NONE_FOUND}");
        return;
    }
    let rows: Vec<[String; 4]> = batteries
        .iter()
        .map(|battery| {
            [
                battery.name.clone(),
                battery.kind.clone().unwrap_or_default(),
                battery_text(battery),
                battery.via.clone(),
            ]
        })
        .collect();
    let width = |column: usize| rows.iter().map(|row| row[column].chars().count()).max().unwrap_or(0) + 2;
    let (name_width, kind_width, power_width) = (width(0), width(1), width(2));
    for [name, kind, power, via] in &rows {
        println!("{name:<name_width$}{kind:<kind_width$}{power:<power_width$}{via}");
    }
    println!();
    println!("Read by the service: it listens to the devices, and shows what an asleep one said last.");
}

/// A battery as the service tells it: "87%, discharging", "asleep… (last: 64%)".
pub(crate) fn battery_text(battery: &Battery) -> String {
    let level = match (battery.percent, &battery.coarse) {
        (Some(percent), _) if battery.estimated => Some(format!("{percent}% (estimated)")),
        (Some(percent), _) => Some(format!("{percent}%")),
        (None, Some(coarse)) => Some(coarse.clone()),
        (None, None) => None,
    };
    if !battery.connected {
        return match level {
            Some(level) => format!("asleep, off or out of range (last: {level})"),
            None => "asleep, off or out of range".to_owned(),
        };
    }
    let charge = match battery.charging {
        Charge::Discharging => Some("discharging"),
        Charge::Charging => Some("charging"),
        Charge::ChargingSlowly => Some("charging slowly"),
        Charge::Full => Some("full"),
        Charge::Error => Some("charging error"),
        Charge::Unknown => None,
    };
    match (level, charge) {
        (Some(level), Some(charge)) => format!("{level}, {charge}"),
        (Some(level), None) => level,
        (None, _) => "not read yet".to_owned(),
    }
}

fn power_text(power: &Power) -> String {
    match power {
        Power::Battery(status) => status.to_string(),
        Power::HeadsetOff => "switched off".to_owned(),
        Power::NoAnswer => "no answer".to_owned(),
        Power::Failed(error) => format!("not read: {error}"),
    }
}

fn via_text(via: &Via) -> String {
    match via {
        Via::Bluetooth => "Bluetooth".to_owned(),
        Via::Rongyuan
        | Via::Lightspeed
        | Via::Razer { .. }
        | Via::Corsair { .. }
        | Via::SteelSeries { .. }
        | Via::HyperX { .. }
        | Via::Small { .. } => "2.4 GHz".to_owned(),
        Via::Keychron { receiver } => if *receiver { "2.4 GHz" } else { "USB" }.to_owned(),
        Via::Direct { product } => format!("plugged in ({product})"),
        Via::Receiver { product, slot } => format!("{product}, slot {slot}"),
    }
}

/// Everything found, raw: meant to be copied and sent as it is.
fn print_report(scanned: &[Scanned]) {
    println!("Rigsapp {} battery report", env!("CARGO_PKG_VERSION"));
    if scanned.is_empty() {
        println!("No Logitech HID++ endpoint found.");
    }
    for endpoint in scanned {
        println!();
        println!(
            "{:04X}:{:04X} interface {}  \"{}\"",
            endpoint.vendor_id,
            endpoint.product_id,
            endpoint.interface_number,
            endpoint.product.as_deref().unwrap_or("?")
        );
        match &endpoint.survey {
            Err(error) => println!("  not read: {error}"),
            Ok(Survey::Direct(found)) => {
                println!("  plugged in directly");
                print_found("  ", found);
            }
            Ok(Survey::Receiver(slots)) => {
                println!("  receiver: {} device(s) paired", slots.len());
                for found in slots {
                    print_found("  ", found);
                }
            }
        }
    }
}

/// The HyperX dongles, raw: the collection used, each reply, and every collection of the known
/// dongles (the one Rigsapp needs may be missing).
fn print_hyperx_report(dongles: &[ScannedDongle], collections: &[DongleCollection]) {
    println!();
    if collections.is_empty() {
        println!("No HyperX dongle found.");
        return;
    }
    for dongle in dongles {
        println!(
            "{HYPERX:04X}:{:04X}  \"{}\"",
            dongle.product_id,
            dongle.product.as_deref().unwrap_or("?")
        );
        let way = match (dongle.by_feature, dongle.by_control) {
            (true, _) => ", as feature reports",
            (_, true) => ", through the control channel (its output reports hang)",
            _ => "",
        };
        println!(
            "  HyperX dongle of a {}, requests to {}{way}",
            dongle.name, dongle.usage
        );
        for reply in &dongle.replies {
            println!("  reply: {}", report_hex(reply));
        }
        let headset = match &dongle.reading {
            Ok(BatteryReading::Status(status)) => format!("{status}, raw {:02X?}", status.raw),
            Ok(BatteryReading::HeadsetOff) => "switched off or out of range".to_owned(),
            Ok(BatteryReading::NoBattery) => "no battery".to_owned(),
            Err(error) => format!("error {error}"),
        };
        println!("  headset: {headset}");
    }
    if dongles.is_empty() {
        println!("HyperX dongle found, but without the collection Rigsapp reads (vendor page, interface 3).");
    }
    println!("HyperX dongle collections:");
    for collection in collections {
        println!(
            "  {HYPERX:04X}:{:04X} interface {} usage {:04X}:{:04X}  \"{}\"  {}",
            collection.product_id,
            collection.interface_number,
            collection.usage_page,
            collection.usage,
            collection.product.as_deref().unwrap_or("?"),
            collection.path
        );
    }
}

fn print_found(indent: &str, found: &Found) {
    let place = if found.device_index == 0xFF {
        "device".to_owned()
    } else {
        format!("slot {}", found.device_index)
    };
    match &found.state {
        FoundState::NoAnswer => println!("{indent}{place}: no answer (asleep, switched off or out of range)"),
        FoundState::Hidpp10 => println!("{indent}{place}: HID++ 1.0 device, not read"),
        FoundState::Failed(error) => println!("{indent}{place}: error {error}"),
        FoundState::Answered {
            protocol,
            name,
            kind,
            battery,
            features,
            ..
        } => {
            println!(
                "{indent}{place}: HID++ {protocol}, \"{}\", {}",
                name.as_deref().unwrap_or("no name"),
                kind.map_or_else(|| "type unknown".to_owned(), |kind| kind.to_string())
            );
            let battery = match battery {
                Ok(BatteryReading::Status(status)) => format!(
                    "0x{:04X} {}, raw {:02X?}: {status}",
                    status.feature,
                    feature_name(status.feature).unwrap_or("?"),
                    status.raw
                ),
                Ok(BatteryReading::HeadsetOff) => "0x1F20, headset switched off".to_owned(),
                Ok(BatteryReading::NoBattery) => "none".to_owned(),
                Err(error) => format!("error {error}"),
            };
            println!("{indent}  battery: {battery}");
            match features {
                Some(Ok(features)) => {
                    let list: Vec<String> = features
                        .iter()
                        .map(|feature| format!("{:04X}v{}", feature.id, feature.version))
                        .collect();
                    println!("{indent}  features: {}", list.join(" "));
                }
                Some(Err(error)) => println!("{indent}  features: error {error}"),
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn battery(connected: bool, percent: Option<u8>, charging: Charge) -> Battery {
        Battery {
            name: "G502 X LIGHTSPEED".to_owned(),
            kind: Some("mouse".to_owned()),
            via: "USB Receiver, slot 1".to_owned(),
            twin: false,
            connected,
            percent,
            estimated: false,
            coarse: None,
            charging,
        }
    }

    #[test]
    fn tells_what_the_service_knows() {
        assert_eq!(
            battery_text(&battery(true, Some(87), Charge::Discharging)),
            "87%, discharging"
        );
        assert_eq!(
            battery_text(&battery(false, Some(64), Charge::Discharging)),
            "asleep, off or out of range (last: 64%)"
        );
        assert_eq!(battery_text(&battery(true, None, Charge::Unknown)), "not read yet");
        let coarse = Battery {
            coarse: Some("good".to_owned()),
            ..battery(true, None, Charge::Full)
        };
        assert_eq!(battery_text(&coarse), "good, full");
        let estimated = Battery {
            estimated: true,
            ..battery(true, Some(54), Charge::ChargingSlowly)
        };
        assert_eq!(battery_text(&estimated), "54% (estimated), charging slowly");
    }
}
