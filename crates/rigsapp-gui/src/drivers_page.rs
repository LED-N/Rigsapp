//! The driver card at the foot of each device's page (`ui/drivers.slint`).
//!
//! The window asks Windows itself, on threads that end with their answer: nothing runs while
//! the user asks for nothing. One look at Windows Update answers for every device: it is kept
//! until the window closes. Installing goes through this same program, started again as
//! administrator ([`serve_installation`]).

use std::cell::RefCell;

use rigsapp_core::log;
use rigsapp_devices::drivers::{self, DriverId, DriverNode, Offer, Outcome, Problem, Target};
use slint::ComponentHandle;

use crate::hardware_page::update_list;
use crate::view::Home;
use crate::{AppWindow, DriverOffer, Drivers, Overview, Webcam, with_controller};

const MOUSE: i32 = 2;
const KEYBOARD: i32 = 3;
const CONTROLLERS: i32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Busy {
    #[default]
    No,
    Checking,
    Installing,
}

/// What the card knows, on the window's thread.
#[derive(Debug, Default)]
struct Desk {
    page: i32,
    /// The page's device.
    targets: Vec<Target>,
    nodes: Vec<DriverNode>,
    /// `None`: Windows Update was not asked.
    offers: Option<Vec<Offer>>,
    busy: Busy,
    /// How the last action ended, for the device it was made on.
    ended: Option<(Vec<Target>, Ended)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    Installation(Outcome),
    /// The installation could not even start.
    NotStarted,
    Search(Problem),
}

thread_local! {
    static DESK: RefCell<Desk> = RefCell::default();
}

/// This program was started by [`drivers::install`]: installs, and gives the exit code. `None`:
/// an ordinary start.
#[cfg(windows)]
pub fn serve_installation() -> Option<u32> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (first, rest) = arguments.split_first()?;
    if first != drivers::INSTALL_ARGUMENT {
        return None;
    }
    let _ = log::open("drivers.log");
    log::log_panics();
    let Some(wanted) = drivers::requested(rest) else {
        log::line("Not the numbers of drivers: nothing installed.");
        // E_INVALIDARG.
        return Some(0x8007_0057);
    };
    Some(drivers::install_now(&wanted))
}

pub fn connect(window: &AppWindow) {
    let page = window.global::<Drivers>();
    let demo = window.get_demo();
    let weak = window.as_weak();
    page.on_show(move |page| {
        // Slint may report while the controller is busy updating the window: asked at the event
        // loop's next turn.
        let weak = weak.clone();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            if let Some(window) = weak.upgrade() {
                show(&window, page);
            }
        });
    });
    let weak = window.as_weak();
    page.on_check(move || {
        let Some(window) = weak.upgrade() else { return };
        if !begin(&window, Busy::Checking) {
            return;
        }
        if demo {
            return searched(&window, Ok(vec![demo_offer()]));
        }
        work(&window, search, searched);
    });
    let weak = window.as_weak();
    page.on_install(move || {
        let Some(window) = weak.upgrade() else { return };
        let wanted = DESK.with_borrow(Desk::to_install);
        if wanted.is_empty() || !begin(&window, Busy::Installing) {
            return;
        }
        if demo {
            return installed(&window, &wanted, Ended::Installation(Outcome::Installed), None);
        }
        work(
            &window,
            move || {
                let ended = install(&wanted);
                (wanted, ended, read_nodes())
            },
            |window, (wanted, ended, nodes)| installed(window, &wanted, ended, Some(nodes)),
        );
    });
    page.on_open_windows_update(move || {
        if !demo {
            let _ = std::process::Command::new("explorer.exe")
                .arg("ms-settings:windowsupdate-optionalupdates")
                .spawn();
        }
    });
}

