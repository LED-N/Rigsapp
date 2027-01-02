use super::super::words::Weight;
use super::super::{InGame, Power, examples};
use super::*;

fn example(name: &str) -> Pc {
    let found = examples::all().into_iter().find(|(known, _)| *known == name);
    found.unwrap().1
}

fn about(plan: &Plan, part: Part) -> &Advice {
    plan.advice.iter().find(|advice| advice.part == part).unwrap()
}

fn to(advice: &Advice, what: What) -> Option<i32> {
    let found = advice.settings.iter().find(|setting| setting.what == what);
    found.map(|setting| setting.to)
}

#[test]
fn an_older_intel_pc_starts_with_its_memory_then_goes_half_way() {
    let plan = advise(&example("older-intel"));
    assert_eq!(plan.balance, Balance::NotMeasured);
    let order: Vec<Part> = plan.advice.iter().map(|advice| advice.part).collect();
    assert_eq!(order, [Part::Memory, Part::Card, Part::Processor]);
    let memory = about(&plan, Part::Memory);
    assert_eq!(
        (memory.verdict, to(memory, What::MemorySpeed)),
        (Verdict::InBios, Some(3200))
    );
    let card = about(&plan, Part::Card);
    assert_eq!(card.verdict, Verdict::Faster);
    assert_eq!(to(card, What::CardCore), Some(20));
    assert_eq!(to(card, What::CardMemory), Some(250));
    assert_eq!(to(card, What::CardPower), None);
    assert!(card.warnings.contains(&Warning::MeasureFirst));
    let processor = about(&plan, Part::Processor);
    assert_eq!(to(processor, What::AllCores), Some(100));
    assert!(processor.warnings.contains(&Warning::AntiCheat));
}

#[test]
fn a_game_that_was_measured_opens_the_rest_of_the_way() {
    let mut pc = example("older-intel");
    pc.in_game = InGame {
        card_busy: Some(88),
        card_c: Some(66.0),
        processor_c: Some(68.0),
    };
    pc.supply = Some(750);
    let plan = advise(&pc);
    let card = about(&plan, Part::Card);
    assert_eq!(to(card, What::CardCore), Some(45));
    assert_eq!(to(card, What::CardPower), Some(231));
    assert_eq!(to(about(&plan, Part::Processor), What::AllCores), Some(200));

    // The same PC with a hot processor: the card goes less far, the processor is cooled first.
    pc.in_game.processor_c = Some(92.0);
    let plan = advise(&pc);
    let card = about(&plan, Part::Card);
    assert_eq!(to(card, What::CardCore), Some(20));
    assert_eq!(to(card, What::CardPower), None);
    assert!(card.reasons.contains(&Reason::HotNeighbour { celsius: 92 }));
    let processor = about(&plan, Part::Processor);
    assert!(processor.settings.is_empty() && processor.warnings.contains(&Warning::CleanFirst));
}

#[test]
fn recent_ryzen_and_radeon_only_get_less_voltage() {
    let plan = advise(&example("recent-amd"));
    assert_eq!(to(about(&plan, Part::Memory), What::MemorySpeed), Some(6000));
    assert!(about(&plan, Part::Memory).warnings.contains(&Warning::UpdateBiosFirst));
    let card = about(&plan, Part::Card);
    assert_eq!(
        (to(card, What::CardVoltage), to(card, What::CardCore)),
        (Some(-40), None)
    );
    assert_eq!(to(about(&plan, Part::Processor), What::Curve), Some(-10));
}

