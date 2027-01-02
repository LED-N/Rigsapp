//! Why something is proposed or not, and what could go wrong, in words anyone understands.

use super::{Advice, Balance, Part, Setting, Verdict, What};
use crate::language::pick;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    // The whole PC.
    Laptop,
    NotKnown,
    // The card.
    SmallRaise,
    LowerVoltage,
    LessPower,
    CardHot { celsius: u32 },
    CardWarm { celsius: u32 },
    HotNeighbour { celsius: u32 },
    AlreadyPushed,
    CardWaits { busy: u32 },
    CardRefuses,
    OldCard,
    ForWork,
    SupplyTooSmall { has: u32, needs: u32 },
    PowerRoom,
    // The memory.
    BelowItsSpeed { runs: u32, sold: u32 },
    AtItsSpeed { runs: u32 },
    BoardHoldsMemory { most: u32 },
    EasierSpeed { sold: u32, easy: u32 },
    FourModules,
    OneModule,
    ReadTheLabel,
    // The processor.
    Locked,
    BoardLocksProcessor { chipset: &'static str },
    WearsOut,
    CacheFearsHeat,
    SetsItself,
    OwnCurve,
    AllCoresTogether,
    ProcessorHot { celsius: u32 },
    CardIsTheLimit,
    PushedByMaker,
    MakersOwnBoost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// Nothing was measured in a game: only half of the way is proposed.
    MeasureFirst,
    /// The limits of this very card were not read: what is proposed is for its family.
    LimitsNotRead,
    MayCrash,
    Warranty,
    ErrorsHidden,
    CheckThePlug,
    SupplyNotKnown {
        needs: u32,
    },
    MayNotStart,
    DiskKey,
    UpdateBiosFirst,
    NeverRaiseVoltage,
    MixedModules,
    BoardNotKnown,
    AntiCheat,
    CrashAtRest,
    UpdateAgainstWear,
    CleanFirst,
}

/// How much attention a warning deserves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Weight {
    Good,
    Careful,
    Danger,
}

