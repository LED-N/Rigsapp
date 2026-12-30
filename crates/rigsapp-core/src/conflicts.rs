//! Detection of vendor software that may fight with Rigsapp over a device.
//!
//! Vendor tools (G HUB, iCUE…) keep talking to their devices in the background and can
//! re-apply their own settings over Rigsapp's. Rigsapp cannot stop them (no admin rights,
//! no driver), but it can warn the user.

use crate::process_list;

/// A vendor application that drives devices Rigsapp also manages.
#[derive(Debug, PartialEq, Eq)]
pub struct VendorApp {
    pub name: &'static str,
    /// USB vendor ID of the devices this application drives.
    pub vendor_id: u16,
    /// Executable names of its processes, compared case-insensitively.
    pub process_names: &'static [&'static str],
}

/// Vendor applications Rigsapp knows how to detect.
pub const VENDOR_APPS: &[VendorApp] = &[
    VendorApp {
        name: "Logitech G HUB",
        vendor_id: 0x046D,
        process_names: &["lghub.exe", "lghub_agent.exe", "lghub_system_tray.exe"],
    },
    // Process names from documentation, not yet seen on a machine with iCUE installed: to
    // check when one is available. Any one of them running counts as iCUE.
    VendorApp {
        name: "Corsair iCUE",
        vendor_id: 0x1B1C,
        process_names: &[
            "iCUE.exe",
            "Corsair.Service.exe",
            "iCUEDevicePluginHost.exe",
            "CueLLAccessService.exe",
            "Corsair.Service.CpuIdRemote64.exe",
        ],
    },
    // From documentation too.
    VendorApp {
        name: "SteelSeries GG",
        vendor_id: 0x1038,
        process_names: &["SteelSeriesGG.exe", "SteelSeriesEngine.exe", "SteelSeriesGGClient.exe"],
    },
    // From documentation too: NGENUITY, then its beta. HP's number, for all of HyperX.
    VendorApp {
        name: "HyperX NGENUITY",
        vendor_id: 0x03F0,
        process_names: &["NGENUITY.exe", "NGenuity2.exe", "NGenuity2Helper.exe"],
    },
    // From documentation too: Synapse 3, then 4.
    VendorApp {
        name: "Razer Synapse",
        vendor_id: 0x1532,
        process_names: &[
            "Razer Synapse 3.exe",
            "Razer Synapse Service.exe",
            "Razer Synapse Service Process.exe",
            "RazerAppEngine.exe",
        ],
    },
    // From documentation too, not seen running: coolers and fan hubs.
    VendorApp {
        name: "NZXT CAM",
        vendor_id: 0x1E71,
        process_names: &["NZXT CAM.exe", "cam_helper.exe"],
    },
    VendorApp {
        name: "L-Connect",
        vendor_id: 0x0CF2,
        process_names: &["L-Connect 3.exe", "L-Connect-Service.exe", "L-Connect.exe"],
    },
    // From documentation too, not seen running.
    VendorApp {
        name: "Wootility",
        vendor_id: 0x31E3,
        process_names: &["Wootility.exe"],
    },
    // From documentation too. Only its window: its service runs on every PC that has it, and
    // cannot be closed; what it sets stays in the device anyway.
    VendorApp {
        name: "Armoury Crate",
        vendor_id: 0x0B05,
        process_names: &["ArmouryCrate.exe"],
    },
    // As its installer names it.
    VendorApp {
        name: "Fnatic OP",
        vendor_id: 0x2F0E,
        process_names: &["Fnatic OP.exe"],
    },
    // From documentation too: the program behind "Attack Shark Driver v4".
    VendorApp {
        name: "Attack Shark Driver",
        vendor_id: 0x3151,
        process_names: &["iot_driver.exe", "Attack Shark Driver.exe"],
    },
    // From documentation too: the service of Flydigi's Space Station, for its two kinds of controllers.
    VendorApp {
        name: "Flydigi Space Station",
        vendor_id: 0x37D7,
        process_names: &["SpaceStationService.exe"],
    },
    VendorApp {
        name: "Flydigi Space Station",
        vendor_id: 0x04B4,
        process_names: &["SpaceStationService.exe"],
    },
    // From documentation too: the driver of AULA's keyboards, by their cable then their receiver.
    VendorApp {
        name: "AULA driver",
        vendor_id: 0x258A,
        process_names: &["OemDrv.exe"],
    },
    VendorApp {
        name: "AULA driver",
        vendor_id: 0x3554,
        process_names: &["OemDrv.exe"],
    },
    // Known by name only, never seen running next to Rigsapp.
    VendorApp {
        name: "ROCCAT Swarm",
        vendor_id: 0x1E7D,
        process_names: &["ROCCAT_Swarm.exe", "ROCCAT_Swarm_Monitor.exe"],
    },
    VendorApp {
        name: "MasterPlus+",
        vendor_id: 0x2516,
        process_names: &["MasterPlus.exe", "MasterPlusApp.exe"],
    },
];

