//! `pointer`: Windows' own settings for every mouse and keyboard (`rigsapp_core::pointer`).

use rigsapp_core::pointer::{self, Keep, Pointer, WHOLE_PAGE};

use crate::{CliResult, usage_error};

pub fn run(words: &[&str]) -> CliResult {
    match words {
        [] => {}
        ["set", settings @ ..] => {
            let wanted = parse(settings)?;
            if wanted.is_empty() {
                return Err(usage_error());
            }
            pointer::write(&wanted, Keep::Always)?;
        }
        _ => return Err(usage_error()),
    }
    for (label, value) in describe(&pointer::read()?) {
        println!("{label:<18}{value}");
    }
    Ok(())
}

/// `speed 8 acceleration off …`.
pub fn parse(words: &[&str]) -> Result<Pointer, String> {
    fn number<T: std::str::FromStr>(value: &str) -> Result<Option<T>, String> {
        value
            .parse()
            .map(Some)
            .map_err(|_| format!("\"{value}\" is not a number this setting takes"))
    }
    fn switch(value: &str) -> Result<Option<bool>, String> {
        match value {
            "on" => Ok(Some(true)),
            "off" => Ok(Some(false)),
            _ => Err(format!("\"{value}\": on or off")),
        }
    }
    let mut pointer = Pointer::default();
    for pair in words.chunks(2) {
        let [setting, value] = pair else {
            return Err(format!("{} needs a value", pair[0]));
        };
        match *setting {
            "speed" => pointer.speed = number(value)?,
            "acceleration" => pointer.acceleration = switch(value)?,
            "wheel-lines" if *value == "page" => pointer.wheel_lines = Some(WHOLE_PAGE),
            "wheel-lines" => pointer.wheel_lines = number(value)?,
            "wheel-characters" => pointer.wheel_characters = number(value)?,
            "double-click" => pointer.double_click_ms = number(value)?,
            "swap-buttons" => pointer.swap_buttons = switch(value)?,
            "repeat-delay" => pointer.repeat_delay = number(value)?,
            "repeat-speed" => pointer.repeat_speed = number(value)?,
            other => return Err(format!("unknown setting \"{other}\" (rigsapp-cli help lists them)")),
        }
    }
    pointer.check()?;
    Ok(pointer)
}

/// Only what is set, in the words `parse` takes.
pub fn describe(pointer: &Pointer) -> Vec<(&'static str, String)> {
    let switch = |on: bool| if on { "on" } else { "off" }.to_owned();
    [
        ("speed", pointer.speed.map(|value| value.to_string())),
        ("acceleration", pointer.acceleration.map(switch)),
        (
            "wheel-lines",
            pointer.wheel_lines.map(|lines| match lines {
                WHOLE_PAGE => "page".to_owned(),
                lines => lines.to_string(),
            }),
        ),
        (
            "wheel-characters",
            pointer.wheel_characters.map(|value| value.to_string()),
        ),
        ("double-click", pointer.double_click_ms.map(|value| value.to_string())),
        ("swap-buttons", pointer.swap_buttons.map(switch)),
        ("repeat-delay", pointer.repeat_delay.map(|value| value.to_string())),
        ("repeat-speed", pointer.repeat_speed.map(|value| value.to_string())),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value?)))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_read_back_in_the_same_words() {
        let words = [
            "speed",
            "8",
            "acceleration",
            "off",
            "wheel-lines",
            "page",
            "double-click",
            "400",
        ];
        let pointer = parse(&words).unwrap();
        let shown: Vec<String> = describe(&pointer)
            .into_iter()
            .flat_map(|(name, value)| [name.to_owned(), value])
            .collect();
        assert_eq!(shown, words);
        for wrong in [
            &["speed"][..],
            &["speed", "21"],
            &["acceleration", "yes"],
            &["colour", "1"],
        ] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
    }
}
