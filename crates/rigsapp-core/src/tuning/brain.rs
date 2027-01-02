//! From the parts of a PC to what may be tuned in it. Each part is judged with the others.

use super::cards::{self, Model};
use super::memory::Module;
use super::processors::{self, Line, Processor};
use super::words::{Reason, Warning};
use super::{Advice, Balance, Card, Part, Pc, Plan, Setting, Verdict, What, board};
use crate::language::pick;

/// A card this warm in a game goes no faster; from [`CARD_WARM`], only half of the way.
const CARD_HOT: f32 = 83.0;
const CARD_WARM: f32 = 76.0;
/// Cool enough for a few more watts.
const CARD_COOL: f32 = 70.0;
const PROCESSOR_HOT: f32 = 88.0;
const PROCESSOR_WARM: f32 = 75.0;
/// The rest of the PC: motherboard, drives, fans, what is plugged in.
const THE_REST: u32 = 75;

/// What the parts tell each other.
struct Whole<'a> {
    pc: &'a Pc,
    processor: processors::Found,
    balance: Balance,
    supply_needed: Option<u32>,
}

impl Whole<'_> {
    fn desktop(&self) -> Option<Processor> {
        match self.processor {
            processors::Found::Desktop(processor) => Some(processor),
            _ => None,
        }
    }

    fn processor_is_hot(&self) -> Option<u32> {
        degrees(self.pc.in_game.processor_c.filter(|celsius| *celsius >= PROCESSOR_HOT))
    }

    /// The power supply's watts and those it should have, when it is too small.
    fn supply_too_small(&self) -> Option<(u32, u32)> {
        let (has, needs) = (self.pc.supply?, self.supply_needed?);
        (has < needs).then_some((has, needs))
    }
}

fn degrees(celsius: Option<f32>) -> Option<u32> {
    celsius.map(|celsius| celsius.round() as u32)
}

pub fn advise(pc: &Pc) -> Plan {
    let processor = processors::find(&pc.processor);
    let seen: Vec<(&Card, cards::Found)> = pc
        .cards
        .iter()
        .map(|card| (card, cards::find(&card.name)))
        .filter(|(_, found)| *found != cards::Found::Integrated)
        .collect();
    let laptop = pc.laptop == Some(true)
        || pc.laptop.is_none()
            && (processor == processors::Found::Laptop || seen.iter().any(|(_, found)| *found == cards::Found::Laptop));
    let whole = Whole {
        pc,
        processor,
        balance: balance(pc.in_game.card_busy),
        supply_needed: supply_needed(processor, &seen),
    };
    let mut advice = Vec::new();
    if laptop {
        for (part, name) in [(Part::Card, seen.first().map(|(card, _)| card.name.as_str()))]
            .into_iter()
            .chain([(Part::Processor, Some(pc.processor.as_str()))])
        {
            if let Some(name) = name.filter(|name| !name.is_empty()) {
                advice.push(leave(part, name, Reason::Laptop));
            }
        }
        return Plan {
            balance: whole.balance,
            supply_needed: None,
            advice,
        };
    }
    advice.extend(memory(&whole));
    // What was measured is about the card the games use: one among several is not known.
    let several = seen.len() > 1;
    advice.extend(seen.iter().map(|(seen, found)| card(&whole, seen, *found, several)));
    if !pc.processor.is_empty() {
        advice.push(processor_advice(&whole));
    }
    // What holds the games back comes first; the memory before everything: it is the speed that
    // was paid for, and the rest must be tested with it. What needs nothing goes last.
    advice.sort_by_key(|advice| {
        let first = match advice.part {
            Part::Memory => 0,
            Part::Processor if whole.balance == Balance::Processor => 1,
            Part::Card => 2,
            Part::Processor => 3,
        };
        (advice.settings.is_empty(), first)
    });
    Plan {
        balance: whole.balance,
        supply_needed: whole.supply_needed,
        advice,
    }
}

fn balance(card_busy: Option<u32>) -> Balance {
    match card_busy {
        None => Balance::NotMeasured,
        Some(95..) => Balance::Card,
        Some(80..) => Balance::Even,
        Some(_) => Balance::Processor,
    }
}

/// With a third more than what the parts draw at their most, rounded up to what is sold.
fn supply_needed(processor: processors::Found, cards: &[(&Card, cards::Found)]) -> Option<u32> {
    let processors::Found::Desktop(processor) = processor else {
        return None;
    };
    let mut watts = processor.watts + THE_REST;
    for (card, found) in cards {
        let cards::Found::Model(model) = found else {
            return None;
        };
        watts += card.power.map_or(model.watts, |power| power.usual.max(model.watts));
    }
    Some((watts * 4).div_ceil(3).next_multiple_of(50))
}

