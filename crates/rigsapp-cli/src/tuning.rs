//! `tuning`: what could be tuned in this PC, from `rigsapp_core::tuning`. Read only.

use rigsapp_core::tuning::{advise, examples, words};

use crate::{CliResult, usage_error};

pub fn run(args: &[&str]) -> CliResult {
    match args {
        ["examples"] => {
            for (name, pc) in examples::all() {
                println!("===== {name} (simulated)\n{}", words::page(&advise(&pc)));
            }
            Ok(())
        }
        [] => this_pc(None, None),
        ["watch", seconds] => this_pc(None, Some(seconds.parse()?)),
        [watts] => this_pc(Some(watts.parse()?), None),
        [watts, "watch", seconds] => this_pc(Some(watts.parse()?), Some(seconds.parse()?)),
        _ => Err(usage_error()),
    }
}

#[cfg(not(windows))]
fn this_pc(_supply: Option<u32>, _seconds: Option<u64>) -> CliResult {
    Err("only on Windows; `tuning examples` works everywhere".into())
}

#[cfg(windows)]
fn this_pc(supply: Option<u32>, seconds: Option<u64>) -> CliResult {
    let mut pc = rigsapp_devices::sensors::parts();
    pc.supply = supply;
    if let Some(seconds) = seconds {
        println!("Watching for {seconds} s: play now.");
        pc.in_game = watch(seconds);
    }
    println!("Processor: {}\nMotherboard: {}", pc.processor, pc.board);
    for card in &pc.cards {
        println!(
            "Card: {} | power {:?} | chip {:?} MHz | memory {:?} MT/s",
            card.name, card.power, card.core, card.memory
        );
    }
    for module in &pc.memory {
        println!(
            "Memory: DDR{} {} MiB {} | sold for {:?} | runs at {:?}",
            module.ddr,
            module.mib,
            module.part,
            module.sold_for(),
            module.runs_at()
        );
    }
    println!("In a game: {:?}\n\n{}", pc.in_game, words::page(&advise(&pc)));
    println!("Nothing was changed.");
    Ok(())
}

/// Of the card that works the most; the processor's temperature only when another program gives
/// it. The fans' helper knows it, but leaving it here would take the fans from Rigsapp's service.
#[cfg(windows)]
fn watch(seconds: u64) -> rigsapp_core::tuning::InGame {
    use rigsapp_devices::sensors::{Kind, Monitor};
    let mut monitor = Monitor::default();
    let (mut busy, mut card_c, mut processor_c) = (Vec::new(), None::<f32>, None::<f32>);
    for _ in 0..seconds.clamp(5, 3600) {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let now = monitor.sample();
        if let Some(card) = now.graphics.iter().max_by_key(|card| card.load) {
            busy.extend(card.load);
            card_c = warmest(card_c, card.temperature.map(|celsius| celsius as f32));
        }
        let read = (now.extra.iter())
            .filter(|sensor| sensor.kind == Kind::Temperature && sensor.name.to_uppercase().contains("CPU"))
            .map(|sensor| sensor.value as f32)
            .reduce(f32::max);
        processor_c = warmest(processor_c, read);
    }
    let average = (!busy.is_empty()).then(|| busy.iter().sum::<u32>() / busy.len() as u32);
    rigsapp_core::tuning::InGame {
        card_busy: average,
        card_c,
        processor_c,
    }
}

#[cfg(windows)]
fn warmest(past: Option<f32>, now: Option<f32>) -> Option<f32> {
    past.into_iter().chain(now).reduce(f32::max)
}
