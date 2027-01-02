//! This PC's fans: the motherboard's through PawnIO, the graphics cards' through their driver.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rigsapp_core::single_instance::{self, SharedLock};

use crate::keeper::Machine;
use crate::memory::Memory;
use crate::messages::{Fan, Kind};
use crate::nvml::Cards;
use crate::pawnio::{LightChip, MemoryBus, Place, Processor};
use crate::smbus_light;
use crate::super_io::{Board, LEAST, Saved};

/// Programs that read the motherboard's sensors (HWiNFO, LibreHardwareMonitor…) take turns with
/// this name.
const SHARED_BUS: &str = r"Global\Access_ISABUS.HTP.Method";
const TURN: Duration = Duration::from_millis(500);
/// The motherboard and the memory warm up slowly: read no more often than this.
const SLOW: Duration = Duration::from_secs(5);

pub struct Pc {
    cards: Option<Cards>,
    board: Option<Board<Place>>,
    /// The lights' own chip, on the motherboards that have one.
    light: Option<smbus_light::Light<LightChip>>,
    processor: Option<Processor>,
    memory: Option<Memory<MemoryBus>>,
    /// The motherboard's temperature and the memory's, and when they were read.
    slow: Option<(Instant, [Option<f32>; 2])>,
    problem: Option<String>,
    /// The motherboard's fans as they were, by the name of the fan.
    saved: BTreeMap<String, Saved>,
    /// What the motherboard's lights held, once they are driven: nothing for [`Self::light`],
    /// that can't be read.
    saved_light: Option<Vec<(u8, u8)>>,
    /// The graphics cards' fans that are driven.
    cards_driven: Vec<String>,
    /// The same on the disk, for the next start if this one is killed: beside the program, where
    /// only an administrator writes.
    file: PathBuf,
}