fn leave(part: Part, name: &str, reason: Reason) -> Advice {
    Advice {
        part,
        name: name.to_owned(),
        verdict: Verdict::Leave,
        settings: Vec::new(),
        reasons: vec![reason],
        warnings: Vec::new(),
    }
}

fn unknown(part: Part, name: &str) -> Advice {
    Advice {
        verdict: Verdict::Unknown,
        ..leave(part, name, Reason::NotKnown)
    }
}

fn card(whole: &Whole, card: &Card, found: cards::Found, several: bool) -> Advice {
    let model = match found {
        cards::Found::Model(model) => model,
        cards::Found::Workstation => return leave(Part::Card, &card.name, Reason::ForWork),
        // An outside card box, or a wrong guess: its maker's limits stay.
        cards::Found::Laptop => return leave(Part::Card, &card.name, Reason::Laptop),
        cards::Found::Integrated | cards::Found::Unknown => return unknown(Part::Card, &card.name),
    };
    let measured = |value: Option<f32>| value.filter(|_| !several);
    let busy = whole.pc.in_game.card_busy.filter(|_| !several);
    let celsius = measured(whole.pc.in_game.card_c);
    let mut advice = Advice {
        part: Part::Card,
        name: card.name.clone(),
        verdict: Verdict::Leave,
        settings: Vec::new(),
        reasons: Vec::new(),
        warnings: Vec::new(),
    };
    if model.strains_its_plug() {
        advice.warnings.push(Warning::CheckThePlug);
    }

    // What forbids going faster; less power is then the only thing worth it.
    let too_small = whole.supply_too_small();
    if let Some((has, needs)) = too_small {
        advice.reasons.push(Reason::SupplyTooSmall { has, needs });
    }
    let hot = degrees(celsius.filter(|celsius| *celsius >= CARD_HOT));
    if let Some(celsius) = hot {
        advice.reasons.push(Reason::CardHot { celsius });
        advice.warnings.push(Warning::CleanFirst);
    }
    if hot.is_some() || too_small.is_some() {
        calmer(&mut advice, card);
        return advice;
    }
    if let Some(busy) = busy.filter(|_| whole.balance == Balance::Processor) {
        advice.reasons.push(Reason::CardWaits { busy });
        return advice;
    }
    faster(whole, card, &model, celsius, &mut advice);
    advice
}

/// 15 % less power, within what the card allows.
fn calmer(advice: &mut Advice, card: &Card) {
    let Some(power) = card.power else { return };
    let to = (power.usual * 85 / 100).max(power.least);
    if to < power.usual {
        advice.verdict = Verdict::Calmer;
        advice.reasons.push(Reason::LessPower);
        advice.settings.push(Setting {
            what: What::CardPower,
            from: Some(power.usual as i32),
            to: to as i32,
        });
    }
}

