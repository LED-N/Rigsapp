//! Isolate gamepad drivers, focus handling and virtual targets from voice DSP.
//! The parent supplies validated preferences on stdin. EOF releases all inputs.
#[cfg(windows)]
mod generic;
#[cfg(windows)]
mod library;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod worker;

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    use rigsapp_core::gamepad::{Context, Family};
    use rigsapp_core::{process_list, single_instance};
    match std::env::args().nth(1).as_deref() {
        Some("--worker") => {
            let Some(_lock) = single_instance::acquire(r"Local\Rigsapp.Controllers")? else {
                return Err(std::io::Error::other("gamepad worker already running"));
            };
            worker::run()
        }
        Some("--library") => {
            let mode = match std::env::args().nth(2).as_deref() {
                Some("running") => 0,
                Some("installed") => 1,
                Some("browse") => 2,
                _ => return Err(std::io::Error::other("expected running, installed or browse")),
            };
            let choices = library::choices(mode)?;
            serde_json::to_writer(std::io::stdout().lock(), &choices)?;
            Ok(())
        }
        // Same checks as --diagnose without opening even a metadata handle to a pad.
        Some("--environment") => {
            let processes = process_list::running_processes()?;
            let context = Context::from_processes(&processes, 0, Family::All);
            serde_json::to_writer(
                std::io::stdout().lock(),
                &(native::driver_present(), context.steam, context.other_mapper),
            )?;
            Ok(())
        }
        Some("--diagnose") => {
            let processes = process_list::running_processes()?;
            let context = Context::from_processes(&processes, 0, Family::All);
            let devices = rigsapp_hid::listing::HidList::all()?;
            let valve = devices.collections().filter(|c| rigsapp_hid::gamepad::valve(c)).count();
            let classic = devices
                .collections()
                .filter(|c| rigsapp_hid::gamepad::classic(c))
                .count();
            let mut reports = std::collections::BTreeMap::new();
            for lengths in devices
                .collections()
                .filter_map(rigsapp_hid::gamepad::valve_report_sizes)
            {
                *reports.entry(lengths).or_insert(0_u32) += 1;
            }
            let sony = devices
                .collections()
                .filter(|c| rigsapp_hid::gamepad::sony(c) && rigsapp_hid::gamepad::physical(&c.path))
                .count();
            println!(
                "Steam: {} | other mapper: {} | ViGEmBus: {} | Valve interfaces: {valve} | classic: {classic} | physical Sony: {sony}",
                context.steam,
                context.other_mapper,
                native::driver_present()
            );
            for ([input, output, feature], count) in reports {
                println!("Valve descriptors: {count} · input {input} B, output {output} B, feature {feature} B");
            }
            Ok(())
        }
        Some("--licenses") => {
            print!("{}", include_str!("../NOTICES.txt"));
            Ok(())
        }
        _ => {
            println!("Rigsapp controller worker. See rigsapp-cli controllers or --diagnose.");
            Ok(())
        }
    }
}
#[cfg(not(windows))]
fn main() {}