#[test]
fn processors_known_to_wear_out_are_never_pushed() {
    for name in [
        "Intel(R) Core(TM) i9-14900K",
        "13th Gen Intel(R) Core(TM) i5-13600K",
        "13th Gen Intel(R) Core(TM) i7-13700",
    ] {
        let mut pc = example("recent-intel");
        pc.processor = name.to_owned();
        for celsius in [None, Some(50.0), Some(97.0)] {
            pc.in_game.processor_c = celsius;
            let plan = advise(&pc);
            let processor = about(&plan, Part::Processor);
            assert!(processor.settings.is_empty(), "{name}");
            assert_eq!(processor.reasons[0], Reason::WearsOut);
            assert!(processor.warnings.contains(&Warning::UpdateAgainstWear));
        }
    }
}

#[test]
fn a_hot_card_or_a_small_supply_only_gets_less_power() {
    let plan = advise(&example("hot-card"));
    let card = about(&plan, Part::Card);
    assert_eq!((card.verdict, to(card, What::CardPower)), (Verdict::Calmer, Some(272)));
    assert_eq!(card.settings.len(), 1);
    let processor = about(&plan, Part::Processor);
    assert_eq!(processor.reasons, [Reason::CacheFearsHeat]);

    let plan = advise(&example("small-supply"));
    assert_eq!(plan.supply_needed, Some(600));
    let card = about(&plan, Part::Card);
    assert_eq!((card.verdict, card.settings.len()), (Verdict::Calmer, 1));
    let memory = about(&plan, Part::Memory);
    assert_eq!(to(memory, What::MemorySpeed), Some(3200));
    assert!(memory.reasons.contains(&Reason::OneModule));
    assert_eq!(about(&plan, Part::Processor).reasons, [Reason::Locked]);
}

#[test]
fn a_card_that_waits_is_left_alone() {
    let plan = advise(&example("card-that-waits"));
    assert_eq!(plan.balance, Balance::Processor);
    let card = about(&plan, Part::Card);
    assert!(card.settings.is_empty() && card.reasons == [Reason::CardWaits { busy: 61 }]);
    assert_eq!(plan.advice[0].part, Part::Memory);
    assert_eq!(to(&plan.advice[0], What::MemorySpeed), Some(3000));
}

#[test]
fn the_plug_that_melts_is_always_mentioned_and_never_gets_more_power() {
    let mut pc = example("recent-intel");
    pc.cards[0].name = "NVIDIA GeForce RTX 5090".to_owned();
    pc.cards[0].power = Some(Power {
        least: 400,
        usual: 575,
        most: 600,
    });
    pc.supply = Some(1600);
    for celsius in [None, Some(50.0), Some(90.0)] {
        pc.in_game.card_c = celsius;
        let plan = advise(&pc);
        let card = about(&plan, Part::Card);
        assert!(card.warnings.contains(&Warning::CheckThePlug));
        assert!(to(card, What::CardPower).is_none_or(|watts| watts < 575));
    }
}

#[test]
fn memory_follows_the_board_the_processor_and_the_number_of_modules() {
    let base = example("recent-amd");
    let with = |processor: &str, board: &str, count: usize, part: &str, ddr: u8, running: u32| {
        let mut pc = base.clone();
        pc.processor = processor.to_owned();
        pc.board = board.to_owned();
        let module = Module {
            ddr,
            part: part.to_owned(),
            running: Some(running),
            ..pc.memory[0].clone()
        };
        pc.memory = vec![module; count];
        let plan = advise(&pc);
        about(&plan, Part::Memory).clone()
    };
    let (zen5, zen3) = (
        "AMD Ryzen 7 9700X 8-Core Processor",
        "AMD Ryzen 5 5600X 6-Core Processor",
    );
    // Sold faster than what this processor likes.
    let fast = with(zen5, "B850 GAMING", 2, "F5-7200J3445G16G", 5, 4800);
    assert_eq!(to(&fast, What::MemorySpeed), Some(6000));
    assert!(fast.reasons.contains(&Reason::EasierSpeed { sold: 7200, easy: 6000 }));
    // Already faster than that: it holds, it is left.
    assert!(
        with(zen5, "B850 GAMING", 2, "F5-7200J3445G16G", 5, 7200)
            .settings
            .is_empty()
    );
    assert_eq!(
        with(zen5, "B850 GAMING", 4, "F5-6000J3038F16G", 5, 3600).reasons,
        [Reason::FourModules]
    );
    assert_eq!(
        to(
            &with(zen3, "B550M PRO", 4, "F4-3600C16-8GTZNC", 4, 2133),
            What::MemorySpeed
        ),
        Some(3600)
    );
    // A board that does not let it go further.
    let held = with(
        "Intel(R) Core(TM) i5-10400F CPU @ 2.90GHz",
        "B460M PRO",
        2,
        "CMK16GX4M2B3200C16",
        4,
        2133,
    );
    assert_eq!(to(&held, What::MemorySpeed), Some(2666));
    assert!(held.reasons.contains(&Reason::BoardHoldsMemory { most: 2666 }));
    assert!(!held.warnings.contains(&Warning::Warranty));
    // Nothing is invented when its name says nothing.
    let silent = with(zen5, "B850 GAMING", 2, "HMCG78AGBUA081N", 5, 4800);
    assert_eq!(
        (silent.verdict, silent.reasons.as_slice()),
        (Verdict::Unknown, &[Reason::ReadTheLabel][..])
    );
}