impl Reason {
    /// In English, then in French.
    pub fn both(self) -> (String, String) {
        let (english, french): (&str, &str) = match self {
            Self::Laptop => (
                "In a laptop, everything shares one small cooler and its maker already set the limits. Going faster would mostly make it hotter and louder.",
                "Dans un PC portable, tout partage un petit refroidissement et le fabricant a déjà réglé les limites. Aller plus vite le rendrait surtout plus chaud et plus bruyant.",
            ),
            Self::NotKnown => (
                "Rigsapp does not know this model well enough to advise anything. It prefers to say so.",
                "Rigsapp ne connaît pas assez bien ce modèle pour conseiller quoi que ce soit. Il préfère le dire.",
            ),
            Self::SmallRaise => (
                "This family of cards has some speed in reserve. Only a small part of it is used here.",
                "Cette famille de cartes a un peu de vitesse en réserve. On n'en utilise ici qu'une petite partie.",
            ),
            Self::LowerVoltage => (
                "Given a little less voltage, this card heats less and speeds up by itself.",
                "Avec un peu moins de tension, cette carte chauffe moins et accélère toute seule.",
            ),
            Self::LessPower => (
                "The last watts bring almost no extra speed, only heat and noise. Taking them away is hardly seen in games.",
                "Les derniers watts n'apportent presque pas de vitesse, surtout de la chaleur et du bruit. Les enlever se voit à peine en jeu.",
            ),
            Self::CardHot { celsius } => {
                return both(
                    format!("The card reaches {celsius} °C in games: it is already too hot to go faster."),
                    format!("La carte atteint {celsius} °C en jeu : elle est déjà trop chaude pour aller plus vite."),
                );
            }
            Self::CardWarm { celsius } => {
                return both(
                    format!(
                        "The card reaches {celsius} °C in games: it is a little warm, so only half of the way is proposed."
                    ),
                    format!(
                        "La carte atteint {celsius} °C en jeu : elle est un peu chaude, alors on ne fait que la moitié du chemin."
                    ),
                );
            }
            Self::HotNeighbour { celsius } => {
                return both(
                    format!(
                        "The processor reaches {celsius} °C and breathes the same air as the card. A card that heats more would heat it too."
                    ),
                    format!(
                        "Le processeur atteint {celsius} °C et respire le même air que la carte. Une carte qui chauffe plus le chaufferait aussi."
                    ),
                );
            }
            Self::AlreadyPushed => (
                "Its maker already sells it faster than the basic model: less is left in reserve.",
                "Son fabricant la vend déjà plus rapide que le modèle de base : il reste moins de réserve.",
            ),
            Self::CardWaits { busy } => {
                return both(
                    format!(
                        "In games the card only works at {busy} %: it waits for the processor, or for a frame limit. Making it faster would change nothing."
                    ),
                    format!(
                        "En jeu, la carte ne travaille qu'à {busy} % : elle attend le processeur, ou une limite d'images. L'accélérer ne changerait rien."
                    ),
                );
            }
            Self::CardRefuses => (
                "This card's driver does not let it be changed.",
                "Le pilote de cette carte ne permet pas de la modifier.",
            ),
            Self::OldCard => (
                "This card is old: its parts are worn and the gain would be tiny.",
                "Cette carte est ancienne : ses composants ont vieilli et le gain serait minuscule.",
            ),
            Self::ForWork => (
                "This card is made for work, where a right result matters more than speed.",
                "Cette carte est faite pour le travail, où un résultat juste compte plus que la vitesse.",
            ),
            Self::SupplyTooSmall { has, needs } => {
                return both(
                    format!(
                        "The power supply gives {has} W and this PC should have about {needs} W. Nothing that draws more is proposed."
                    ),
                    format!(
                        "L'alimentation fournit {has} W et il faudrait environ {needs} W pour ce PC. On ne propose rien qui consomme plus."
                    ),
                );
            }
            Self::PowerRoom => (
                "The card is cool and the power supply is strong enough: it may draw a few more watts.",
                "La carte est fraîche et l'alimentation est assez puissante : elle peut consommer quelques watts de plus.",
            ),
            Self::BelowItsSpeed { runs, sold } => {
                return both(
                    format!(
                        "This memory was sold for {sold} MT/s and runs at {runs}: what you paid for is not in use."
                    ),
                    format!(
                        "Cette mémoire est vendue pour {sold} MT/s et tourne à {runs} : tu n'utilises pas ce que tu as payé."
                    ),
                );
            }
            Self::AtItsSpeed { runs } => {
                return both(
                    format!("It runs at {runs} MT/s, the right speed for this PC. Nothing to do."),
                    format!("Elle tourne à {runs} MT/s, la bonne vitesse pour ce PC. Rien à faire."),
                );
            }
            Self::BoardHoldsMemory { most } => {
                return both(
                    format!("This motherboard does not let the memory go past {most} MT/s with this processor."),
                    format!("Cette carte mère ne laisse pas la mémoire dépasser {most} MT/s avec ce processeur."),
                );
            }
            Self::EasierSpeed { sold, easy } => {
                return both(
                    format!(
                        "It is sold for {sold} MT/s, but this processor is more at ease at {easy}. In the BIOS, turn its profile on, then choose {easy}."
                    ),
                    format!(
                        "Elle est vendue pour {sold} MT/s, mais ce processeur est plus à l'aise à {easy}. Dans le BIOS, active son profil, puis choisis {easy}."
                    ),
                );
            }
            Self::FourModules => (
                "With four modules of this kind, the processor has to slow the memory down. Forcing it often makes the PC crash.",
                "Avec quatre barrettes de ce type, le processeur doit ralentir la mémoire. La forcer fait souvent planter le PC.",
            ),
            Self::OneModule => (
                "There is only one module. A second one, the same, would bring more than any setting.",
                "Il n'y a qu'une barrette. En ajouter une deuxième identique apporterait plus que n'importe quel réglage.",
            ),
            Self::ReadTheLabel => (
                "Windows does not say what speed it was sold for. It is written on the modules, or on their box.",
                "Windows ne dit pas pour quelle vitesse elle a été vendue. C'est écrit sur les barrettes, ou sur leur boîte.",
            ),
            Self::Locked => (
                "Its maker locked its speed. It already goes as fast as it can by itself.",
                "Son fabricant a verrouillé sa vitesse. Il va déjà aussi vite qu'il peut tout seul.",
            ),
            Self::BoardLocksProcessor { chipset } => {
                return both(
                    format!("The processor could be tuned, but not on this motherboard ({chipset})."),
                    format!("Le processeur pourrait être réglé, mais pas sur cette carte mère ({chipset})."),
                );
            }
            Self::WearsOut => (
                "Some Intel processors of the 13th and 14th generations wore out too fast, with crashes that never go away. This one is never pushed.",
                "Des processeurs Intel de 13e et 14e génération se sont abîmés trop vite, avec des plantages définitifs. On ne pousse jamais celui-ci.",
            ),
            Self::CacheFearsHeat => (
                "The extra memory stacked in this processor (X3D) makes it very good in games, but it fears heat. Its maker only lets the PC's memory be tuned.",
                "La mémoire empilée dans ce processeur (X3D) le rend très bon en jeu, mais elle craint la chaleur. Son fabricant ne laisse régler que la mémoire du PC.",
            ),
            Self::SetsItself => (
                "This processor already tunes itself all the time. By hand, you often lose in games.",
                "Ce processeur se règle déjà tout seul en permanence. À la main, on perd souvent en jeu.",
            ),
            Self::OwnCurve => (
                "AMD has a setting that asks for a little less voltage. The processor heats less and holds its top speed longer.",
                "AMD a un réglage qui demande un peu moins de tension. Le processeur chauffe moins et tient plus longtemps sa vitesse maximale.",
            ),
            Self::AllCoresTogether => (
                "When all its cores work, it slows down a little. They can be brought closer to its own top speed, never past it.",
                "Quand tous ses cœurs travaillent, il ralentit un peu. On peut les rapprocher de sa vitesse maximale d'origine, jamais la dépasser.",
            ),
            Self::ProcessorHot { celsius } => {
                return both(
                    format!(
                        "The processor reaches {celsius} °C in games: it has to be cooled better before anything else."
                    ),
                    format!("Le processeur atteint {celsius} °C en jeu : il faut d'abord mieux le refroidir."),
                );
            }
            Self::CardIsTheLimit => (
                "In your games the graphics card is already the one that holds things back. A faster processor would add heat, not frames.",
                "Dans tes jeux, c'est déjà la carte graphique qui limite. Un processeur plus rapide ajouterait de la chaleur, pas des images.",
            ),
            Self::PushedByMaker => (
                "Its maker already sells it pushed to its limit.",
                "Son fabricant le vend déjà poussé à sa limite.",
            ),
            Self::MakersOwnBoost => (
                "On this generation the memory matters more than the processor's speed. Some motherboards offer \"Intel 200S Boost\", Intel's own setting.",
                "Sur cette génération, la mémoire compte plus que la vitesse du processeur. Certaines cartes mères proposent « Intel 200S Boost », le réglage d'Intel lui-même.",
            ),
        };
        (english.to_owned(), french.to_owned())
    }