/// Runs `job` on a thread of its own, then `then` with its answer on the window's.
fn work<T: Send + 'static>(
    window: &AppWindow,
    job: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(&AppWindow, T) + Send + 'static,
) {
    let weak = window.as_weak();
    let started = std::thread::Builder::new()
        .name("windows drivers".to_owned())
        .spawn(move || {
            let answer = job();
            let _ = weak.upgrade_in_event_loop(move |window| then(&window, answer));
        });
    if let Err(error) = started {
        log::line(format_args!("The drivers' thread did not start ({error})."));
        DESK.with_borrow_mut(|desk| {
            desk.busy = Busy::No;
            desk.ended = Some((desk.targets.clone(), Ended::NotStarted));
        });
        display(window);
    }
}

fn read_nodes() -> Vec<DriverNode> {
    drivers::nodes().unwrap_or_else(|error| {
        log::line(format_args!("Drivers not read: {error}"));
        Vec::new()
    })
}

#[cfg(windows)]
fn search() -> Result<Vec<Offer>, Problem> {
    drivers::search()
}

#[cfg(not(windows))]
fn search() -> Result<Vec<Offer>, Problem> {
    Err(Problem::Disabled)
}

#[cfg(windows)]
fn install(wanted: &[DriverId]) -> Ended {
    match drivers::install(wanted) {
        Ok(outcome) => Ended::Installation(outcome),
        Err(error) => {
            log::line(format_args!("The installation did not start: {error}"));
            Ended::NotStarted
        }
    }
}

#[cfg(not(windows))]
fn install(_: &[DriverId]) -> Ended {
    Ended::NotStarted
}

/// The page or its device changed: which one it is, then its driver as Windows has it now.
fn show(window: &AppWindow, page: i32) {
    let mut targets = Vec::new();
    with_controller(|controller| {
        let webcam = window.global::<Webcam>();
        let camera = usize::try_from(webcam.get_selected())
            .ok()
            .and_then(|index| slint::Model::row_data(&webcam.get_cameras(), index))
            .unwrap_or_default();
        targets = targets_of(
            page,
            &controller.home,
            &window.global::<Overview>().get_headset(),
            &camera,
        );
    });
    DESK.with_borrow_mut(|desk| {
        desk.page = page;
        desk.targets = targets;
    });
    if window.get_demo() {
        DESK.with_borrow_mut(|desk| {
            desk.targets = vec![Target::Usb(0, page as u16)];
            desk.nodes = vec![demo_node(page)];
        });
        return display(window);
    }
    // At once, with what is known: another device's driver does not stay on screen.
    display(window);
    work(window, read_nodes, |window, nodes| {
        DESK.with_borrow_mut(|desk| desk.nodes = nodes);
        display(window);
    });
}

fn targets_of(page: i32, home: &Home, headset: &str, camera: &str) -> Vec<Target> {
    let inventory = home.inventory();
    let usb = |wanted: &dyn Fn(&rigsapp_core::inventory::Entry) -> bool| -> Vec<Target> {
        inventory
            .iter()
            .filter(|entry| wanted(entry))
            .filter_map(|entry| Target::usb(entry.usb_id.as_deref()?))
            .collect()
    };
    let named = |class: &'static [&'static str], name: &str| {
        if name.is_empty() {
            return Vec::new();
        }
        vec![Target::Named {
            class,
            name: name.to_owned(),
        }]
    };
    let model = |id: Option<&str>| {
        let Some(id) = id else { return Vec::new() };
        let own = usb(&|entry| entry.model.as_deref() == Some(id));
        if !own.is_empty() || !inventory.iter().any(|entry| entry.model.as_deref() == Some(id)) {
            return own;
        }
        // Behind a receiver: Windows only knows the receiver, and gives it the driver.
        usb(&|entry| entry.kind == "hid++")
    };
    match page {
        crate::MICROPHONE_PAGE => named(&["AudioEndpoint"], home.microphone_name().unwrap_or_default()),
        MOUSE => model(home.mouse().map(|device| device.id.as_str())),
        KEYBOARD => model(home.keyboard().map(|device| device.id.as_str())),
        CONTROLLERS => usb(&|entry| entry.kind == "gamepad"),
        crate::HEADSET_PAGE => usb(&|entry| entry.kind == "headset" && entry.name == headset),
        page if page >= crate::logitech_page::FIRST_PAGE => {
            let name = home.logitech_device(page).map_or("", |device| device.name.as_str());
            let own = usb(&|entry| entry.name.eq_ignore_ascii_case(name));
            if own.is_empty() {
                // Behind a receiver, as above.
                usb(&|entry| entry.kind == "hid++")
            } else {
                own
            }
        }
        crate::webcam_page::PAGE => named(&["Camera", "Image"], camera),
        _ => Vec::new(),
    }
}

