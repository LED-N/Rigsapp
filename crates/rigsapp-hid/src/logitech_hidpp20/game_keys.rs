//! The keys G1, G2… of a gaming keyboard (0x8010), the M1 to M3 that choose what those do
//! (0x8020) and the MR that records macros (0x8030). By themselves, they do what is in the
//! keyboard's memory. Asked to, the G and M keys only tell their presses, all of them together:
//! there is no asking for one. The keyboard cannot say which way it is now. MR always tells.
//!
//! From the documentation of another project (Solaar): no such keyboard was tried.

use super::error::Error;
use super::report::Message;
use super::{Hidpp20Device, feature};
use crate::transport::Transport;

pub(crate) const G_COUNT: u8 = 0x0;
pub(crate) const G_TELL: u8 = 0x2;
pub(crate) const M_COUNT: u8 = 0x0;
pub(crate) const M_LIGHTS: u8 = 0x1;

/// The game keys of a keyboard; all zero: it has none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GameKeys {
    /// G1 to Gn.
    pub g: u8,
    /// M1 to Mn.
    pub m: u8,
    /// It has MR.
    pub record: bool,
}

impl GameKeys {
    pub fn is_none(self) -> bool {
        self == Self::default()
    }
}

/// Where these keys tell their presses from: the index of each feature on the device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GameKeyFeatures {
    pub g: Option<u8>,
    pub m: Option<u8>,
    pub record: Option<u8>,
}

/// The keys held now, a bit each: the lowest is G1, or M1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameKeyEvent {
    G(u32),
    M(u8),
    Record(bool),
}

impl GameKeyEvent {
    pub fn decode(message: &Message, features: GameKeyFeatures) -> Option<Self> {
        if !message.is_notification() || message.function() != 0 {
            return None;
        }
        let from = Some(message.feature_index());
        let params = message.params();
        if from == features.g {
            // The lowest byte comes first, unlike everything else in this protocol.
            Some(Self::G(u32::from_le_bytes([
                params[0], params[1], params[2], params[3],
            ])))
        } else if from == features.m {
            Some(Self::M(params[0]))
        } else if from == features.record {
            Some(Self::Record(params[0] != 0))
        } else {
            None
        }
    }
}

impl<T: Transport> Hidpp20Device<T> {
    pub fn game_keys(&mut self) -> Result<GameKeys, Error> {
        let features = self.game_key_features()?;
        Ok(GameKeys {
            g: match features.g {
                Some(_) => self.call(feature::G_KEYS, G_COUNT, &[])?.params()[0].min(32),
                None => 0,
            },
            m: match features.m {
                Some(_) => self.call(feature::M_KEYS, M_COUNT, &[])?.params()[0].min(8),
                None => 0,
            },
            record: features.record.is_some(),
        })
    }

    pub fn game_key_features(&mut self) -> Result<GameKeyFeatures, Error> {
        Ok(GameKeyFeatures {
            g: self.feature_index(feature::G_KEYS)?,
            m: self.feature_index(feature::M_KEYS)?,
            record: self.feature_index(feature::RECORD_KEY)?,
        })
    }

    /// The G and M keys tell their presses and do nothing else (`on`), or do their own work.
    pub fn divert_game_keys(&mut self, on: bool) -> Result<(), Error> {
        self.call(feature::G_KEYS, G_TELL, &[u8::from(on)])?;
        Ok(())
    }

    /// Lights the key M`number` alone; 0: none.
    pub fn light_m_key(&mut self, number: u8) -> Result<(), Error> {
        let lit = number.checked_sub(1).map_or(0, |bit| 1 << bit.min(7));
        self.call(feature::M_KEYS, M_LIGHTS, &[lit])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{DEVICE, FakeTransport, long};

    #[test]
    fn counts_the_keys_and_has_them_tell_their_presses() {
        let mut fake = FakeTransport::new();
        fake.expect_feature_lookup(0x8010, 5)
            .expect_feature_lookup(0x8020, 6)
            .expect_feature_lookup(0x8030, 0)
            .expect_call(5, 0, &[], &[5])
            .expect_call(6, 0, &[], &[3])
            .expect_call(5, 2, &[1], &[])
            .expect_call(6, 1, &[0x04], &[])
            .expect_call(6, 1, &[0], &[]);
        let mut device = Hidpp20Device::new(fake, DEVICE);
        let keys = device.game_keys().unwrap();
        assert_eq!(
            keys,
            GameKeys {
                g: 5,
                m: 3,
                record: false
            }
        );
        device.divert_game_keys(true).unwrap();
        device.light_m_key(3).unwrap();
        device.light_m_key(0).unwrap();
        device.transport.assert_script_done();
    }

    #[test]
    fn reads_the_keys_held() {
        let features = GameKeyFeatures {
            g: Some(5),
            m: Some(6),
            record: Some(7),
        };
        let read = |bytes: Vec<u8>| GameKeyEvent::decode(&Message::decode(&bytes).unwrap(), features);
        assert_eq!(read(long(5, 0, &[0x05, 0x01])), Some(GameKeyEvent::G(0x105)));
        assert_eq!(read(long(6, 0, &[0x02])), Some(GameKeyEvent::M(2)));
        assert_eq!(read(long(7, 0, &[1])), Some(GameKeyEvent::Record(true)));
        assert_eq!(read(long(8, 0, &[1])), None);
        assert_eq!(read(long(5, 0x1A, &[1])), None, "a reply to a request");
    }
}