fn bus() -> Result<SharedLock, String> {
    match single_instance::wait(SHARED_BUS, TURN) {
        Ok(Some(turn)) => Ok(turn),
        Ok(None) => Err("another program keeps the motherboard's sensors busy".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

impl Pc {
    pub fn open(file: PathBuf) -> Self {
        let mut pc = Self {
            cards: Cards::open(),
            board: None,
            light: None,
            processor: None,
            memory: None,
            slow: None,
            problem: None,
            saved: BTreeMap::new(),
            saved_light: None,
            cards_driven: Vec::new(),
            file,
        };
        match pc.find_board() {
            Ok(()) => {
                pc.processor = Processor::open();
                pc.memory = MemoryBus::open().ok().and_then(Memory::find);
            }
            Err(problem) => pc.problem = Some(problem),
        }
        let _ = pc.find_light();
        pc.repair();
        pc
    }

    fn slow(&mut self) -> [Option<f32>; 2] {
        if let Some((read, known)) = self.slow
            && read.elapsed() < SLOW
        {
            return known;
        }
        let board = match (&mut self.board, bus()) {
            (Some(board), Ok(_turn)) => board.temperature(&board_maker()),
            _ => None,
        };
        let memory = self.memory.as_mut().and_then(Memory::temperature);
        self.slow = Some((Instant::now(), [board, memory]));
        [board, memory]
    }

    fn find_board(&mut self) -> Result<(), String> {
        let _turn = bus()?;
        let places = Place::both().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => "no-driver".to_owned(),
            _ => format!("the driver does not answer: {error}"),
        })?;
        let board = Board::find(places, &board_name()).map_err(|error| error.to_string())?;
        if board.is_empty() {
            return Err("no-chip".to_owned());
        }
        self.board = Some(board);
        Ok(())
    }

    /// The lights' own chip, if this motherboard is known to have one: only asked for its version.
    fn find_light(&mut self) -> Result<(), String> {
        if self.light.is_none() && smbus_light::is_known(&board_name()) {
            let found = LightChip::open().and_then(smbus_light::Light::find);
            let found = found.map_err(|error| format!("the lights' chip does not answer: {error}"))?;
            self.light = Some(found);
        }
        Ok(())
    }

    /// Puts the lights back as `before`, or as from the factory for [`Self::light`].
    fn give_light_back(&mut self, before: &[(u8, u8)]) -> Result<(), String> {
        if let Some(light) = &mut self.light {
            return light.restore().map_err(|error| error.to_string());
        }
        let _turn = bus()?;
        let board = self.board.as_mut().ok_or("no motherboard chip")?;
        board.restore_light(before).map_err(|error| error.to_string())
    }

    /// The helper was killed while it drove fans: they are given back first.
    fn repair(&mut self) {
        let Ok(text) = fs::read_to_string(&self.file) else {
            return;
        };
        // The graphics card's too, whichever they were.
        for (card, fan) in self.card_fans() {
            if let Some(cards) = &self.cards {
                let _ = cards.release(card, fan);
            }
        }
        if let Ok(kept) = serde_json::from_str::<Kept>(&text)
            // After a start of the PC, the motherboard has set them itself.
            && kept.started.abs_diff(started()) < 120
        {
            for (id, saved) in kept.fans {
                let restored = match (&mut self.board, bus()) {
                    (Some(board), Ok(_turn)) => board.restore(&saved).is_ok(),
                    _ => false,
                };
                if !restored {
                    // Still what they were before Rigsapp: never replaced by what they are now.
                    self.saved.insert(id, saved);
                }
            }
            if let Some(light) = kept.light {
                let restored = self.give_light_back(&light).is_ok();
                self.saved_light = (!restored).then_some(light);
            }
        }
        if self.saved.is_empty() && self.saved_light.is_none() {
            let _ = fs::remove_file(&self.file);
        }
    }

    fn card_fans(&self) -> Vec<(usize, u8)> {
        let cards = self.cards.iter().flat_map(|cards| cards.list()).enumerate();
        cards
            .flat_map(|(card, of)| (0..of.fans).map(move |fan| (card, fan)))
            .collect()
    }

    fn keep(&self) -> Result<(), String> {
        let kept = Kept {
            started: started(),
            fans: self.saved.clone(),
            light: self.saved_light.clone(),
        };
        let text = serde_json::to_string(&kept).map_err(|error| error.to_string())?;
        fs::write(&self.file, text).map_err(|error| format!("cannot keep the motherboard's own settings: {error}"))
    }

    /// After something was given back.
    fn keep_the_rest(&self) -> Result<(), String> {
        if self.saved.is_empty() && self.cards_driven.is_empty() && self.saved_light.is_none() {
            let _ = fs::remove_file(&self.file);
            return Ok(());
        }
        self.keep()
    }

    /// After the PC slept, its chip may have locked its ports again.
    pub fn woke_up(&mut self) {
        if let (Some(board), Ok(_turn)) = (&mut self.board, bus()) {
            let _ = board.wake();
        }
    }
}

/// `board-0-1`, `card-0-1`.
fn place(id: &str) -> Option<(Kind, usize, u8)> {
    let mut parts = id.split('-');
    let kind = match parts.next()? {
        "board" => Kind::Motherboard,
        "card" => Kind::Graphics,
        _ => return None,
    };
    Some((kind, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

impl Machine for Pc {
    fn processor_c(&mut self) -> Option<f32> {
        self.processor.as_ref()?.temperature()
    }

    fn graphics_c(&mut self) -> Option<f32> {
        self.cards.as_ref()?.temperature()
    }

    fn processor_w(&mut self) -> Option<f32> {
        self.processor.as_mut()?.power()
    }

    fn board_c(&mut self) -> Option<f32> {
        self.slow()[0]
    }

    fn memory_c(&mut self) -> Option<f32> {
        self.slow()[1]
    }

    fn fans(&mut self) -> Vec<Fan> {
        let mut fans = Vec::new();
        for (card, fan) in self.card_fans() {
            let Some(cards) = &self.cards else { break };
            let of = &cards.list()[card];
            fans.push(Fan {
                id: format!("card-{card}-{fan}"),
                kind: Kind::Graphics,
                device: of.name.clone(),
                number: fan + 1,
                rpm: None,
                speed: cards.speed(card, fan),
                least: of.least,
                settable: true,
                driven: false,
                stalled: false,
            });
        }
        if let (Some(board), Ok(_turn)) = (&mut self.board, bus()) {
            for (chip, fan) in board.fans() {
                let Ok(turning) = board.turning(chip, fan) else {
                    continue;
                };
                fans.push(Fan {
                    id: format!("board-{chip}-{fan}"),
                    kind: Kind::Motherboard,
                    device: board.name(chip).to_owned(),
                    number: fan + 1,
                    rpm: turning.rpm,
                    speed: turning.speed,
                    least: LEAST,
                    settable: board.settable(chip),
                    driven: false,
                    stalled: false,
                });
            }
        }
        fans
    }

    fn set(&mut self, fan: &str, speed: u8) -> Result<(), String> {
        match place(fan).ok_or("no such fan")? {
            (Kind::Graphics, card, number) => {
                // A mark on the disk before the first one, for `repair`.
                if !self.cards_driven.iter().any(|driven| driven == fan) {
                    self.keep()?;
                    self.cards_driven.push(fan.to_owned());
                }
                self.cards.as_ref().ok_or("no graphics card")?.set(card, number, speed)
            }
            (Kind::Motherboard, chip, number) => {
                let _turn = bus()?;
                let board = self.board.as_mut().ok_or("no motherboard chip")?;
                if !self.saved.contains_key(fan) {
                    let saved = board.save(chip, number).map_err(|error| error.to_string())?;
                    self.saved.insert(fan.to_owned(), saved);
                    if let Err(error) = self.keep() {
                        self.saved.remove(fan);
                        return Err(error);
                    }
                }
                let board = self.board.as_mut().ok_or("no motherboard chip")?;
                board
                    .set(chip, speed, &self.saved[fan])
                    .map_err(|error| error.to_string())
            }
        }
    }

    fn release(&mut self, fan: &str) -> Result<(), String> {
        match place(fan).ok_or("no such fan")? {
            (Kind::Graphics, card, number) => {
                self.cards.as_ref().ok_or("no graphics card")?.release(card, number)?;
            }
            (Kind::Motherboard, ..) => {
                if let Some(saved) = self.saved.get(fan) {
                    let _turn = bus()?;
                    let board = self.board.as_mut().ok_or("no motherboard chip")?;
                    board.restore(saved).map_err(|error| error.to_string())?;
                }
                self.saved.remove(fan);
            }
        }
        self.cards_driven.retain(|driven| driven != fan);
        self.keep_the_rest()
    }

    fn problem(&self) -> Option<String> {
        self.problem.clone()
    }

    fn has_light(&self) -> bool {
        self.light.is_some() || self.board.as_ref().is_some_and(Board::has_light)
    }

    fn read_light(&mut self) -> Result<Vec<(u8, u8)>, String> {
        // It may have been busy when the helper started.
        self.find_light()?;
        if let Some(light) = &mut self.light {
            return light.read().map_err(|error| error.to_string());
        }
        let _turn = bus()?;
        let board = self.board.as_mut().ok_or("no motherboard chip")?;
        board.read_light().map_err(|error| error.to_string())
    }

    fn show(&mut self, colour: [u8; 3]) -> Result<(), String> {
        if self.light.is_some() && self.saved_light.is_none() {
            self.saved_light = Some(Vec::new());
            if let Err(error) = self.keep() {
                self.saved_light = None;
                return Err(error);
            }
        }
        if let Some(light) = &mut self.light {
            return light.show(colour).map_err(|error| error.to_string());
        }
        let _turn = bus()?;
        let board = self.board.as_mut().ok_or("no motherboard chip")?;
        if self.saved_light.is_none() {
            self.saved_light = Some(board.read_light().map_err(|error| error.to_string())?);
            if let Err(error) = self.keep() {
                self.saved_light = None;
                return Err(error);
            }
        }
        let board = self.board.as_mut().ok_or("no motherboard chip")?;
        board.show(colour).map_err(|error| error.to_string())
    }

    fn use_light_pins(&mut self) -> Result<(), String> {
        if self.saved_light.is_none() {
            return Err("no light is set yet".to_owned());
        }
        if self.light.is_some() {
            return Err("this motherboard's lights have a chip of their own, without such pins".to_owned());
        }
        let _turn = bus()?;
        let board = self.board.as_mut().ok_or("no motherboard chip")?;
        board.use_light_pins().map_err(|error| error.to_string())
    }

    fn release_light(&mut self) -> Result<(), String> {
        let Some(before) = self.saved_light.clone() else {
            return Ok(());
        };
        self.give_light_back(&before)?;
        self.saved_light = None;
        self.keep_the_rest()
    }
}

/// What the file holds.
#[derive(serde::Serialize, serde::Deserialize)]
struct Kept {
    /// When this Windows was started, in seconds since 1970.
    started: u64,
    fans: BTreeMap<String, Saved>,
    #[serde(default)]
    light: Option<Vec<(u8, u8)>>,
}

#[allow(unsafe_code)]
fn started() -> u64 {
    // SAFETY: no argument, no failure.
    let running = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } / 1000;
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |time| time.as_secs());
    now.saturating_sub(running)
}

/// The motherboard's name, from the registry: "MAG B550 TOMAHAWK (MS-7C91)". Empty: unknown.
pub fn board_name() -> String {
    of_board("BaseBoardProduct")
}

/// Its maker's: "Gigabyte Technology Co., Ltd.". Empty: unknown.
pub fn board_maker() -> String {
    of_board("BaseBoardManufacturer")
}

#[allow(unsafe_code)]
fn of_board(value: &str) -> String {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, value) = (wide(r"HARDWARE\DESCRIPTION\System\BIOS"), wide(value));
    let mut text = [0u16; 128];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: NUL-terminated names; Windows writes at most `size` bytes, and gives how many.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    let length = if status == 0 {
        (size as usize / 2).saturating_sub(1)
    } else {
        0
    };
    String::from_utf16_lossy(&text[..length])
}