/// A vendor application found running, with the processes that gave it away.
#[derive(Debug, PartialEq, Eq)]
pub struct RunningVendorApp {
    pub app: &'static VendorApp,
    pub processes: Vec<&'static str>,
}

/// Vendor applications currently running that drive devices of `vendor_id`.
pub fn running_vendor_apps(vendor_id: u16) -> std::io::Result<Vec<RunningVendorApp>> {
    let processes: Vec<String> = process_list::running_processes()?
        .into_iter()
        .map(|process| process.name)
        .collect();
    Ok(match_vendor_apps(vendor_id, &processes))
}

/// Matches a list of running executable names against [`VENDOR_APPS`].
pub fn match_vendor_apps(vendor_id: u16, processes: &[String]) -> Vec<RunningVendorApp> {
    VENDOR_APPS
        .iter()
        .filter(|app| app.vendor_id == vendor_id)
        .filter_map(|app| {
            let running: Vec<&'static str> = app
                .process_names
                .iter()
                .copied()
                .filter(|name| processes.iter().any(|process| process.eq_ignore_ascii_case(name)))
                .collect();
            (!running.is_empty()).then_some(RunningVendorApp {
                app,
                processes: running,
            })
        })
        .collect()
}

/// Written so: `gcc.exe` is a compiler.
const GIGABYTE_CONTROL_CENTER: &str = "GCC.exe";

/// Programs that drive the lights of a motherboard, by its maker. From documentation, not seen
/// running: a name that is wrong only means no warning.
const BOARD_LIGHT_APPS: &[(&str, &str, &[&str])] = &[
    ("ASUS", "Aura Sync", &["LightingService.exe", "ArmouryCrate.exe"]),
    (
        "MSI",
        "Mystic Light",
        &["Mystic_Light_Service.exe", "MysticLight.exe", "LEDKeeper2.exe"],
    ),
    ("Gigabyte", "RGB Fusion", &["RGBFusion.exe", "SelLedV2.exe"]),
    ("Gigabyte", "Gigabyte Control Center", &[GIGABYTE_CONTROL_CENTER]),
    ("ASRock", "Polychrome Sync", &["AsrPolychromeRGB.exe"]),
];

/// The program running that drives the lights of a motherboard of `maker`.
pub fn running_board_light_app(maker: &str) -> std::io::Result<Option<&'static str>> {
    let processes = process_list::running_processes()?;
    Ok(match_board_light_app(
        maker,
        processes.iter().map(|process| process.name.as_str()),
    ))
}

