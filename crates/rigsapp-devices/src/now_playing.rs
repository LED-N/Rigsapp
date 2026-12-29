//! What plays on this PC: the title Windows shows with its volume (Spotify, a browser…), for the
//! screen of a keyboard and the home page. Windows says when it changes; nothing is asked in
//! between.

use rigsapp_core::screen::Track;

#[cfg(windows)]
pub use watch::{Cover, NowPlaying};

/// What a program plays, as the home page shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Playing {
    pub track: Track,
    /// The program, as Windows names it: see [`program`].
    pub program: String,
    /// What the program lets others do.
    pub can_pause: bool,
    pub can_go_back: bool,
    pub can_skip: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Plays, or pauses.
    Toggle,
    Previous,
    Next,
}

/// The program's name in the identity Windows gives it: "Spotify.exe", or
/// "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify" from the Store. Empty when it says nothing to
/// the user (Firefox gives a number).
#[cfg_attr(not(windows), allow(dead_code))]
fn program(identity: &str) -> &str {
    let name = identity.rsplit(['!', '\\']).next().unwrap_or_default();
    let end = name.len().saturating_sub(4);
    let name = match name.get(end..) {
        Some(ending) if ending.eq_ignore_ascii_case(".exe") => &name[..end],
        _ => name,
    };
    // "Chrome", or a site installed from it: "Chrome._crx_abc".
    let name = name.split('.').next().unwrap_or_default();
    let number = name.len() >= 8 && name.chars().all(|c| c.is_ascii_hexdigit());
    if number || name.eq_ignore_ascii_case("app") {
        ""
    } else {
        name
    }
}

/// Only on Windows; elsewhere nothing plays.
#[cfg(not(windows))]
pub struct NowPlaying;

#[cfg(not(windows))]
impl NowPlaying {
    pub fn start(_changed: impl Fn() + Clone + Send + Sync + 'static) -> Result<Self, String> {
        Err("only on Windows".to_owned())
    }

    pub fn track(&mut self) -> Option<Track> {
        None
    }

    pub fn playing(&mut self) -> Result<Option<Playing>, String> {
        Ok(None)
    }

    pub fn cover(&self) -> Option<Cover> {
        None
    }

    pub fn control(&self, _control: Control) {}
}

#[cfg(not(windows))]
pub struct Cover;

#[cfg(not(windows))]
impl Cover {
    pub fn read(self, _side: u32) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(windows)]