#[test]
fn what_the_card_allows_is_never_passed() {
    let mut pc = example("recent-intel");
    pc.cards[0].core = Some((-50, 30));
    pc.cards[0].memory = Some((-100, 400));
    let plan = advise(&pc);
    let card = about(&plan, Part::Card);
    assert_eq!(
        (to(card, What::CardCore), to(card, What::CardMemory)),
        (Some(30), Some(400))
    );
    pc.cards[0].core = Some((0, 0));
    pc.cards[0].memory = Some((0, 0));
    let plan = advise(&pc);
    let card = about(&plan, Part::Card);
    assert_eq!(
        (card.verdict, card.reasons.as_slice()),
        (Verdict::Leave, &[Reason::CardRefuses][..])
    );
}

#[test]
fn laptops_strangers_and_empty_pcs_get_no_setting() {
    for name in ["laptop", "not-known"] {
        let plan = advise(&example(name));
        assert!(!plan.advice.is_empty());
        assert!(plan.advice.iter().all(|advice| advice.settings.is_empty()), "{name}");
    }
    assert_eq!(advise(&Pc::default()).advice, []);
}

/// Every card with every processor, board, heat and supply: the promises always hold.
#[test]
fn the_promises_hold_on_thousands_of_pcs() {
    let processors = [
        "Intel(R) Core(TM) i7-7700K CPU @ 4.20GHz",
        "Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz",
        "Intel(R) Core(TM) i5-10400F CPU @ 2.90GHz",
        "11th Gen Intel(R) Core(TM) i9-11900K @ 3.50GHz",
        "12th Gen Intel(R) Core(TM) i7-12700K",
        "13th Gen Intel(R) Core(TM) i7-13700K",
        "Intel(R) Core(TM) i9-14900KS",
        "Intel(R) Core(TM) Ultra 7 270K Plus",
        "AMD Ryzen 5 1600 Six-Core Processor",
        "AMD Ryzen 5 3600 6-Core Processor",
        "AMD Ryzen 7 5800X3D 8-Core Processor",
        "AMD Ryzen 9 5950X 16-Core Processor",
        "AMD Ryzen 7 7800X3D 8-Core Processor",
        "AMD Ryzen 9 9950X3D2 Dual Edition 16-Core Processor",
        "Something else",
    ];
    let boards = ["", "Z370 X", "B460M", "Z790", "B650M", "A620M", "X570"];
    let heats = [None, Some(45.0), Some(74.0), Some(80.0), Some(95.0)];
    let mut seen = 0;
    for model in cards::MODELS {
        for (at, processor) in processors.iter().enumerate() {
            for (nth, heat) in heats.iter().enumerate() {
                for supply in [None, Some(350), Some(1600)] {
                    let busy = [None, Some(50), Some(85), Some(99)][(at + nth) % 4];
                    let brand = match model.family.maker() {
                        cards::Maker::Nvidia => "GeForce",
                        cards::Maker::Amd => "Radeon",
                        cards::Maker::Intel => "Arc",
                    };
                    let power = Power {
                        least: model.watts / 2,
                        usual: model.watts,
                        most: model.watts * 11 / 10,
                    };
                    let pc = Pc {
                        processor: (*processor).to_owned(),
                        board: boards[(at + nth) % boards.len()].to_owned(),
                        laptop: Some(false),
                        cards: vec![Card {
                            name: format!("{brand} {}", model.name),
                            power: Some(power),
                            core: Some((-200, 200)),
                            memory: Some((-2000, 2000)),
                        }],
                        memory: Vec::new(),
                        supply,
                        in_game: InGame {
                            card_busy: busy,
                            card_c: *heat,
                            processor_c: heats[(at + nth) % heats.len()],
                        },
                    };
                    let plan = advise(&pc);
                    seen += 1;
                    assert_eq!(plan.advice.len(), 2);
                    for advice in &plan.advice {
                        check(advice, &pc, &plan, power);
                    }
                }
            }
        }
    }
    assert!(seen > 15_000, "{seen}");
}