fn match_board_light_app<'a>(maker: &str, processes: impl Iterator<Item = &'a str> + Clone) -> Option<&'static str> {
    let runs = |name: &str| {
        processes.clone().any(|process| match name {
            GIGABYTE_CONTROL_CENTER => process == name,
            _ => process.eq_ignore_ascii_case(name),
        })
    };
    let any_maker = [("OpenRGB", "OpenRGB.exe"), ("SignalRGB", "SignalRgb.exe")];
    if let Some((app, _)) = any_maker.into_iter().find(|(_, name)| runs(name)) {
        return Some(app);
    }
    BOARD_LIGHT_APPS
        .iter()
        .find(|(of, _, names)| *of == maker && names.iter().any(|name| runs(name)))
        .map(|(_, app, _)| *app)
}

/// Anti-cheats that may refuse a driver such as PawnIO, and what gives them away. FACEIT says so
/// of its older versions. Of Vanguard, only hearsay was found: Riot names no driver, and says to
/// uninstall the one its error message shows.
const STRICT_ANTI_CHEATS: &[(&str, &[&str])] = &[
    ("Vanguard (Valorant, League of Legends)", &["vgc.exe", "vgtray.exe"]),
    ("FACEIT", &["faceitservice.exe", "faceit.exe", "faceitclient.exe"]),
];

/// The anti-cheat running that may refuse a driver, by the name to show.
pub fn running_strict_anti_cheat() -> std::io::Result<Option<&'static str>> {
    let processes = process_list::running_processes()?;
    Ok(match_strict_anti_cheat(
        processes.iter().map(|process| process.name.as_str()),
    ))
}

fn match_strict_anti_cheat<'a>(processes: impl Iterator<Item = &'a str> + Clone) -> Option<&'static str> {
    let runs = |names: &[&str]| {
        let mut processes = processes.clone();
        processes.any(|process| names.iter().any(|name| process.eq_ignore_ascii_case(name)))
    };
    STRICT_ANTI_CHEATS
        .iter()
        .find_map(|(shown, names)| runs(names).then_some(*shown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_an_anti_cheat_that_may_refuse_a_driver() {
        let found = |processes: &[&'static str]| match_strict_anti_cheat(processes.iter().copied());
        assert_eq!(
            found(&["explorer.exe", "VGTray.exe"]),
            Some("Vanguard (Valorant, League of Legends)")
        );
        assert_eq!(found(&["faceitservice.exe"]), Some("FACEIT"));
        assert_eq!(found(&["explorer.exe"]), None);
    }

    #[test]
    fn finds_the_program_that_lights_a_motherboard() {
        let found = |maker, process: &'static str| match_board_light_app(maker, std::iter::once(process));
        assert_eq!(found("Gigabyte", "GCC.exe"), Some("Gigabyte Control Center"));
        assert_eq!(found("Gigabyte", "gcc.exe"), None, "a compiler");
        assert_eq!(found("Gigabyte", "rgbfusion.exe"), Some("RGB Fusion"));
        assert_eq!(found("ASUS", "GCC.exe"), None);
        assert_eq!(found("ASUS", "openrgb.exe"), Some("OpenRGB"));
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn detects_g_hub_case_insensitively() {
        let processes = names(&["explorer.exe", "LGHUB_AGENT.EXE", "lghub_system_tray.exe"]);
        let found = match_vendor_apps(0x046D, &processes);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].app.name, "Logitech G HUB");
        assert_eq!(found[0].processes, ["lghub_agent.exe", "lghub_system_tray.exe"]);
    }

    #[test]
    fn ignores_apps_of_other_vendors() {
        let processes = names(&["lghub_agent.exe"]);
        assert!(match_vendor_apps(0x1B1C, &processes).is_empty());
    }

    #[test]
    fn detects_icue_for_corsair_devices() {
        let processes = names(&["explorer.exe", "icue.exe"]);
        let found = match_vendor_apps(0x1B1C, &processes);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].app.name, "Corsair iCUE");
        assert!(match_vendor_apps(0x046D, &processes).is_empty());
    }

    #[test]
    fn reports_nothing_when_no_vendor_app_runs() {
        let processes = names(&["explorer.exe", "lghub_updater.exe"]);
        assert!(match_vendor_apps(0x046D, &processes).is_empty());
    }
}