    pub fn text(self) -> String {
        chosen(self.both())
    }
}

impl Warning {
    pub fn weight(self) -> Weight {
        match self {
            Self::CheckThePlug
            | Self::UpdateBiosFirst
            | Self::NeverRaiseVoltage
            | Self::DiskKey
            | Self::UpdateAgainstWear => Weight::Danger,
            Self::MayCrash
            | Self::MayNotStart
            | Self::Warranty
            | Self::MixedModules
            | Self::CrashAtRest
            | Self::AntiCheat
            | Self::SupplyNotKnown { .. }
            | Self::CleanFirst => Weight::Careful,
            Self::MeasureFirst | Self::LimitsNotRead | Self::ErrorsHidden | Self::BoardNotKnown => Weight::Good,
        }
    }

    /// In English, then in French.
    pub fn both(self) -> (String, String) {
        let (english, french): (&str, &str) = match self {
            Self::MeasureFirst => (
                "Rigsapp has not seen this PC in a game yet. Until then, it only goes half of the way.",
                "Rigsapp n'a pas encore vu ce PC en jeu. En attendant, il ne fait que la moitié du chemin.",
            ),
            Self::LimitsNotRead => (
                "These figures are for this family of cards: this very card has not given its own limits.",
                "Ces chiffres valent pour cette famille de cartes : celle-ci n'a pas donné ses propres limites.",
            ),
            Self::MayCrash => (
                "A game may freeze or close. It breaks nothing: go back one step.",
                "Un jeu peut se figer ou se fermer. Ça ne casse rien : reviens un cran en arrière.",
            ),
            Self::Warranty => (
                "The maker may refuse the warranty for a part that was tuned.",
                "Le fabricant peut refuser la garantie d'une pièce qui a été réglée.",
            ),
            Self::ErrorsHidden => (
                "The card's memory corrects its own errors: pushed too far, it slows down without a sign. Compare the frames before and after.",
                "La mémoire de la carte corrige ses erreurs toute seule : trop poussée, elle ralentit sans prévenir. Compare les images par seconde avant et après.",
            ),
            Self::CheckThePlug => (
                "The power plug of this card has melted on some PCs, even with less power. Switch off, and check that it is pushed fully in and not bent near the card.",
                "La prise d'alimentation de cette carte a déjà fondu sur certains PC, même avec moins de puissance. PC éteint, vérifie qu'elle est enfoncée à fond et pas pliée près de la carte.",
            ),
            Self::SupplyNotKnown { needs } => {
                return both(
                    format!(
                        "Look at the label of the power supply: this PC should have about {needs} W. Too weak, it can switch the PC off at once."
                    ),
                    format!(
                        "Regarde l'étiquette de l'alimentation : il faudrait environ {needs} W pour ce PC. Trop faible, elle peut éteindre le PC d'un coup."
                    ),
                );
            }
            Self::MayNotStart => (
                "The screen may stay black for a few minutes at the first start: wait. If nothing comes, the motherboard's manual says how to reset the BIOS (\"Clear CMOS\").",
                "L'écran peut rester noir quelques minutes au premier démarrage : attends. Si rien ne vient, le manuel de la carte mère dit comment remettre le BIOS à zéro (« Clear CMOS »).",
            ),
            Self::DiskKey => (
                "If Windows encrypts the disk (BitLocker), it may ask for its recovery key after a BIOS change. Find it first, on your Microsoft account.",
                "Si Windows chiffre le disque (BitLocker), il peut demander sa clé de récupération après un changement dans le BIOS. Retrouve-la avant, sur ton compte Microsoft.",
            ),
            Self::UpdateBiosFirst => (
                "Put the motherboard's latest BIOS first. Older ones gave some Ryzen processors too much voltage, and burned a few.",
                "Installe d'abord le dernier BIOS de la carte mère. Les anciens donnaient trop de tension à certains Ryzen, et quelques-uns ont brûlé.",
            ),
            Self::NeverRaiseVoltage => (
                "Never raise a voltage by hand: that is what damages a part for good.",
                "N'augmente jamais une tension à la main : c'est ça qui abîme une pièce pour de bon.",
            ),
            Self::MixedModules => (
                "The modules are not the same: together, they may not hold this speed.",
                "Les barrettes ne sont pas identiques : ensemble, elles peuvent ne pas tenir cette vitesse.",
            ),
            Self::BoardNotKnown => (
                "Rigsapp does not recognise the motherboard. If the BIOS does not show this setting, this PC does not have it.",
                "Rigsapp ne reconnaît pas la carte mère. Si le BIOS ne montre pas ce réglage, c'est que ce PC ne l'a pas.",
            ),
            Self::AntiCheat => (
                "From Windows it needs an optional driver (PawnIO), that some anti-cheats may refuse. In the BIOS, it does not.",
                "Depuis Windows, il faut un pilote en option (PawnIO), que certains anti-triche peuvent refuser. Dans le BIOS, non.",
            ),
            Self::CrashAtRest => (
                "Too low, the PC may restart while it does almost nothing, days later. Then go back up one step.",
                "Trop bas, le PC peut redémarrer alors qu'il ne fait presque rien, des jours après. Remonte alors d'un cran.",
            ),
            Self::UpdateAgainstWear => (
                "Put the motherboard's latest BIOS and choose \"Intel Default Settings\": that is what protects this processor.",
                "Installe le dernier BIOS de la carte mère et choisis « Intel Default Settings » : c'est ce qui protège ce processeur.",
            ),
            Self::CleanFirst => (
                "First remove the dust, check that every fan turns and that the case lets air through.",
                "Commence par enlever la poussière, vérifie que chaque ventilateur tourne et que le boîtier laisse passer l'air.",
            ),
        };
        (english.to_owned(), french.to_owned())
    }

