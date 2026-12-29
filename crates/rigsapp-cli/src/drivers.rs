//! `drivers`: the Windows driver of each device plugged in, and what Windows Update has for
//! this PC. Read only: installing is the window's (the user agrees there).

use rigsapp_devices::drivers::{self, DriverNode};

use crate::{CliResult, usage_error};

pub fn run(args: &[&str]) -> CliResult {
    match args {
        [] => list(),
        #[cfg(windows)]
        ["check"] => check(),
        _ => Err(usage_error()),
    }
}

fn date(days: Option<i32>) -> String {
    days.map_or_else(
        || "no date".to_owned(),
        |days| {
            let (year, month, day) = drivers::civil(days);
            format!("{year:04}-{month:02}-{day:02}")
        },
    )
}

fn list() -> CliResult {
    let nodes = drivers::nodes()?;
    let mut rows: Vec<String> = nodes
        .iter()
        // What people plug in, and the sound devices: not the PC's own parts.
        .filter(|node| {
            ["USB\\", "HID\\", "HDAUDIO\\"]
                .iter()
                .any(|bus| node.instance.starts_with(bus))
        })
        .filter_map(|node| {
            let driver = node.driver.as_ref()?;
            Some(format!(
                "{:<40} {} | {} {} ({}, {})",
                model(node),
                node.name,
                driver.provider.trim(),
                driver.version,
                date(driver.date),
                driver.inf
            ))
        })
        .collect();
    rows.sort();
    rows.dedup();
    for row in rows {
        println!("{row}");
    }
    Ok(())
}

/// Its bus and model, without the part that names one unit.
fn model(node: &DriverNode) -> &str {
    node.instance
        .rsplit_once('\\')
        .map_or(node.instance.as_str(), |(model, _)| model)
}

#[cfg(windows)]
fn check() -> CliResult {
    println!("Asking Windows Update (nothing is downloaded)…");
    let offers = drivers::search().map_err(|problem| problem.to_string())?;
    let nodes = drivers::nodes()?;
    println!("{} driver(s) offered for this PC:", offers.len());
    let everything: Vec<&DriverNode> = nodes.iter().collect();
    let kept = drivers::offers(&everything, &offers);
    for offer in &offers {
        let newer = kept.iter().any(|other| other.id == offer.id);
        println!(
            "  {} {} | {} | {}{}",
            if newer { "*" } else { " " },
            offer.title,
            offer.hardware_id,
            date(offer.date),
            if offer.licence { " | licence to accept" } else { "" }
        );
    }
    println!("* newer than the driver there: shown on the device's page, if it has one.");
    Ok(())
}