fn check(advice: &Advice, pc: &Pc, plan: &Plan, power: Power) {
    let what = || format!("{pc:?}\n{advice:?}");
    assert!(!advice.reasons.is_empty(), "no reason: {}", what());
    let acts = !matches!(advice.verdict, Verdict::Leave | Verdict::Unknown);
    assert_eq!(acts, !advice.settings.is_empty(), "{}", what());
    let too_small = pc
        .supply
        .zip(plan.supply_needed)
        .is_some_and(|(has, needs)| has < needs);
    let hot = pc.in_game.card_c.is_some_and(|celsius| celsius >= CARD_HOT);
    for setting in &advice.settings {
        let to = setting.to;
        match setting.what {
            What::CardCore => assert!((1..=120).contains(&to), "{}", what()),
            What::CardMemory => assert!((1..=1000).contains(&to), "{}", what()),
            What::CardVoltage => assert!((-40..0).contains(&to), "{}", what()),
            What::CardPower => assert!(to as u32 >= power.least && to as u32 <= power.most, "{}", what()),
            What::AllCores => assert!((100..=200).contains(&to), "{}", what()),
            What::Curve => assert!((-10..0).contains(&to), "{}", what()),
            What::MemorySpeed => unreachable!(),
        }
        if advice.part == Part::Card && (too_small || hot) {
            assert_eq!(advice.verdict, Verdict::Calmer, "{}", what());
        }
        let steps = setting.steps();
        assert!(steps.len() <= 4 && steps.last() == Some(&to), "{steps:?}");
    }
    if advice.verdict == Verdict::Faster {
        assert!(advice.warnings.contains(&Warning::MayCrash) && advice.warnings.contains(&Warning::Warranty));
    }
    if advice.verdict == Verdict::NeedsDriver {
        assert!(advice.warnings.contains(&Warning::NeverRaiseVoltage));
        assert!(advice.warnings.iter().any(|warning| warning.weight() == Weight::Danger));
    }
    // Nothing is said twice, and both languages say something.
    for (at, reason) in advice.reasons.iter().enumerate() {
        assert!(!advice.reasons[..at].contains(reason), "{}", what());
        let (english, french) = reason.both();
        assert!(english != french && english.len() > 20 && french.len() > 20);
    }
    for (at, warning) in advice.warnings.iter().enumerate() {
        assert!(!advice.warnings[..at].contains(warning), "{}", what());
        let (english, french) = warning.both();
        assert!(english != french && english.len() > 20 && french.len() > 20);
    }
}