/// `false`: something is already going on.
fn begin(window: &AppWindow, busy: Busy) -> bool {
    let free = DESK.with_borrow_mut(|desk| {
        let free = desk.busy == Busy::No;
        if free {
            desk.busy = busy;
            desk.ended = None;
        }
        free
    });
    if free {
        display(window);
    }
    free
}

fn searched(window: &AppWindow, answer: Result<Vec<Offer>, Problem>) {
    DESK.with_borrow_mut(|desk| {
        desk.busy = Busy::No;
        match answer {
            Ok(offers) => {
                log::line(format_args!(
                    "Windows Update has {} driver(s) for this PC, {} for this page's device.",
                    offers.len(),
                    drivers::offers(&desk.device(), &offers).len()
                ));
                desk.offers = Some(offers);
            }
            Err(problem) => {
                log::line(format_args!("Drivers not looked for: {problem}."));
                desk.offers = None;
                desk.ended = Some((desk.targets.clone(), Ended::Search(problem)));
            }
        }
    });
    display(window);
}

fn installed(window: &AppWindow, wanted: &[DriverId], ended: Ended, nodes: Option<Vec<DriverNode>>) {
    log::line(format_args!("Drivers installation: {ended:?}."));
    DESK.with_borrow_mut(|desk| {
        desk.busy = Busy::No;
        if matches!(ended, Ended::Installation(Outcome::Installed | Outcome::Restart))
            && let Some(offers) = &mut desk.offers
        {
            offers.retain(|offer| !wanted.contains(&offer.id));
        }
        if let Some(nodes) = nodes {
            desk.nodes = nodes;
        }
        desk.ended = Some((desk.targets.clone(), ended));
    });
    display(window);
}

impl Desk {
    fn device(&self) -> Vec<&DriverNode> {
        drivers::device(&self.nodes, &self.targets)
    }

    fn page_offers(&self) -> Vec<&Offer> {
        drivers::offers(&self.device(), self.offers.as_deref().unwrap_or_default())
    }

    /// Nothing while one has a licence only the user can accept.
    fn to_install(&self) -> Vec<DriverId> {
        let offers = self.page_offers();
        if offers.iter().any(|offer| offer.licence) {
            return Vec::new();
        }
        offers.iter().map(|offer| offer.id.clone()).collect()
    }
}

fn date(days: Option<i32>) -> [slint::SharedString; 3] {
    days.map_or_else(Default::default, |days| {
        let (year, month, day) = drivers::civil(days);
        [
            format!("{day:02}").into(),
            format!("{month:02}").into(),
            year.to_string().into(),
        ]
    })
}

