//! The parser helper's box on Windows. The host builds it when it starts the process
//! (`nix::port::process::spawn_boxed`) and nothing can be added from inside: an app container with
//! no capabilities (no file, network or object of the user), a job that allows this one process
//! and a memory ceiling, and the window system's calls turned off. What the helper does is ask the
//! system which of those it is really in, and refuse to run without the ones the host requires.
//!
//! The report uses the same words as Linux, each for the wall that answers the same question.
use super::ipc::layer;

/// Most memory the helper may commit.
pub const ADDRESS_SPACE: u64 = 384 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Applied {
    pub layers: u8,
    pub landlock_abi: u8,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Unavailable {
    /// The layer(s) required that are not in force.
    pub missing: u8,
}

/// There is no Landlock here.
pub fn landlock_abi() -> u8 {
    0
}

pub fn apply(want: u8, required: u8) -> Result<Applied, Unavailable> {
    let shut = nix::port::process::shut();
    let layers = [
        (shut.alone, layer::NO_NEW_PRIVS),
        (shut.limits, layer::RLIMITS),
        (shut.container, layer::LANDLOCK),
        (shut.no_window_calls, layer::SECCOMP),
    ]
    .into_iter()
    .filter(|(on, bit)| *on && want & bit != 0)
    .fold(0, |sum, (_, bit)| sum | bit);
    match required & !layers {
        0 => Ok(Applied { layers, landlock_abi: 0 }),
        missing => Err(Unavailable { missing }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_outside_the_box_does_not_pass_for_one_inside() {
        assert!(apply(layer::ALL, layer::ALL).is_err());
        assert_eq!(apply(layer::ALL, 0).unwrap().layers & layer::LANDLOCK, 0);
    }
}
