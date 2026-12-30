//! Windows installer and update delivery. Only the publisher tool can sign releases.
pub mod channel;
pub mod package;
#[cfg(windows)]
pub mod setup;
pub mod versions;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn ensure(condition: bool, problem: &str) -> Result<()> {
    if condition { Ok(()) } else { Err(problem.into()) }
}