    pub fn text(self) -> String {
        chosen(self.both())
    }
}

impl Verdict {
    pub fn text(self) -> &'static str {
        match self {
            Self::Faster => pick("A little faster", "Un peu plus rapide"),
            Self::Calmer => pick("Cooler and quieter", "Plus frais et plus calme"),
            Self::InBios => pick("To do in the BIOS", "À faire dans le BIOS"),
            Self::NeedsDriver => pick(
                "Possible in the BIOS, or with a driver",
                "Possible dans le BIOS, ou avec un pilote",
            ),
            Self::Leave => pick("Leave it as it is", "À laisser comme ça"),
            Self::Unknown => pick("Not known", "Pas connu"),
        }
    }
}

impl Balance {
    pub fn text(self) -> &'static str {
        match self {
            Self::Card => pick(
                "In your games, the graphics card is the limit.",
                "Dans tes jeux, c'est la carte graphique qui limite.",
            ),
            Self::Processor => pick(
                "In your games, the card waits: the processor, the memory or a frame limit is in the way.",
                "Dans tes jeux, la carte attend : c'est le processeur, la mémoire ou une limite d'images qui la retient.",
            ),
            Self::Even => pick(
                "In your games, the card and the processor are well matched.",
                "Dans tes jeux, la carte et le processeur vont bien ensemble.",
            ),
            Self::NotMeasured => pick(
                "No game was measured yet: nobody can say what holds this PC back.",
                "Aucun jeu n'a encore été mesuré : on ne peut pas dire ce qui limite ce PC.",
            ),
        }
    }
}

