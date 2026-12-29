//! What a small screen shows now: which page, drawn with what the PC knows. For the screen of a
//! keyboard ([`crate::tuned_worker`]) and that of a headset's station
//! ([`crate::station_screens`]). No Win32 here.
//!
//! Windows says what plays, and the PC is measured, only while a page shows it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rigsapp_core::screen::{Canvas, Facts, Page, Screen, Track};
use rigsapp_core::{language, local_time};
use rigsapp_devices::now_playing::NowPlaying;

/// Between two measures of the PC.
const MEASURE: Duration = Duration::from_secs(2);

/// Says what plays, each time it is asked; dropped, it no longer listens.
pub(crate) type Player = Box<dyn FnMut() -> Option<Track>>;

/// Windows' player: calls `changed` each time what plays changes.
pub(crate) fn windows_player(changed: impl Fn() + Clone + Send + Sync + 'static) -> Option<Player> {
    let mut playing = NowPlaying::start(changed).ok()?;
    Some(Box::new(move || playing.track()))
}

type Changed = Arc<dyn Fn() + Send + Sync>;

pub(crate) struct Pages {
    pub(crate) facts: Facts,
    /// Called when what plays changed: then [`Pages::hear_track`], on the thread of the pages.
    changed: Changed,
    /// Starts listening to what plays (the tests have a silent one: a PC may be playing).
    player: fn(Changed) -> Option<Player>,
    pub(crate) music: Option<Player>,
    measures: Measures,
    /// The page shown, and since when.
    page: usize,
    pub(crate) page_since: Option<Instant>,
    /// Since when its animation runs: a page alone starts its stay again, not its animation.
    moving_since: Option<Instant>,
}

impl Pages {
    pub(crate) fn new(changed: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            facts: Facts::default(),
            changed: Arc::new(changed),
            player: |changed| windows_player(move || changed()),
            music: None,
            measures: Measures::default(),
            page: 0,
            page_since: None,
            moving_since: None,
        }
    }

    /// Hears nothing of what this PC plays.
    #[cfg(test)]
    pub(crate) fn silent(&mut self) {
        self.player = |_| Some(Box::new(|| None));
    }

    /// Another screen was set: from its first page.
    pub(crate) fn start_again(&mut self) {
        self.page = 0;
        self.page_since = None;
        self.moving_since = None;
    }

    pub(crate) fn hear_track(&mut self) {
        self.facts.track = self.music.as_mut().and_then(|playing| playing());
    }

    /// Nothing is drawn for now.
    pub(crate) fn rest(&mut self, screen: &Screen) {
        self.listen_to_music(screen);
    }

    /// The picture to show now, and how long until it may change (`None`: only when something is
    /// said). `None`: no page has anything to show.
    pub(crate) fn draw(&mut self, screen: &Screen, now: Instant) -> Option<(Canvas, Option<Duration>)> {
        self.listen_to_music(screen);
        let (time, milliseconds) = local_time::now();
        self.facts.now = time;
        self.facts.french = language::is_french();
        let (page, turn) = self.turn(screen, now)?;
        if *page == Page::System {
            self.measures.take(now, &mut self.facts);
        } else {
            self.measures = Measures::default();
        }
        let since = *self.moving_since.get_or_insert(now);
        self.facts.shown_ms = u64::try_from(now.saturating_duration_since(since).as_millis()).unwrap_or(0);
        let frame = page.frame(self.facts.shown_ms).filter(|_| page.moves());
        let frame = frame.map(|(_, wait)| Duration::from_millis(wait));
        let canvas = page.draw(&self.facts);
        // Just after the clock turns, not just before.
        let change = page
            .refresh(time)
            .map(|seconds| Duration::from_millis((u64::from(seconds) * 1000).saturating_sub(milliseconds.into()) + 15));
        Some((canvas, [change, turn, frame].into_iter().flatten().min()))
    }

    /// The page to show now, and how long until the next one (`None`: the only one with
    /// something to show). `None`: no page has.
    pub(crate) fn turn<'a>(&mut self, screen: &'a Screen, now: Instant) -> Option<(&'a Page, Option<Duration>)> {
        let full = |index: usize| !screen.pages[index].is_empty(&self.facts);
        let count = screen.pages.len();
        let current = self.page.min(count - 1);
        let stay = Duration::from_secs(u64::from(screen.stay));
        let since = self.page_since.unwrap_or(now);
        let next = (1..=count)
            .map(|step| (current + step) % count)
            .find(|&index| full(index))?;
        let over = now.saturating_duration_since(since) >= stay;
        if (over || !full(current)) && next != current {
            self.page = next;
            self.page_since = Some(now);
            self.moving_since = Some(now);
        } else {
            self.page = current;
            self.page_since = Some(if over { now } else { since });
        }
        let several = (0..count).filter(|&index| full(index)).count() > 1;
        let left = stay.saturating_sub(now.saturating_duration_since(self.page_since.unwrap_or(now)));
        Some((&screen.pages[self.page], several.then_some(left)))
    }

    /// Windows tells what plays only while a page shows it.
    fn listen_to_music(&mut self, screen: &Screen) {
        let wanted = screen.pages.contains(&Page::Music);
        if wanted && self.music.is_none() {
            self.music = (self.player)(self.changed.clone());
            self.hear_track();
        } else if !wanted {
            self.music = None;
        }
    }
}

/// The PC's load, measured while a page shows it.
#[derive(Default)]
pub(crate) struct Measures {
    #[cfg(windows)]
    monitor: Option<rigsapp_devices::sensors::Monitor>,
    last: Option<Instant>,
}

impl Measures {
    pub(crate) fn take(&mut self, now: Instant, facts: &mut Facts) {
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < MEASURE)
        {
            return;
        }
        self.last = Some(now);
        #[cfg(windows)]
        {
            let percent = |value: u32| value.min(100) as u8;
            let measured = self.monitor.get_or_insert_default().sample();
            facts.processor = measured.cpu_load.map(percent);
            facts.memory = (measured.total_mib > 0)
                .then(|| percent((measured.used_mib * 100 / measured.total_mib).try_into().unwrap_or(100)));
            // The card that works, rather than the processor's own graphics.
            let card = measured
                .graphics
                .iter()
                .max_by_key(|card| (card.load, card.dedicated_mib));
            facts.graphics = card.and_then(|card| card.load).map(percent);
            facts.graphics_heat = card
                .and_then(|card| card.temperature)
                .and_then(|heat| i16::try_from(heat).ok());
        }
        #[cfg(not(windows))]
        let _ = facts;
    }
}