fn display(window: &AppWindow) {
    let card = window.global::<Drivers>();
    DESK.with_borrow(|desk| {
        let device = desk.device();
        let driver = drivers::shown(&device);
        card.set_known(driver.is_some());
        if let Some(driver) = driver {
            card.set_generic(drivers::generic(driver));
            card.set_provider(driver.provider.trim().into());
            card.set_version(driver.version.as_str().into());
            let [day, month, year] = date(driver.date);
            card.set_day(day);
            card.set_month(month);
            card.set_year(year);
        }
        let offers = desk.page_offers();
        card.set_licence(offers.iter().any(|offer| offer.licence));
        let rows = offers
            .iter()
            .map(|offer| {
                let [day, month, year] = date(offer.date);
                DriverOffer {
                    title: offer.title.as_str().into(),
                    provider: offer.provider.trim().into(),
                    day,
                    month,
                    year,
                }
            })
            .collect();
        update_list(card.get_offers(), rows, |list| card.set_offers(list));
        card.set_checked(desk.offers.is_some());
        card.set_busy(
            match desk.busy {
                Busy::No => "",
                Busy::Checking => "checking",
                Busy::Installing => "installing",
            }
            .into(),
        );
        let ended = desk
            .ended
            .as_ref()
            .filter(|(targets, _)| *targets == desk.targets)
            .map(|(_, ended)| *ended);
        let (result, code) = ended.map_or(("", None), words);
        card.set_result(result.into());
        card.set_code(code.map(|code| format!("0x{code:08X}")).unwrap_or_default().into());
    });
}

/// How the card names an end, and Windows' code when it has no name.
fn words(ended: Ended) -> (&'static str, Option<u32>) {
    match ended {
        Ended::Installation(Outcome::Installed) => ("installed", None),
        Ended::Installation(Outcome::Restart) => ("restart", None),
        Ended::Installation(Outcome::Refused) => ("refused", None),
        Ended::NotStarted => ("failed", None),
        Ended::Installation(Outcome::Failed(problem)) | Ended::Search(problem) => match problem {
            Problem::Offline => ("offline", None),
            Problem::Busy => ("busy", None),
            Problem::Disabled => ("disabled", None),
            Problem::Gone => ("gone", None),
            Problem::Other(code) => ("failed", Some(code)),
        },
    }
}

/// The demo's devices: the mouse has its maker's driver, and a newer one waits for it.
fn demo_node(page: i32) -> DriverNode {
    let mouse = page == MOUSE;
    DriverNode {
        instance: format!(r"USB\VID_0000&PID_{page:04X}\DEMO"),
        ids: vec![format!(r"USB\VID_0000&PID_{page:04X}")],
        driver: Some(drivers::InstalledDriver {
            provider: if mouse { "Logitech" } else { "Microsoft" }.to_owned(),
            version: if mouse { "1.1.84.7627" } else { "10.0.26100.10248" }.to_owned(),
            date: Some(if mouse { 20_511 } else { 13_320 }),
            inf: "demo.inf".to_owned(),
        }),
        ..DriverNode::default()
    }
}

fn demo_offer() -> Offer {
    Offer {
        id: DriverId::parse("00000000-0000-0000-0000-000000000000/1").expect("a GUID and a number"),
        title: "Logitech - Mouse - 1.1.92.8104".to_owned(),
        provider: "Logitech".to_owned(),
        hardware_id: format!(r"USB\VID_0000&PID_{MOUSE:04X}"),
        class: "OtherHardware".to_owned(),
        date: Some(20_780),
        licence: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desk() -> Desk {
        Desk {
            page: MOUSE,
            targets: vec![Target::Usb(0, MOUSE as u16)],
            nodes: vec![demo_node(MOUSE), demo_node(KEYBOARD)],
            offers: Some(vec![demo_offer()]),
            ..Desk::default()
        }
    }

    #[test]
    fn an_offer_goes_to_its_own_device_only() {
        let mut desk = desk();
        assert_eq!(desk.to_install(), [demo_offer().id]);
        desk.targets = vec![Target::Usb(0, KEYBOARD as u16)];
        assert!(desk.page_offers().is_empty() && desk.to_install().is_empty());
    }

    #[test]
    fn a_licence_is_the_users_to_accept() {
        let mut desk = desk();
        desk.offers.as_mut().unwrap()[0].licence = true;
        assert_eq!(desk.page_offers().len(), 1);
        assert!(desk.to_install().is_empty());
    }

    #[test]
    fn nothing_plugged_in_is_no_device() {
        for page in 0..=10 {
            assert!(targets_of(page, &Home::default(), "", "").is_empty(), "{page}");
        }
    }
}
