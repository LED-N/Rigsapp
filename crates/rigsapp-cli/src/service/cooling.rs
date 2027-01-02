//! `rigsapp-cli service cooling …`: fans, pumps and coolers, through the service, as the
//! interface shows them.

use std::error::Error;
use std::fmt::Display;
use std::thread;
use std::time::Duration;

use rigsapp_core::cooling::{Choice, Left, Mode, Place, Unit};
use rigsapp_ipc::{Client, CoolingDetails, FanHelper, ReplyBody, RequestBody};

use super::{connect, unexpected};
use crate::{CliResult, usage_error};

/// A fan takes a moment to reach its new speed.
const SETTLE: Duration = Duration::from_secs(4);
/// The service only measures when asked: the first answer may come before the first look.
const FIRST_LOOK: Duration = Duration::from_secs(3);

pub fn run(args: &[&str]) -> CliResult {
    let mut client = connect()?;
    match args {
        [] => {
            details(&mut client, RequestBody::Cooling)?;
            thread::sleep(FIRST_LOOK);
        }
        ["mark"] => {
            return match client.request(RequestBody::MarkCooling)? {
                ReplyBody::Done { .. } => Ok(()),
                other => Err(unexpected(&other)),
            };
        }
        ["undo"] => {
            details(&mut client, RequestBody::UndoCoolingChanges)?;
            thread::sleep(SETTLE);
        }
        ["set", fan, mode] => {
            let mode = parse_mode(mode)?;
            let now = details(&mut client, RequestBody::Cooling)?;
            let (unit, channel) = find(&now, fan)?;
            let before = now.choices.get(&unit).and_then(|fans| fans.get(&channel)).cloned();
            let choice = Choice {
                mode,
                ..before.unwrap_or_default()
            };
            details(&mut client, RequestBody::SetCooling { unit, channel, choice })?;
            thread::sleep(SETTLE);
        }
        _ => return Err(usage_error()),
    }
    print(&details(&mut client, RequestBody::Cooling)?);
    Ok(())
}

fn details(client: &mut Client, request: RequestBody) -> Result<CoolingDetails, Box<dyn Error>> {
    match client.request(request)? {
        ReplyBody::Cooling(details) => Ok(*details),
        ReplyBody::Error { message } => Err(message.into()),
        other => Err(unexpected(&other)),
    }
}

fn parse_mode(text: &str) -> Result<Mode, Box<dyn Error>> {
    Ok(match text {
        "own" => Mode::Own,
        "quiet" => Mode::Quiet,
        "balanced" => Mode::Balanced,
        "fast" => Mode::Fast,
        speed => match speed.trim_end_matches('%').parse() {
            Ok(speed @ 20..=100) => Mode::Fixed { speed },
            _ => return Err("own, quiet, balanced, fast, or a speed from 20 to 100 %".into()),
        },
    })
}

/// "2/1": the first fan of the second unit, as [`print`] numbers them.
fn find(details: &CoolingDetails, fan: &str) -> Result<(String, String), Box<dyn Error>> {
    let place = |text: &str| text.parse::<usize>().ok()?.checked_sub(1);
    let found = fan.split_once('/').and_then(|(unit, channel)| {
        let unit = details.units.get(place(unit)?)?;
        Some((unit.key.clone(), unit.channels.get(place(channel)?)?.id.clone()))
    });
    found.ok_or_else(|| format!("no fan {fan}: `rigsapp-cli service cooling` lists them (1/2: unit 1, fan 2)").into())
}

/// Wider than the other commands' labels: these are longer.
fn field(label: &str, value: impl Display) {
    println!("{label:<20}{value}");
}

fn degrees(celsius: Option<f32>) -> String {
    celsius.map_or_else(|| "not known".to_owned(), |celsius| format!("{celsius:.1} °C"))
}

fn print(details: &CoolingDetails) {
    field("Processor", degrees(details.processor_c));
    field("Graphics card", degrees(details.graphics_c));
    field("Motherboard", degrees(details.board_c));
    field("Memory", degrees(details.memory_c));
    field(
        "PC's own fans",
        match details.helper {
            FanHelper::Absent => "not turned on (Fans page of Rigsapp)",
            FanHelper::GraphicsOnly => "graphics card only",
            FanHelper::UnknownBoard => "this motherboard's chip is not known",
            FanHelper::Ready => "turned on",
            FanHelper::Outdated => "of another version: turn them on again in Rigsapp",
        },
    );
    if details.units.is_empty() {
        println!("No cooler, fan hub or fan Rigsapp can set.");
    }
    for (index, unit) in details.units.iter().enumerate() {
        print_unit(index + 1, unit, details);
    }
}

fn print_unit(number: usize, unit: &Unit, details: &CoolingDetails) {
    let place = match unit.place {
        Place::Usb => "USB",
        Place::Motherboard => "motherboard",
        Place::Graphics => "graphics card",
    };
    println!();
    println!("{number}. {} ({place})", unit.name);
    if let Some(liquid) = unit.liquid_c {
        field("  Liquid", degrees(Some(liquid)));
    }
    for (probe, celsius) in &unit.probes {
        field(&format!("  Probe {probe}"), degrees(Some(*celsius)));
    }
    if let Some(app) = &unit.vendor_app {
        field("  Left to", app);
    }
    if let Some(problem) = &unit.problem {
        field("  Problem", problem);
    }
    field(
        "  Without Rigsapp",
        match unit.left {
            Left::FollowsLiquid => "goes on following its liquid",
            Left::ItsOwn => "does what it did before",
            Left::ItsOwnUnlessKilled => "does what it did before; killed, keeps the last speed",
            Left::Steady => "turns at 60 %; killed, keeps the last speed",
        },
    );
    for (index, channel) in unit.channels.iter().enumerate() {
        let kind = if channel.pump { "Pump" } else { "Fan" };
        let mut text = channel
            .rpm
            .map_or_else(|| "speed not known".to_owned(), |rpm| format!("{rpm} rpm"));
        if let Some(speed) = channel.speed {
            text += &format!(", {speed} %");
        }
        if !channel.settable {
            text += ", read only";
        }
        if channel.stalled {
            text += ", stopped at the speed asked: given back";
        }
        if channel.unmoved {
            text += ", turns the same whatever its speed";
        }
        let choice = details.choices.get(&unit.key).and_then(|fans| fans.get(&channel.id));
        text += &format!(", {}", mode_text(choice.map_or(&Mode::Own, |choice| &choice.mode)));
        if let Some(name) = &channel.name {
            text += &format!(" [{name}]");
        }
        field(&format!("  {number}/{} {kind} {}", index + 1, channel.number), text);
    }
}

fn mode_text(mode: &Mode) -> String {
    match mode {
        Mode::Own => "own".to_owned(),
        Mode::Quiet => "quiet".to_owned(),
        Mode::Balanced => "balanced".to_owned(),
        Mode::Fast => "fast".to_owned(),
        Mode::Fixed { speed } => format!("always {speed} %"),
        Mode::Curve { points } => {
            let points: Vec<_> = points.iter().map(|(c, speed)| format!("{c} °C {speed} %")).collect();
            format!("curve: {}", points.join(", "))
        }
    }
}