fn faster(whole: &Whole, card: &Card, model: &Model, celsius: Option<f32>, advice: &mut Advice) {
    let reach = model.reach();
    if reach == cards::Reach::default() {
        advice.reasons.push(Reason::OldCard);
        return;
    }
    // In percent of what its family is taken to.
    let mut share = 100;
    if let Some(celsius) = degrees(celsius.filter(|celsius| *celsius >= CARD_WARM)) {
        share = 50;
        advice.reasons.push(Reason::CardWarm { celsius });
    }
    if let Some(celsius) = whole.processor_is_hot() {
        share = share.min(50);
        advice.reasons.push(Reason::HotNeighbour { celsius });
    }
    if celsius.is_none() {
        share = share.min(50);
        advice.warnings.push(Warning::MeasureFirst);
    }
    // A card sold with more power than its maker's own was made faster in the factory too.
    if card.power.is_some_and(|power| power.usual * 100 > model.watts * 106) {
        share = share * 2 / 3;
        advice.reasons.push(Reason::AlreadyPushed);
    }

    let mut refused = false;
    let mut add = |what: What, wanted: i32, size: i32, range: Option<(i32, i32)>| {
        // Rounded towards what it is now.
        let mut to = wanted * share / 100 / size * size;
        if let Some((least, most)) = range {
            refused |= wanted != 0 && most <= 0 && least >= 0;
            to = to.clamp(least.min(0), most.max(0));
        }
        if to != 0 {
            advice.settings.push(Setting {
                what,
                from: Some(0),
                to,
            });
        }
    };
    add(What::CardVoltage, reach.voltage, 5, None);
    add(What::CardCore, reach.core, 5, card.core);
    add(What::CardMemory, reach.memory, 50, card.memory);
    if advice.settings.is_empty() {
        advice.reasons.push(if refused {
            Reason::CardRefuses
        } else {
            Reason::AlreadyPushed
        });
        advice.warnings.retain(|warning| *warning == Warning::CheckThePlug);
        advice.reasons.dedup();
        return;
    }
    advice.verdict = Verdict::Faster;
    let why = if reach.voltage < 0 {
        Reason::LowerVoltage
    } else {
        Reason::SmallRaise
    };
    advice.reasons.insert(0, why);

    // More watts only when everything says yes.
    let cool = celsius.is_some_and(|celsius| celsius < CARD_COOL) && whole.processor_is_hot().is_none();
    let strong = whole
        .pc
        .supply
        .zip(whole.supply_needed)
        .is_some_and(|(has, needs)| has >= needs + 50);
    if let Some(power) = card.power
        && cool
        && strong
        && share == 100
        && !model.strains_its_plug()
    {
        let to = (power.usual * 105 / 100).min(power.most);
        if to > power.usual {
            advice.reasons.push(Reason::PowerRoom);
            advice.settings.push(Setting {
                what: What::CardPower,
                from: Some(power.usual as i32),
                to: to as i32,
            });
        }
    }

    advice.warnings.push(Warning::MayCrash);
    if advice.settings.iter().any(|setting| setting.what == What::CardMemory) {
        advice.warnings.push(Warning::ErrorsHidden);
    }
    if card.core.is_none() && model.family.maker() == cards::Maker::Nvidia {
        advice.warnings.push(Warning::LimitsNotRead);
    }
    if whole.pc.supply.is_none()
        && let Some(needs) = whole.supply_needed
    {
        advice.warnings.push(Warning::SupplyNotKnown { needs });
    }
    advice.warnings.push(Warning::Warranty);
}

fn memory(whole: &Whole) -> Option<Advice> {
    let modules = &whole.pc.memory;
    let first = modules.first()?;
    let runs = modules.iter().filter_map(Module::runs_at).min();
    let gigas = modules.iter().map(|module| module.mib).sum::<u32>() / 1024;
    let name = format!("{} × DDR{}, {gigas} {}", modules.len(), first.ddr, pick("GB", "Go"));
    let nothing = |reason| Some(leave(Part::Memory, &name, reason));
    let Some(processor) = whole.desktop() else {
        return Some(unknown(Part::Memory, &name));
    };
    let (Some(official), Some(easy), Some(runs)) =
        (processor.official(first.ddr), processor.comfortable(first.ddr), runs)
    else {
        return Some(unknown(Part::Memory, &name));
    };
    if first.ddr == 5 && modules.len() > 2 {
        return nothing(Reason::FourModules);
    }
    let sold: Option<Vec<u32>> = modules.iter().map(Module::sold_for).collect();
    let Some(sold) = sold.and_then(|sold| sold.into_iter().min()) else {
        // Past the official speed, its profile is already on.
        let reason = if runs > official {
            Reason::AtItsSpeed { runs }
        } else {
            Reason::ReadTheLabel
        };
        let mut advice = nothing(reason)?;
        if reason == Reason::ReadTheLabel {
            advice.verdict = Verdict::Unknown;
        }
        return Some(advice);
    };
    let free = board::frees_memory(&whole.pc.board, Some(&processor));
    let board_most = if free == Some(false) { official } else { u32::MAX };
    let to = sold.min(easy).min(board_most);
    // Some count 2666, others 2667.
    if runs + 5 >= to {
        let mut advice = nothing(Reason::AtItsSpeed { runs })?;
        if board_most < sold.min(easy) {
            advice.reasons = vec![Reason::BoardHoldsMemory { most: official }];
        }
        if modules.len() == 1 {
            advice.reasons.push(Reason::OneModule);
        }
        return Some(advice);
    }
    let mut advice = Advice {
        verdict: Verdict::InBios,
        settings: vec![Setting {
            what: What::MemorySpeed,
            from: Some(runs as i32),
            to: to as i32,
        }],
        ..nothing(Reason::BelowItsSpeed { runs, sold })?
    };
    if to == official && board_most < sold.min(easy) {
        advice.reasons.push(Reason::BoardHoldsMemory { most: official });
    } else if to < sold {
        advice.reasons.push(Reason::EasierSpeed { sold, easy });
    }
    if modules.len() == 1 {
        advice.reasons.push(Reason::OneModule);
    }
    if matches!(processor.line, Line::Zen4 | Line::Zen5) {
        advice.warnings.push(Warning::UpdateBiosFirst);
    }
    advice.warnings.push(Warning::DiskKey);
    advice.warnings.push(Warning::MayNotStart);
    if modules.iter().any(|module| module.part.trim() != first.part.trim()) {
        advice.warnings.push(Warning::MixedModules);
    }
    if free.is_none() {
        advice.warnings.push(Warning::BoardNotKnown);
    }
    if to > official {
        advice.warnings.push(Warning::Warranty);
    }
    Some(advice)
}

