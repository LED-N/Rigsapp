//! Made-up sounds for `--demo`: changed as the service does, in memory only, and silent.

use rigsapp_core::actions::Trigger;
use rigsapp_core::soundboard::{Board, Edit, name_from};
use rigsapp_ipc::{ReplyBody, RequestBody, SoundsDetails, State};

pub struct DemoSounds {
    board: Board,
    playing: Vec<String>,
    made: u64,
}

impl DemoSounds {
    pub fn new() -> Self {
        let mut sounds = Self {
            board: Board::default(),
            playing: Vec::new(),
            made: 0,
        };
        for (name, icon, length_ms, (usage, modifiers)) in [
            ("Applaudir", "party", 5_200, (0x59, 0)),
            ("Klaxon", "horn", 1_400, (0x5A, 0)),
            ("Rire", "laugh", 2_600, (0x5B, 0)),
            ("Tambour", "drum", 4_100, (0x5C, 0)),
            ("Victoire", "trophy", 1_900, (0x5D, 0)),
            ("Criquets", "sleep", 7_600, (0x5E, 0)),
        ] {
            let sound = sounds.add(name, length_ms);
            let given = sounds.board.edit(Edit::Icon {
                sound: sound.clone(),
                icon: icon.to_owned(),
            });
            debug_assert!(given.is_ok(), "{given:?}");
            let shortcut = Some(Trigger { usage, modifiers });
            let given = sounds.board.edit(Edit::Shortcut { sound, shortcut });
            debug_assert!(given.is_ok(), "{given:?}");
        }
        sounds
    }

    fn add(&mut self, name: &str, length_ms: u32) -> String {
        self.made += 1;
        let id = format!("{:016x}", self.made);
        let added = self.board.add(&id, name, length_ms);
        debug_assert!(added.is_ok(), "{added:?}");
        id
    }

    pub fn answer(&mut self, request: &RequestBody, state: &mut State) -> ReplyBody {
        let mut refused = None;
        match request {
            RequestBody::AddSound { file } => {
                let file = file.rsplit(['/', '\\']).next().unwrap_or_default();
                let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
                self.add(&name_from(stem), 2_300);
            }
            RequestBody::EditSound { edit } => refused = self.board.edit(edit.clone()).err(),
            RequestBody::PlaySound { sound, on, .. } => {
                self.playing.retain(|playing| playing != sound);
                if *on {
                    self.playing.push(sound.clone());
                }
            }
            RequestBody::StopSounds => self.playing.clear(),
            _ => {}
        }
        self.playing.retain(|playing| self.board.sound(playing).is_some());
        if matches!(request, RequestBody::AddSound { .. } | RequestBody::EditSound { .. }) {
            state.sounds_revision += 1;
        }
        state.sounds_playing.clone_from(&self.playing);
        ReplyBody::Sounds(Box::new(SoundsDetails {
            board: self.board.clone(),
            taken: Vec::new(),
            stop_taken: false,
            problem: None,
            refused,
            what: String::new(),
            played_ms: Vec::new(),
        }))
    }
}