impl Part {
    pub fn text(self) -> &'static str {
        match self {
            Self::Memory => pick("Memory", "Mémoire"),
            Self::Card => pick("Graphics card", "Carte graphique"),
            Self::Processor => pick("Processor", "Processeur"),
        }
    }
}

impl What {
    pub fn text(self) -> &'static str {
        match self {
            Self::CardCore => pick("Speed of the chip", "Vitesse de la puce"),
            Self::CardMemory => pick("Speed of its memory", "Vitesse de sa mémoire"),
            Self::CardPower => pick("Power limit", "Limite de puissance"),
            Self::CardVoltage => pick("Voltage", "Tension"),
            Self::MemorySpeed => pick("Speed", "Vitesse"),
            Self::AllCores => pick("All cores together", "Tous les cœurs ensemble"),
            Self::Curve => pick("Curve Optimizer, all cores", "Curve Optimizer, tous les cœurs"),
        }
    }

    /// "+45 MHz", "170 W", "-10".
    pub fn value(self, value: i32) -> String {
        match self {
            Self::CardCore | Self::AllCores => format!("{value:+} MHz"),
            Self::CardMemory => format!("{value:+} MT/s"),
            Self::CardPower => format!("{value} W"),
            Self::CardVoltage => format!("{value:+} mV"),
            Self::MemorySpeed => format!("{value} MT/s"),
            Self::Curve => format!("{value:+}"),
        }
    }
}

impl Setting {
    /// "Speed of the chip: +45 MHz (+15 MHz, +30 MHz, +45 MHz)".
    pub fn text(&self) -> String {
        let steps = self.steps();
        let name = self.what.text();
        let colon = pick(":", " :");
        let to = self.what.value(self.to);
        if steps.len() < 2 {
            return format!("{name}{colon} {to}");
        }
        let steps: Vec<String> = steps.into_iter().map(|step| self.what.value(step)).collect();
        let by = pick("step by step", "par paliers");
        format!("{name}{colon} {to} ({by}{colon} {})", steps.join(", "))
    }
}

/// The whole plan, as `rigsapp-cli` shows it.
pub fn page(plan: &super::Plan) -> String {
    let mut page = format!("{}\n", plan.balance.text());
    if plan.advice.iter().filter(|advice| !advice.settings.is_empty()).count() > 1 {
        page.push_str(pick(
            "One thing at a time, in this order, with a game in between.\n",
            "Une seule chose à la fois, dans cet ordre, avec une partie entre chaque.\n",
        ));
    }
    for advice in &plan.advice {
        page.push_str(&about(advice));
    }
    page
}

fn about(advice: &Advice) -> String {
    let mut text = format!(
        "\n{} | {}\n  {}\n",
        advice.part.text(),
        advice.name,
        advice.verdict.text()
    );
    for setting in &advice.settings {
        text.push_str(&format!("    > {}\n", setting.text()));
    }
    for reason in &advice.reasons {
        text.push_str(&format!("    {}\n", reason.text()));
    }
    for warning in &advice.warnings {
        let mark = match warning.weight() {
            Weight::Good => pick("Good to know", "Bon à savoir"),
            Weight::Careful => pick("Careful", "Attention"),
            Weight::Danger => pick("Danger", "Danger"),
        };
        text.push_str(&format!("    [{mark}] {}\n", warning.text()));
    }
    text
}

fn both(english: String, french: String) -> (String, String) {
    (english, french)
}

fn chosen((english, french): (String, String)) -> String {
    pick(english, french)
}