mod watch {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use windows::Foundation::TypedEventHandler;
    use windows::Graphics::Imaging::{
        BitmapAlphaMode, BitmapBounds, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
        ColorManagementMode, ExifOrientationMode,
    };
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackControls as Controls,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
    };
    use windows::core::{Error, HRESULT, Result, RuntimeType};
    use windows_future::{AsyncOperationCompletedHandler, IAsyncOperation};

    use super::{Control, Playing, Track, program};

    /// How long the program that plays may take to tell its title.
    const TITLE_WAIT: Duration = Duration::from_secs(1);
    /// The same for its cover, which it may have to download first.
    const COVER_WAIT: Duration = Duration::from_secs(4);
    /// `ERROR_TIMEOUT`, as an `HRESULT`.
    const TIMED_OUT: HRESULT = HRESULT(0x8007_05B4_u32 as i32);

    /// Waits for the program's answer, not beyond `until`: it may be slow, or stuck.
    fn wait<T: RuntimeType + 'static>(asked: &IAsyncOperation<T>, until: Instant) -> Result<T> {
        let (sender, answered) = mpsc::sync_channel(1);
        // Called at once when the answer is already there.
        asked.SetCompleted(&AsyncOperationCompletedHandler::new(move |_, _| {
            let _ = sender.try_send(());
            Ok(())
        }))?;
        let left = until.saturating_duration_since(Instant::now());
        if answered.recv_timeout(left).is_err() {
            let _ = asked.Cancel();
            return Err(Error::from_hresult(TIMED_OUT));
        }
        asked.GetResults()
    }

    /// Listens to a session; returns what stops it: the numbers of its two events.
    type Listen = Box<dyn Fn(&Session) -> Result<(i64, i64)>>;

    /// A session listened to, and what stops listening.
    struct Listened {
        session: Session,
        media: i64,
        playback: i64,
    }

    impl Drop for Listened {
        fn drop(&mut self) {
            // A session that is over refuses: nothing left to stop then.
            let _ = self.session.RemoveMediaPropertiesChanged(self.media);
            let _ = self.session.RemovePlaybackInfoChanged(self.playback);
        }
    }

    /// Watches what plays, until dropped.
    pub struct NowPlaying {
        manager: Manager,
        current: i64,
        session: Option<Listened>,
        listen: Listen,
    }

    impl Drop for NowPlaying {
        fn drop(&mut self) {
            let _ = self.manager.RemoveCurrentSessionChanged(self.current);
        }
    }

    impl NowPlaying {
        /// `changed` is called, from any thread, when [`NowPlaying::track`] may have changed.
        pub fn start(changed: impl Fn() + Clone + Send + Sync + 'static) -> std::result::Result<Self, String> {
            Self::open(changed).map_err(|error| error.message())
        }

        fn open(changed: impl Fn() + Clone + Send + Sync + 'static) -> Result<Self> {
            let manager = Manager::RequestAsync()?.join()?;
            let tell = changed.clone();
            let current = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                tell();
                Ok(())
            }))?;
            Ok(Self {
                manager,
                current,
                session: None,
                listen: Box::new(move |session| {
                    let (tell, tell_playback) = (changed.clone(), changed.clone());
                    let media = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                        tell();
                        Ok(())
                    }))?;
                    let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                        tell_playback();
                        Ok(())
                    }))?;
                    Ok((media, playback))
                }),
            })
        }

        /// The session Windows shows now, listened to.
        fn follow(&mut self) -> Option<Session> {
            // No session: Windows answers with an error ("no value").
            let Ok(session) = self.manager.GetCurrentSession() else {
                self.session = None;
                return None;
            };
            if self.session.as_ref().is_none_or(|listened| listened.session != session) {
                self.session = (self.listen)(&session).ok().map(|(media, playback)| Listened {
                    session: session.clone(),
                    media,
                    playback,
                });
            }
            Some(session)
        }

        /// What plays now, or is paused. Asks Windows: a few milliseconds.
        pub fn track(&mut self) -> Option<Track> {
            let session = self.follow()?;
            read(&session).ok().filter(|track| !track.title.is_empty())
        }

        /// The same, with its program and what can be asked of it. An error: the program did not
        /// answer, it may still play.
        pub fn playing(&mut self) -> std::result::Result<Option<Playing>, String> {
            let Some(session) = self.follow() else {
                return Ok(None);
            };
            let track = read(&session).map_err(|error| error.message())?;
            if track.title.is_empty() {
                return Ok(None);
            }
            let controls = session.GetPlaybackInfo().and_then(|info| info.Controls());
            let can = |ask: fn(&Controls) -> Result<bool>| controls.as_ref().is_ok_and(|c| ask(c).unwrap_or_default());
            Ok(Some(Playing {
                track,
                program: session
                    .SourceAppUserModelId()
                    .map(|identity| program(&identity.to_string()).to_owned())
                    .unwrap_or_default(),
                can_pause: can(Controls::IsPlayPauseToggleEnabled),
                can_go_back: can(Controls::IsPreviousEnabled),
                can_skip: can(Controls::IsNextEnabled),
            }))
        }

        /// The cover of what plays: not read yet, because that may take seconds.
        pub fn cover(&self) -> Option<Cover> {
            self.session.as_ref().map(|listened| Cover(listened.session.clone()))
        }

        /// Asks the program, without waiting for its answer: it may refuse, or take seconds to
        /// say yes. What changes comes back through `changed`.
        pub fn control(&self, control: Control) {
            let Ok(session) = self.manager.GetCurrentSession() else {
                return;
            };
            let _ = match control {
                Control::Toggle => session.TryTogglePlayPauseAsync(),
                Control::Previous => session.TrySkipPreviousAsync(),
                Control::Next => session.TrySkipNextAsync(),
            };
        }
    }

    /// The cover of what a program plays, to read on any thread.
    pub struct Cover(Session);

    impl Cover {
        /// Cut square: `side` pixels wide, red, green, blue and an opacity of 255. `None`: the
        /// program gives none, or not in time.
        pub fn read(self, side: u32) -> Option<Vec<u8>> {
            let until = Instant::now() + COVER_WAIT;
            let mut pixels = self
                .pixels(side, until)
                .ok()
                .filter(|pixels| pixels.len() == (side * side * 4) as usize)?;
            pixels.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 255);
            Some(pixels)
        }

        fn pixels(&self, side: u32, until: Instant) -> Result<Vec<u8>> {
            let media = wait(&self.0.TryGetMediaPropertiesAsync()?, until)?;
            let file = wait(&media.Thumbnail()?.OpenReadAsync()?, until)?;
            let decoder = wait(&BitmapDecoder::CreateAsync(&file)?, until)?;
            let (width, height) = (decoder.PixelWidth()?.max(1), decoder.PixelHeight()?.max(1));
            let scale = f64::from(side) / f64::from(width.min(height));
            let scaled = |length: u32| ((f64::from(length) * scale).round() as u32).max(side);
            let transform = BitmapTransform::new()?;
            transform.SetScaledWidth(scaled(width))?;
            transform.SetScaledHeight(scaled(height))?;
            transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
            transform.SetBounds(BitmapBounds {
                X: (scaled(width) - side) / 2,
                Y: (scaled(height) - side) / 2,
                Width: side,
                Height: side,
            })?;
            let pixels = decoder.GetPixelDataTransformedAsync(
                BitmapPixelFormat::Rgba8,
                BitmapAlphaMode::Ignore,
                &transform,
                ExifOrientationMode::IgnoreExifOrientation,
                ColorManagementMode::DoNotColorManage,
            )?;
            Ok(wait(&pixels, until)?.DetachPixelData()?.to_vec())
        }
    }

    fn read(session: &Session) -> Result<Track> {
        let playing = session.GetPlaybackInfo()?.PlaybackStatus()? == PlaybackStatus::Playing;
        let media = wait(&session.TryGetMediaPropertiesAsync()?, Instant::now() + TITLE_WAIT)?;
        Ok(Track {
            title: media.Title()?.to_string(),
            artist: media.Artist()?.to_string(),
            playing,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::program;

    #[test]
    fn a_program_is_named_as_the_user_knows_it() {
        let names = [
            ("Spotify.exe", "Spotify"),
            ("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Spotify"),
            ("Chrome", "Chrome"),
            ("Chrome._crx_cinhimbnkkaeohfgghhkl", "Chrome"),
            ("C:\\Program Files\\VLC\\vlc.exe", "vlc"),
            ("308046B0AF4A39CB", ""),
            ("Some.Player_8wekyb3d8bbwe!App", ""),
            ("", ""),
        ];
        for (identity, name) in names {
            assert_eq!(program(identity), name, "{identity}");
        }
    }
}
