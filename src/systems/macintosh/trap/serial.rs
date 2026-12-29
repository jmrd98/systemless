//! Classic Device Manager serial driver state.
//!
//! The guest-visible surface is defined in `SERIAL_DRIVER.md`: opens of
//! `.AIn`/`.AOut` settle one shared channel for port A, and `.BIn`/`.BOut`
//! settle port B. A port without a configured backend keeps the legacy
//! synthetic-driver behavior until a runtime backend is installed.

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SerialSide {
    Input,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SerialRef {
    pub(crate) port: usize,
    pub(crate) side: SerialSide,
}

#[derive(Debug, Default)]
pub(crate) struct SerialDriverState {
    ports: [SerialPortState; 2],
    refs: HashMap<u16, SerialRef>,
}

#[derive(Debug, Default)]
struct SerialPortState {
    configured: bool,
    output_open: bool,
}

impl SerialDriverState {
    /// Match the four classic serial driver names, case-insensitively.
    pub(crate) fn classify_name(name: &str) -> Option<(usize, SerialSide)> {
        if name.eq_ignore_ascii_case(".ain") {
            Some((0, SerialSide::Input))
        } else if name.eq_ignore_ascii_case(".aout") {
            Some((0, SerialSide::Output))
        } else if name.eq_ignore_ascii_case(".bin") {
            Some((1, SerialSide::Input))
        } else if name.eq_ignore_ascii_case(".bout") {
            Some((1, SerialSide::Output))
        } else {
            None
        }
    }

    pub(crate) fn configured_name(&self, name: &str) -> Option<(usize, SerialSide)> {
        let (port, side) = Self::classify_name(name)?;
        self.ports[port].configured.then_some((port, side))
    }

    pub(crate) fn open_ref(&mut self, refnum: u16, port: usize, side: SerialSide) {
        if side == SerialSide::Output {
            self.ports[port].output_open = true;
        }
        self.refs.insert(refnum, SerialRef { port, side });
    }

    pub(crate) fn ref_info(&self, refnum: u16) -> Option<SerialRef> {
        self.refs.get(&refnum).copied()
    }

    pub(crate) fn output_open(&self, port: usize) -> bool {
        self.ports[port].output_open
    }

    /// A serial input ref whose shared output side has not been opened.
    pub(crate) fn unopened_input_ref(&self, refnum: u16) -> bool {
        self.refs.get(&refnum).is_some_and(|reference| {
            reference.side == SerialSide::Input && !self.ports[reference.port].output_open
        })
    }

    #[cfg(test)]
    pub(crate) fn enable_for_test(&mut self) {
        for port in &mut self.ports {
            port.configured = true;
        }
    }
}