fn processor_advice(whole: &Whole) -> Advice {
    let name = whole.pc.processor.trim();
    let processor = match whole.processor {
        processors::Found::Desktop(processor) => processor,
        processors::Found::Laptop => return leave(Part::Processor, name, Reason::Laptop),
        processors::Found::Unknown => return unknown(Part::Processor, name),
    };
    let nothing = |reason| leave(Part::Processor, name, reason);
    // Known to fail: said before anything else, and nothing can change it.
    if processor.wears_out() {
        let mut advice = nothing(Reason::WearsOut);
        advice.warnings.push(Warning::UpdateAgainstWear);
        advice.warnings.push(Warning::NeverRaiseVoltage);
        if let Some(celsius) = whole.processor_is_hot() {
            advice.reasons.push(Reason::ProcessorHot { celsius });
            advice.warnings.push(Warning::CleanFirst);
        }
        return advice;
    }
    if let Some(celsius) = whole.processor_is_hot()
        && !processor.has_curve()
    {
        let mut advice = nothing(Reason::ProcessorHot { celsius });
        advice.warnings.push(Warning::CleanFirst);
        return advice;
    }
    if processor.stacked && !processor.has_curve() {
        return nothing(Reason::CacheFearsHeat);
    }
    if !processor.unlocked {
        return nothing(Reason::Locked);
    }
    if processor.pushed {
        return nothing(Reason::PushedByMaker);
    }
    let chipset = board::chipset(&whole.pc.board);
    if let Some(chipset) = chipset.filter(|chipset| !chipset.processor) {
        return nothing(Reason::BoardLocksProcessor { chipset: chipset.name });
    }
    let mut advice = if processor.is_intel() {
        intel(whole, &processor, nothing)
    } else if processor.has_curve() {
        curve(whole, nothing)
    } else {
        nothing(Reason::SetsItself)
    };
    if !advice.settings.is_empty() && chipset.is_none() {
        advice.warnings.push(Warning::BoardNotKnown);
    }
    advice
}

fn intel(whole: &Whole, processor: &Processor, nothing: impl Fn(Reason) -> Advice) -> Advice {
    if !matches!(processor.line, Line::Core(_)) {
        return nothing(Reason::MakersOwnBoost);
    }
    if let Some((has, needs)) = whole.supply_too_small() {
        return nothing(Reason::SupplyTooSmall { has, needs });
    }
    if whole.balance == Balance::Card {
        return nothing(Reason::CardIsTheLimit);
    }
    let celsius = whole.pc.in_game.processor_c;
    // Cool, and not one of the last, that leave almost nothing in reserve.
    let all = celsius.is_some_and(|celsius| celsius < PROCESSOR_WARM) && processor.line != Line::Core(12);
    let mut warnings = vec![Warning::NeverRaiseVoltage];
    if celsius.is_none() {
        warnings.push(Warning::MeasureFirst);
    }
    warnings.extend([
        Warning::MayCrash,
        Warning::DiskKey,
        Warning::AntiCheat,
        Warning::Warranty,
    ]);
    Advice {
        verdict: Verdict::NeedsDriver,
        settings: vec![Setting {
            what: What::AllCores,
            from: Some(0),
            to: if all { 200 } else { 100 },
        }],
        warnings,
        ..nothing(Reason::AllCoresTogether)
    }
}

/// Worth it even for a hot processor, or when the card is the limit: it only takes heat away.
fn curve(whole: &Whole, nothing: impl Fn(Reason) -> Advice) -> Advice {
    let mut advice = Advice {
        verdict: Verdict::NeedsDriver,
        settings: vec![Setting {
            what: What::Curve,
            from: Some(0),
            to: -10,
        }],
        warnings: vec![
            Warning::UpdateBiosFirst,
            Warning::NeverRaiseVoltage,
            Warning::DiskKey,
            Warning::CrashAtRest,
            Warning::AntiCheat,
            Warning::Warranty,
        ],
        ..nothing(Reason::OwnCurve)
    };
    if let Some(celsius) = whole.processor_is_hot() {
        advice.reasons.push(Reason::ProcessorHot { celsius });
        advice.warnings.push(Warning::CleanFirst);
    }
    advice
}

#[cfg(test)]
mod tests;
