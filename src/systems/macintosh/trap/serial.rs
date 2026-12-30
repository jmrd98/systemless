//! Classic Device Manager serial driver state.
//!
//! The guest-visible surface is defined in `SERIAL_DRIVER.md`: opens of
//! `.AIn`/`.AOut` settle one shared channel for port A, and `.BIn`/`.BOut`
//! settle port B. A port without a configured backend keeps the legacy
//! synthetic-driver behavior until a runtime backend is installed.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;

use crate::cpu::{CpuOps, Register};
use crate::memory::MemoryBus;

const NO_ERR: i16 = 0;
const ABORT_ERR: i16 = -27;
const READ_ERR: i16 = -19;
const WRITE_ERR: i16 = -20;
const CONTROL_ERR: i16 = -17;
const OPEN_ERR: i16 = -23;
const STATUS_ERR: i16 = -18;
const NOT_OPEN_ERR: i16 = -28;
const PARAM_ERR: i16 = -50;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SerialIoDirection {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SerialIoMode {
    Synchronous,
    Asynchronous,
}

pub(crate) fn request_mode_for_parameter_block_trap(trap_word: u16, slot: u8) -> SerialIoMode {
    if (trap_word & 0x00ff) == u16::from(slot) && (trap_word & 0x0400) != 0 {
        SerialIoMode::Asynchronous
    } else {
        SerialIoMode::Synchronous
    }
}

pub(crate) fn request_mode_for_import(symbol_name: &str, async_symbol: &str) -> SerialIoMode {
    if symbol_name == async_symbol {
        SerialIoMode::Asynchronous
    } else {
        SerialIoMode::Synchronous
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SerialIoSubmit {
    Completed(i16),
    Suspended,
    Queued,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SerialSyncResume {
    None,
    Pending,
    Ready(i16),
}

pub(crate) struct SerialIoRequestSpec {
    pub(crate) reference: SerialRef,
    pub(crate) direction: SerialIoDirection,
    pub(crate) mode: SerialIoMode,
    pub(crate) parameter_block: u32,
    pub(crate) buffer: u32,
    pub(crate) request_count: usize,
    pub(crate) completion_addr: u32,
    pub(crate) write_bytes: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SerialPublication {
    pub(crate) parameter_block: u32,
    pub(crate) io_result: i16,
    pub(crate) io_act_count: Option<usize>,
    pub(crate) clear_completion: bool,
    pub(crate) callback_addr: u32,
    pub(crate) buffer: u32,
    pub(crate) buffer_bytes: Vec<u8>,
    pub(crate) cs_param: Option<[u8; 12]>,
}

#[derive(Debug, Default)]
pub(crate) struct SerialDriverState {
    ports: [SerialPortState; 2],
    sync_requests: HashMap<u32, Option<i16>>,
    pending_control: VecDeque<SerialPendingControl>,
}

#[cfg(all(test, unix, feature = "serial-unix"))]
pub(crate) fn wait_for_pty_input(path: &std::path::Path) {
    use std::os::fd::AsRawFd;

    let observer = std::fs::OpenOptions::new()
        .read(true)
        .open(path)
        .expect("open PTY slave observer");
    let mut readiness = libc::pollfd {
        fd: observer.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // PTY master writes may reach the slave line discipline on a workqueue.
    assert_eq!(
        unsafe { libc::poll(&mut readiness, 1, 1000) },
        1,
        "PTY slave did not become readable"
    );
    assert_ne!(
        readiness.revents & libc::POLLIN,
        0,
        "PTY slave poll returned without input readiness"
    );
}

impl Clone for SerialDriverState {
    fn clone(&self) -> Self {
        Self {
            ports: [self.ports[0].snapshot_clone(), self.ports[1].snapshot_clone()],
            sync_requests: HashMap::new(),
            pending_control: VecDeque::new(),
        }
    }
}

#[derive(Debug, Default)]
struct SerialPortState {
    configured: bool,
    device_path: Option<PathBuf>,
    file: Option<File>,
    input_open: bool,
    output_open: bool,
    config_word: u16,
    baud_rate: u16,
    input: VecDeque<u8>,
    output: Vec<u8>,
    cumulative_errors: u16,
    pending_read: VecDeque<SerialPendingRead>,
    pending_write: VecDeque<SerialPendingWrite>,
    read_error: Option<i16>,
    #[cfg(test)]
    injected_read_errors: VecDeque<std::io::ErrorKind>,
    #[cfg(test)]
    injected_write_errors: VecDeque<std::io::ErrorKind>,
}

#[derive(Debug)]
struct SerialPendingRead {
    reference: SerialRef,
    parameter_block: u32,
    buffer: u32,
    count: usize,
    completion_addr: u32,
    mode: SerialIoMode,
    data: Vec<u8>,
}

#[derive(Debug)]
struct SerialPendingWrite {
    parameter_block: u32,
    completion_addr: u32,
    mode: SerialIoMode,
    bytes: Vec<u8>,
    written: usize,
}

#[derive(Debug)]
struct SerialPendingControl {
    parameter_block: u32,
    completion_addr: u32,
    result: i16,
    cs_param: [u8; 12],
}

enum SerialReadStep {
    Continue,
    Blocked,
    Complete(SerialPendingRead, i16, usize),
    Error(SerialPendingRead, i16, usize),
}

enum SerialWriteStep {
    Blocked,
    Complete(SerialPendingWrite, i16, usize),
}

fn host_io_is_backpressure(kind: std::io::ErrorKind) -> bool {
    matches!(
        kind,
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
    )
}

fn read_host_into_input(state: &mut SerialPortState, max: usize) -> Result<usize, i16> {
    let Some(file) = state.file.as_mut() else {
        if state.device_path.is_some() {
            state.read_error = Some(READ_ERR);
            return Err(READ_ERR);
        }
        return Ok(0);
    };
    match read_host_device(file, max) {
        Ok(bytes) => {
            let len = bytes.len();
            state.input.extend(bytes);
            Ok(len)
        }
        Err(_) => {
            state.read_error = Some(READ_ERR);
            Err(READ_ERR)
        }
    }
}


fn advance_read_state(state: &mut SerialPortState, allow_host: bool) -> SerialReadStep {
    if state.pending_read.is_empty() {
        if allow_host && state.input_open && state.output_open {
            let _ = read_host_into_input(state, 256);
        }
        return SerialReadStep::Blocked;
    }

    let need = state
        .pending_read
        .front()
        .map(|head| head.count.saturating_sub(head.data.len()))
        .unwrap_or(0);
    if need > 0 && !state.input.is_empty() {
        let take = need.min(state.input.len());
        let bytes: Vec<u8> = state.input.drain(..take).collect();
        state
            .pending_read
            .front_mut()
            .expect("pending read exists")
            .data
            .extend_from_slice(&bytes);
    }

    if !state.output_open {
        let pending = state
            .pending_read
            .pop_front()
            .expect("pending read exists");
        return SerialReadStep::Complete(pending, NOT_OPEN_ERR, 0);
    }

    let (complete, remaining) = {
        let head = state.pending_read.front().expect("pending read exists");
        (
            head.data.len() >= head.count,
            head.count.saturating_sub(head.data.len()),
        )
    };
    if complete {
        let pending = state
            .pending_read
            .pop_front()
            .expect("pending read exists");
        let actual = pending.data.len();
        return SerialReadStep::Complete(pending, NO_ERR, actual);
    }
    if !allow_host {
        return SerialReadStep::Blocked;
    }

    #[cfg(test)]
    if let Some(kind) = state.injected_read_errors.pop_front() {
        if host_io_is_backpressure(kind) {
            return SerialReadStep::Blocked;
        }
        state.read_error = Some(READ_ERR);
        let pending = state
            .pending_read
            .pop_front()
            .expect("pending read exists");
        let actual = pending.data.len();
        return SerialReadStep::Error(pending, READ_ERR, actual);
    }

    let SerialPortState {
        pending_read,
        file,
        device_path,
        read_error,
        ..
    } = state;
    let Some(file) = file.as_mut() else {
        if device_path.is_some() {
            *read_error = Some(READ_ERR);
            let pending = pending_read.pop_front().expect("pending read exists");
            let actual = pending.data.len();
            return SerialReadStep::Error(pending, READ_ERR, actual);
        }
        return SerialReadStep::Blocked;
    };
    match read_host_device(file, remaining.min(4096)) {
        Ok(bytes) if !bytes.is_empty() => {
            if let Some(head) = pending_read.front_mut() {
                head.data.extend_from_slice(&bytes);
            }
            SerialReadStep::Continue
        }
        Ok(_) => SerialReadStep::Blocked,
        Err(_) => {
            *read_error = Some(READ_ERR);
            let pending = pending_read.pop_front().expect("pending read exists");
            let actual = pending.data.len();
            SerialReadStep::Error(pending, READ_ERR, actual)
        }
    }
}

fn advance_write_state(state: &mut SerialPortState) -> SerialWriteStep {
    let (has_front, front_complete) = match state.pending_write.front() {
        Some(head) => (true, head.written >= head.bytes.len()),
        None => (false, false),
    };
    if !has_front {
        return SerialWriteStep::Blocked;
    }
    if !state.output_open {
        let pending = state
            .pending_write
            .pop_front()
            .expect("pending write exists");
        return SerialWriteStep::Complete(pending, NOT_OPEN_ERR, 0);
    }
    if front_complete {
        let pending = state
            .pending_write
            .pop_front()
            .expect("pending write exists");
        let actual = pending.bytes.len();
        return SerialWriteStep::Complete(pending, NO_ERR, actual);
    }

    #[cfg(test)]
    if let Some(kind) = state.injected_write_errors.pop_front() {
        if host_io_is_backpressure(kind) {
            return SerialWriteStep::Blocked;
        }
        let pending = state
            .pending_write
            .pop_front()
            .expect("pending write exists");
        let actual = pending.written;
        return SerialWriteStep::Complete(pending, WRITE_ERR, actual);
    }

    let SerialPortState {
        pending_write,
        file,
        device_path,
        output,
        ..
    } = state;
    if let Some(file) = file.as_mut() {
        let head = pending_write.front_mut().expect("pending write exists");
        loop {
            if head.written >= head.bytes.len() {
                let actual = head.bytes.len();
                let pending = pending_write.pop_front().expect("pending write exists");
                return SerialWriteStep::Complete(pending, NO_ERR, actual);
            }
            match file.write(&head.bytes[head.written..]) {
                Ok(0) => return SerialWriteStep::Blocked,
                Ok(written) => head.written += written,
                Err(error) if host_io_is_backpressure(error.kind()) => {
                    return SerialWriteStep::Blocked;
                }
                Err(_) => {
                    let pending = pending_write.pop_front().expect("pending write exists");
                    let actual = pending.written;
                    return SerialWriteStep::Complete(pending, WRITE_ERR, actual);
                }
            }
        }
    }
    if device_path.is_some() {
        let pending = pending_write.pop_front().expect("pending write exists");
        let actual = pending.written;
        return SerialWriteStep::Complete(pending, WRITE_ERR, actual);
    }
    let pending = pending_write.pop_front().expect("pending write exists");
    output.extend_from_slice(&pending.bytes[pending.written..]);
    let actual = pending.bytes.len();
    SerialWriteStep::Complete(pending, NO_ERR, actual)
}

impl SerialPortState {
    fn snapshot_clone(&self) -> Self {
        Self {
            configured: self.configured,
            device_path: self.device_path.clone(),
            file: None,
            input_open: false,
            output_open: false,
            config_word: self.config_word,
            baud_rate: self.baud_rate,
            input: VecDeque::new(),
            output: Vec::new(),
            cumulative_errors: 0,
            pending_read: VecDeque::new(),
            pending_write: VecDeque::new(),
            read_error: None,
            #[cfg(test)]
            injected_read_errors: VecDeque::new(),
            #[cfg(test)]
            injected_write_errors: VecDeque::new(),
        }
    }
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

    pub(crate) fn configure_port_path(&mut self, port: usize, path: PathBuf) {
        let state = &mut self.ports[port];
        state.configured = true;
        state.device_path = Some(path);
        state.file = None;
        state.input_open = false;
        state.output_open = false;
        state.pending_read.clear();
        state.pending_write.clear();
        state.read_error = None;
    }

    /// Classic Device Manager driver reference for one configured serial
    /// driver entry: the 16-bit complement of its assigned unit number.
    pub(crate) fn canonical_refnum(port: usize, side: SerialSide) -> u16 {
        !Self::driver_unit_number(port, side)
    }

    fn driver_unit_number(port: usize, side: SerialSide) -> u16 {
        match (port, side) {
            // Serial drivers use units 1, 2, 4, and 5 in the classic unit
            // table; unit 3 is the Sound Driver (`-4`).
            (0, SerialSide::Output) => 1,
            (0, SerialSide::Input) => 2,
            (1, SerialSide::Output) => 4,
            (1, SerialSide::Input) => 5,
            _ => unreachable!("serial port index is 0 or 1"),
        }
    }

    fn decode_driver_refnum(refnum: u16) -> Option<(usize, SerialSide)> {
        if (refnum as i16) >= 0 {
            return None;
        }
        match !refnum {
            1 => Some((0, SerialSide::Output)),
            2 => Some((0, SerialSide::Input)),
            4 => Some((1, SerialSide::Output)),
            5 => Some((1, SerialSide::Input)),
            _ => None,
        }
    }

    pub(crate) fn driver_refnum(&self, port: usize, side: SerialSide) -> Option<u16> {
        self.ports[port]
            .configured
            .then(|| Self::canonical_refnum(port, side))
    }

    fn reference_open(&self, reference: SerialRef) -> bool {
        let port = &self.ports[reference.port];
        match reference.side {
            SerialSide::Input => port.input_open && port.output_open,
            SerialSide::Output => port.output_open,
        }
    }

    fn is_unconfigured(&self) -> bool {
        self.ports.iter().all(|port| !port.configured)
    }

    pub(crate) fn merge_from(&mut self, source: &mut Self) {
        if self.is_unconfigured() {
            *self = std::mem::take(source);
            return;
        }
        if source.is_unconfigured() {
            return;
        }
        for port in 0..2 {
            let source_port = &mut source.ports[port];
            if !source_port.configured {
                continue;
            }
            let target_port = &mut self.ports[port];
            if !target_port.configured {
                *target_port = std::mem::take(source_port);
            } else {
                assert_eq!(
                    target_port.device_path, source_port.device_path,
                    "cannot attach two different serial port configurations"
                );
            }
        }
        if self.sync_requests.is_empty() {
            self.sync_requests = std::mem::take(&mut source.sync_requests);
        }
        if self.pending_control.is_empty() {
            self.pending_control = std::mem::take(&mut source.pending_control);
        }
    }

    pub(crate) fn open_channel(&mut self, port: usize, side: SerialSide) -> i16 {
        if side == SerialSide::Input {
            self.ports[port].input_open = true;
            return NO_ERR;
        }
        if self.ports[port].output_open {
            return NO_ERR;
        }
        if let Some(path) = &self.ports[port].device_path {
            if path.to_string_lossy().starts_with('|') {
                return OPEN_ERR;
            }
            match open_host_device(path) {
                Ok(file) => {
                    let state = &mut self.ports[port];
                    state.file = Some(file);
                    state.read_error = None;
                }
                Err(_) => return OPEN_ERR,
            }
        }
        self.ports[port].output_open = true;
        NO_ERR
    }

    pub(crate) fn ref_info(&self, refnum: u16) -> Option<SerialRef> {
        let (port, side) = Self::decode_driver_refnum(refnum)?;
        self.ports[port]
            .configured
            .then_some(SerialRef { port, side })
    }

    pub(crate) fn control(
        &mut self,
        reference: SerialRef,
        cs_code: u16,
        cs_param: &mut [u8; 12],
    ) -> i16 {
        if !self.reference_open(reference) {
            return NOT_OPEN_ERR;
        }
        let port = &mut self.ports[reference.port];

        match cs_code {
            1 | 27 => {
                #[cfg(all(unix, feature = "serial-unix"))]
                if let Some(file) = port.file.as_ref() {
                    if apply_host_flush(file).is_err() {
                        return CONTROL_ERR;
                    }
                }
                port.input.clear();
                NO_ERR
            }
            8 => {
                let config = u16::from_be_bytes([cs_param[0], cs_param[1]]);
                if !Self::valid_config(config) {
                    return PARAM_ERR;
                }
                #[cfg(all(unix, feature = "serial-unix"))]
                if let Some(file) = port.file.as_ref() {
                    if apply_host_config(file, config).is_err() {
                        return CONTROL_ERR;
                    }
                }
                port.config_word = config;
                NO_ERR
            }
            9 | 19 | 20 => NO_ERR,
            0x6A66 => NO_ERR, // BasiliskII handles SetPollWrite in the core.
            10 | 14 | 28 => {
                #[cfg(all(unix, feature = "serial-unix"))]
                if let Some(file) = port.file.as_ref() {
                    if apply_host_handshake(file, cs_param, cs_code != 10).is_err() {
                        return CONTROL_ERR;
                    }
                }
                NO_ERR
            }
            11 | 12 => {
                #[cfg(all(unix, feature = "serial-unix"))]
                if let Some(file) = port.file.as_ref() {
                    if apply_host_break(file, cs_code == 12).is_err() {
                        return CONTROL_ERR;
                    }
                }
                NO_ERR
            }
            13 => {
                let requested = u16::from_be_bytes([cs_param[0], cs_param[1]]);
                let actual = Self::clamp_baud(requested);
                #[cfg(all(unix, feature = "serial-unix"))]
                if let Some(file) = port.file.as_ref() {
                    if apply_host_baud(file, actual as u32).is_err() {
                        return CONTROL_ERR;
                    }
                }
                cs_param[0..2].copy_from_slice(&actual.to_be_bytes());
                port.baud_rate = actual;
                NO_ERR
            }
            16 => {
                #[cfg(all(unix, feature = "serial-unix"))]
                if let Some(file) = port.file.as_ref() {
                    if apply_host_hupcl(file, cs_param[0] & 0x80 == 0).is_err() {
                        return CONTROL_ERR;
                    }
                }
                NO_ERR
            }
            17 | 18 | 30 | 31 => {
                #[cfg(all(unix, feature = "serial-unix"))]
                if let Some(file) = port.file.as_ref() {
                    let line = if cs_code == 17 || cs_code == 18 {
                        libc::TIOCM_DTR
                    } else {
                        libc::TIOCM_RTS
                    };
                    if apply_host_modem_line(file, line, cs_code == 17 || cs_code == 30).is_err() {
                        return CONTROL_ERR;
                    }
                }
                NO_ERR
            }
            115 | 230 | 0x4A46 => {
                #[cfg(all(unix, feature = "serial-unix"))]
                if let Some(file) = port.file.as_ref() {
                    let rate = if cs_code == 115 { 115_200 } else { 230_400 };
                    if apply_host_baud(file, rate).is_err() {
                        return CONTROL_ERR;
                    }
                }
                NO_ERR
            }
            _ => CONTROL_ERR,
        }
    }

    #[cfg(test)]
    pub(crate) fn push_input(&mut self, port: usize, bytes: &[u8]) {
        self.ports[port].input.extend(bytes);
    }

    #[cfg(test)]
    pub(crate) fn inject_host_read_error(&mut self, port: usize, kind: std::io::ErrorKind) {
        self.ports[port].injected_read_errors.push_back(kind);
    }

    #[cfg(test)]
    pub(crate) fn inject_host_write_error(&mut self, port: usize, kind: std::io::ErrorKind) {
        self.ports[port].injected_write_errors.push_back(kind);
    }

    pub(crate) fn read_host_input(&mut self, port: usize, max: usize) -> Result<Vec<u8>, i16> {
        let state = &mut self.ports[port];
        let Some(file) = state.file.as_mut() else {
            if state.device_path.is_some() {
                state.read_error = Some(READ_ERR);
                return Err(READ_ERR);
            }
            return Ok(Vec::new());
        };
        match read_host_device(file, max) {
            Ok(bytes) => Ok(bytes),
            Err(_) => {
                state.read_error = Some(READ_ERR);
                Err(READ_ERR)
            }
        }
    }

    pub(crate) fn take_input(&mut self, port: usize, max: usize) -> Result<Vec<u8>, i16> {
        let state = &mut self.ports[port];
        if let Some(error) = state.read_error.take() {
            return Err(error);
        }
        if !state.input.is_empty() {
            let available = state.input.len().min(max);
            return Ok(state.input.drain(..available).collect());
        }
        if let Some(file) = state.file.as_mut() {
            return read_host_device(file, max).map_err(|_| READ_ERR);
        }
        if state.device_path.is_some() {
            return Err(READ_ERR);
        }
        Ok(Vec::new())
    }

    pub(crate) fn close_ref(&mut self, refnum: u16) -> (bool, Vec<SerialPublication>) {
        let Some(reference) = self.ref_info(refnum) else {
            return (false, Vec::new());
        };
        let mut publications = Vec::new();
        match reference.side {
            SerialSide::Input => {
                let canceled_reads = {
                    let port = &mut self.ports[reference.port];
                    if !port.input_open {
                        return (true, Vec::new());
                    }
                    port.input_open = false;
                    port.input.clear();
                    port.read_error = None;
                    let mut keep = VecDeque::new();
                    let mut canceled = Vec::new();
                    for pending in port.pending_read.drain(..) {
                        if pending.reference.side == SerialSide::Input {
                            canceled.push(pending);
                        } else {
                            keep.push_back(pending);
                        }
                    }
                    port.pending_read = keep;
                    canceled
                };
                for pending in canceled_reads {
                    publications.push(self.publish_read_completion(pending, ABORT_ERR, 0));
                }
            }
            SerialSide::Output => {
                let (reads, writes) = {
                    let port = &mut self.ports[reference.port];
                    if !port.output_open {
                        return (true, Vec::new());
                    }
                    port.output_open = false;
                    port.file = None;
                    port.input.clear();
                    port.output.clear();
                    port.read_error = None;
                    port.cumulative_errors = 0;
                    let reads: Vec<SerialPendingRead> = port.pending_read.drain(..).collect();
                    let writes: Vec<SerialPendingWrite> = port.pending_write.drain(..).collect();
                    (reads, writes)
                };
                for pending in reads {
                    publications.push(self.publish_read_completion(pending, ABORT_ERR, 0));
                }
                for pending in writes {
                    publications.push(self.publish_write_completion(pending, ABORT_ERR, 0));
                }
            }
        }
        (true, publications)
    }

    pub(crate) fn write_output(
        &mut self,
        port: usize,
        bytes: &[u8],
    ) -> Result<usize, i16> {
        let state = &mut self.ports[port];
        if let Some(file) = state.file.as_mut() {
            return file.write(bytes).map_err(|_| WRITE_ERR);
        }
        if state.device_path.is_some() {
            return Err(WRITE_ERR);
        }
        state.output.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn sync_result_publication(spec: &SerialIoRequestSpec, result: i16, actual: usize) -> SerialPublication {
        SerialPublication {
            parameter_block: spec.parameter_block,
            io_result: result,
            io_act_count: Some(actual),
            clear_completion: true,
            callback_addr: 0,
            buffer: spec.buffer,
            buffer_bytes: Vec::new(),
            cs_param: None,
        }
    }

    fn publish_read_completion(
        &mut self,
        pending: SerialPendingRead,
        result: i16,
        actual: usize,
    ) -> SerialPublication {
        let buffer_bytes = if actual > 0 {
            let len = actual.min(pending.data.len());
            pending.data[..len].to_vec()
        } else {
            Vec::new()
        };
        let (clear_completion, callback_addr) = if pending.mode == SerialIoMode::Synchronous {
            self.sync_requests
                .insert(pending.parameter_block, Some(result));
            (true, 0)
        } else {
            (false, pending.completion_addr)
        };
        SerialPublication {
            parameter_block: pending.parameter_block,
            io_result: result,
            io_act_count: Some(actual),
            clear_completion,
            callback_addr,
            buffer: pending.buffer,
            buffer_bytes,
            cs_param: None,
        }
    }

    fn publish_write_completion(
        &mut self,
        pending: SerialPendingWrite,
        result: i16,
        actual: usize,
    ) -> SerialPublication {
        let (clear_completion, callback_addr) = if pending.mode == SerialIoMode::Synchronous {
            self.sync_requests
                .insert(pending.parameter_block, Some(result));
            (true, 0)
        } else {
            (false, pending.completion_addr)
        };
        SerialPublication {
            parameter_block: pending.parameter_block,
            io_result: result,
            io_act_count: Some(actual),
            clear_completion,
            callback_addr,
            buffer: 0,
            buffer_bytes: Vec::new(),
            cs_param: None,
        }
    }

    fn progress_reads_port(
        &mut self,
        port: usize,
        allow_host: bool,
    ) -> (usize, Vec<SerialPublication>) {
        let mut delivered = 0usize;
        let mut publications = Vec::new();
        loop {
            match advance_read_state(&mut self.ports[port], allow_host) {
                SerialReadStep::Blocked => break,
                SerialReadStep::Continue => continue,
                SerialReadStep::Complete(pending, result, actual) => {
                    if result == NO_ERR || actual > 0 {
                        delivered += actual;
                    }
                    publications.push(self.publish_read_completion(pending, result, actual));
                }
                SerialReadStep::Error(pending, result, actual) => {
                    if actual > 0 {
                        delivered += actual;
                    }
                    publications.push(self.publish_read_completion(pending, result, actual));
                    break;
                }
            }
        }
        (delivered, publications)
    }

    fn progress_writes_port(&mut self, port: usize) -> Vec<SerialPublication> {
        let mut publications = Vec::new();
        loop {
            match advance_write_state(&mut self.ports[port]) {
                SerialWriteStep::Blocked => break,
                SerialWriteStep::Complete(pending, result, actual) => {
                    publications.push(self.publish_write_completion(pending, result, actual));
                    if result == WRITE_ERR {
                        break;
                    }
                }
            }
        }
        publications
    }

    pub(crate) fn submit_io(
        &mut self,
        spec: SerialIoRequestSpec,
    ) -> (SerialIoSubmit, Vec<SerialPublication>) {
        if !self.reference_open(spec.reference) {
            let publication = if spec.mode == SerialIoMode::Synchronous {
                Self::sync_result_publication(&spec, NOT_OPEN_ERR, 0)
            } else {
                SerialPublication {
                    parameter_block: spec.parameter_block,
                    io_result: NOT_OPEN_ERR,
                    io_act_count: Some(0),
                    clear_completion: false,
                    callback_addr: 0,
                    buffer: spec.buffer,
                    buffer_bytes: Vec::new(),
                    cs_param: None,
                }
            };
            return (
                SerialIoSubmit::Completed(NOT_OPEN_ERR),
                vec![publication],
            );
        }
        let port = spec.reference.port;
        let parameter_block = spec.parameter_block;
        if spec.mode == SerialIoMode::Synchronous {
            if spec.request_count == 0 {
                return (
                    SerialIoSubmit::Completed(NO_ERR),
                    vec![Self::sync_result_publication(&spec, NO_ERR, 0)],
                );
            }
            let queue_nonempty = match spec.direction {
                SerialIoDirection::Read => !self.ports[port].pending_read.is_empty(),
                SerialIoDirection::Write => !self.ports[port].pending_write.is_empty(),
            };
            match spec.direction {
                SerialIoDirection::Read => {
                    self.ports[port].pending_read.push_back(SerialPendingRead {
                        reference: spec.reference,
                        parameter_block,
                        buffer: spec.buffer,
                        count: spec.request_count,
                        completion_addr: spec.completion_addr,
                        mode: SerialIoMode::Synchronous,
                        data: Vec::new(),
                    });
                }
                SerialIoDirection::Write => {
                    self.ports[port]
                        .pending_write
                        .push_back(SerialPendingWrite {
                            parameter_block,
                            completion_addr: spec.completion_addr,
                            mode: SerialIoMode::Synchronous,
                            bytes: spec.write_bytes,
                            written: 0,
                        });
                }
            }
            if queue_nonempty {
                self.sync_requests.insert(parameter_block, None);
                return (SerialIoSubmit::Suspended, Vec::new());
            }
            let publications = match spec.direction {
                SerialIoDirection::Read => self.progress_reads_port(port, true).1,
                SerialIoDirection::Write => self.progress_writes_port(port),
            };
            if let Some(completed) = publications
                .iter()
                .find(|publication| publication.parameter_block == parameter_block)
            {
                let result = completed.io_result;
                self.sync_requests.remove(&parameter_block);
                (SerialIoSubmit::Completed(result), publications)
            } else {
                self.sync_requests.insert(parameter_block, None);
                (SerialIoSubmit::Suspended, Vec::new())
            }
        } else {
            match spec.direction {
                SerialIoDirection::Read => {
                    self.ports[port].pending_read.push_back(SerialPendingRead {
                        reference: spec.reference,
                        parameter_block,
                        buffer: spec.buffer,
                        count: spec.request_count,
                        completion_addr: spec.completion_addr,
                        mode: SerialIoMode::Asynchronous,
                        data: Vec::new(),
                    });
                }
                SerialIoDirection::Write => {
                    self.ports[port]
                        .pending_write
                        .push_back(SerialPendingWrite {
                            parameter_block,
                            completion_addr: spec.completion_addr,
                            mode: SerialIoMode::Asynchronous,
                            bytes: spec.write_bytes,
                            written: 0,
                        });
                }
            }
            (
                SerialIoSubmit::Queued,
                vec![SerialPublication {
                    parameter_block,
                    io_result: 1,
                    io_act_count: Some(0),
                    clear_completion: false,
                    callback_addr: 0,
                    buffer: spec.buffer,
                    buffer_bytes: Vec::new(),
                    cs_param: None,
                }],
            )
        }
    }

    pub(crate) fn deliver_input(
        &mut self,
        port: usize,
        bytes: &[u8],
    ) -> (usize, Vec<SerialPublication>) {
        self.ports[port].input.extend(bytes);
        self.progress_reads_port(port, false)
    }

    pub(crate) fn poll_read(&mut self, port: usize) -> (usize, Vec<SerialPublication>) {
        self.progress_reads_port(port, true)
    }

    pub(crate) fn poll_write(&mut self, port: usize) -> Vec<SerialPublication> {
        self.progress_writes_port(port)
    }

    fn cancel_pending_requests(&mut self, port: usize) -> Vec<SerialPublication> {
        let (reads, writes) = {
            let state = &mut self.ports[port];
            let reads: Vec<SerialPendingRead> = state.pending_read.drain(..).collect();
            let writes: Vec<SerialPendingWrite> = state.pending_write.drain(..).collect();
            (reads, writes)
        };
        let mut publications = Vec::new();
        for pending in reads {
            publications.push(self.publish_read_completion(pending, ABORT_ERR, 0));
        }
        for pending in writes {
            publications.push(self.publish_write_completion(pending, ABORT_ERR, 0));
        }
        publications
    }

    fn control_with_cancel(
        &mut self,
        reference: SerialRef,
        cs_code: u16,
        cs_param: &mut [u8; 12],
    ) -> (i16, Vec<SerialPublication>) {
        let result = self.control(reference, cs_code, cs_param);
        let events = if cs_code == 1 && result == NO_ERR {
            self.cancel_pending_requests(reference.port)
        } else {
            Vec::new()
        };
        (result, events)
    }

    pub(crate) fn cancel_control(&mut self, reference: SerialRef) -> (i16, Vec<SerialPublication>) {
        let mut cs_param = [0u8; 12];
        self.control_with_cancel(reference, 1, &mut cs_param)
    }

    pub(crate) fn submit_control(
        &mut self,
        reference: SerialRef,
        cs_code: u16,
        cs_param: &mut [u8; 12],
        mode: SerialIoMode,
        parameter_block: u32,
        completion_addr: u32,
    ) -> (i16, Vec<SerialPublication>) {
        let (result, mut publications) = self.control_with_cancel(reference, cs_code, cs_param);
        match mode {
            SerialIoMode::Synchronous => {
                publications.push(SerialPublication {
                    parameter_block,
                    io_result: result,
                    io_act_count: None,
                    clear_completion: true,
                    callback_addr: 0,
                    buffer: 0,
                    buffer_bytes: Vec::new(),
                    cs_param: Some(*cs_param),
                });
                (result, publications)
            }
            SerialIoMode::Asynchronous => {
                self.pending_control.push_back(SerialPendingControl {
                    parameter_block,
                    completion_addr,
                    result,
                    cs_param: *cs_param,
                });
                publications.push(SerialPublication {
                    parameter_block,
                    io_result: 1,
                    io_act_count: None,
                    clear_completion: false,
                    callback_addr: 0,
                    buffer: 0,
                    buffer_bytes: Vec::new(),
                    cs_param: None,
                });
                (0, publications)
            }
        }
    }

    pub(crate) fn submit_status(
        &mut self,
        reference: SerialRef,
        cs_code: u16,
        cs_param: &mut [u8; 12],
        mode: SerialIoMode,
        parameter_block: u32,
        completion_addr: u32,
    ) -> (i16, Vec<SerialPublication>) {
        let result = self.status(reference, cs_code, cs_param);
        match mode {
            SerialIoMode::Synchronous => (
                result,
                vec![SerialPublication {
                    parameter_block,
                    io_result: result,
                    io_act_count: None,
                    clear_completion: true,
                    callback_addr: 0,
                    buffer: 0,
                    buffer_bytes: Vec::new(),
                    cs_param: Some(*cs_param),
                }],
            ),
            SerialIoMode::Asynchronous => {
                self.pending_control.push_back(SerialPendingControl {
                    parameter_block,
                    completion_addr,
                    result,
                    cs_param: *cs_param,
                });
                (
                    0,
                    vec![SerialPublication {
                        parameter_block,
                        io_result: 1,
                        io_act_count: None,
                        clear_completion: false,
                        callback_addr: 0,
                        buffer: 0,
                        buffer_bytes: Vec::new(),
                        cs_param: None,
                    }],
                )
            }
        }
    }

    pub(crate) fn poll_control(&mut self) -> Vec<SerialPublication> {
        let pending: Vec<SerialPendingControl> = self.pending_control.drain(..).collect();
        pending
            .into_iter()
            .map(|pending| SerialPublication {
                parameter_block: pending.parameter_block,
                io_result: pending.result,
                io_act_count: None,
                clear_completion: false,
                callback_addr: pending.completion_addr,
                buffer: 0,
                buffer_bytes: Vec::new(),
                cs_param: Some(pending.cs_param),
            })
            .collect()
    }

    pub(crate) fn sync_resume_state(&mut self, parameter_block: u32) -> SerialSyncResume {
        match self.sync_requests.get(&parameter_block).copied() {
            Some(Some(result)) => {
                self.sync_requests.remove(&parameter_block);
                SerialSyncResume::Ready(result)
            }
            Some(None) => SerialSyncResume::Pending,
            None => SerialSyncResume::None,
        }
    }

    pub(crate) fn take_sync_result(&mut self, parameter_block: u32) -> Option<i16> {
        match self.sync_requests.get(&parameter_block).copied() {
            Some(Some(result)) => {
                self.sync_requests.remove(&parameter_block);
                Some(result)
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn output_bytes(&self, port: usize) -> &[u8] {
        &self.ports[port].output
    }


    pub(crate) fn status(
        &mut self,
        reference: SerialRef,
        cs_code: u16,
        cs_param: &mut [u8; 12],
    ) -> i16 {
        if !self.reference_open(reference) {
            return NOT_OPEN_ERR;
        }
        match cs_code {
            2 => {
                let state = &self.ports[reference.port];
                let count = state.input.len() as u32;
                #[cfg(all(unix, feature = "serial-unix"))]
                let count = {
                    use std::os::unix::io::AsRawFd;
                    let mut count = count;
                    if let Some(file) = state.file.as_ref() {
                        let mut pending: libc::c_int = 0;
                        // SAFETY: fd is owned by `file` and `pending` is valid.
                        if unsafe {
                            libc::ioctl(file.as_raw_fd(), libc::FIONREAD, &mut pending)
                        } == 0
                        {
                            count = count.saturating_add(pending.max(0) as u32);
                        }
                    }
                    count
                };
                cs_param[0..4].copy_from_slice(&count.to_be_bytes());
                NO_ERR
            }
            8 => {
                let port = &mut self.ports[reference.port];
                let status = [
                    port.cumulative_errors as u8,
                    0, // xOffSent
                    u8::from(!port.pending_read.is_empty()),
                    u8::from(!port.pending_write.is_empty()),
                    0, // ctsHold
                    0, // xOffHold
                    0, // dsrHold
                    0, // modemStatus
                ];
                port.cumulative_errors = 0;
                cs_param[0..8].copy_from_slice(&status);
                NO_ERR
            }
            9 => {
                cs_param[0] = 9; // Second-generation SerialDMA driver version
                NO_ERR
            }
            0x8000 => {
                cs_param[0] = 9; // Second-generation SerialDMA driver version
                cs_param[4..6].copy_from_slice(&0x1997u16.to_be_bytes());
                cs_param[6..8].copy_from_slice(&0x0616u16.to_be_bytes());
                NO_ERR
            }
            _ => STATUS_ERR,
        }
    }

    fn clamp_baud(requested: u16) -> u16 {
        const RATES: [u16; 16] = [
            50, 75, 110, 134, 150, 200, 300, 600, 1200, 1800, 2400, 4800, 9600, 19200,
            38400, 57600,
        ];
        RATES
            .iter()
            .copied()
            .find(|&rate| requested <= rate)
            .unwrap_or(57600)
    }

    fn valid_config(config: u16) -> bool {
        let stop_ok = matches!(config & 0xc000, 0x4000 | 0xc000);
        let parity_ok = matches!(config & 0x3000, 0x0000 | 0x1000 | 0x3000);
        let data_ok = matches!(config & 0x0c00, 0x0000 | 0x0800 | 0x0400 | 0x0c00);
        let baud_ok = matches!(
            config & 0x03ff,
            763 | 380 | 189 | 94 | 62 | 46 | 22 | 10 | 4 | 1 | 0
        );
        stop_ok && parity_ok && data_ok && baud_ok
    }

    #[cfg(test)]
    pub(crate) fn enable_for_test(&mut self) {
        for port in &mut self.ports {
            port.configured = true;
        }
    }
}

#[cfg(all(unix, feature = "serial-unix"))]
fn update_host_termios(
    file: &File,
    update: impl FnOnce(&mut libc::termios) -> std::io::Result<()>,
) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    let fd = file.as_raw_fd();
    // SAFETY: `file` owns the descriptor, and `mode` is a writable termios value.
    let mut mode: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut mode) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let original = mode;
    update(&mut mode)?;
    if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &mode) } != 0 {
        let error = std::io::Error::last_os_error();
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &original) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        return Err(error);
    }

    // Some tty drivers silently discard unsupported flags while returning success.
    let mut applied: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(fd, &mut applied) } != 0 {
        let error = std::io::Error::last_os_error();
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &original) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        return Err(error);
    }
    let matches = applied.c_iflag == mode.c_iflag
        && applied.c_oflag == mode.c_oflag
        && applied.c_cflag == mode.c_cflag
        && applied.c_lflag == mode.c_lflag
        && unsafe { libc::cfgetispeed(&applied) == libc::cfgetispeed(&mode) }
        && unsafe { libc::cfgetospeed(&applied) == libc::cfgetospeed(&mode) };
    if !matches {
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &original) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "host tty did not apply requested termios state",
        ));
    }
    Ok(())
}

#[cfg(all(unix, feature = "serial-unix"))]
fn host_speed(rate: u32) -> Option<libc::speed_t> {
    Some(match rate {
        50 => libc::B50,
        75 => libc::B75,
        110 => libc::B110,
        134 => libc::B134,
        150 => libc::B150,
        200 => libc::B200,
        300 => libc::B300,
        600 => libc::B600,
        1200 => libc::B1200,
        1800 => libc::B1800,
        2400 => libc::B2400,
        4800 => libc::B4800,
        9600 => libc::B9600,
        19200 => libc::B19200,
        38400 => libc::B38400,
        57600 => libc::B57600,
        115200 => libc::B115200,
        230400 => libc::B230400,
        _ => return None,
    })
}

#[cfg(all(unix, feature = "serial-unix"))]
fn set_host_speed(mode: &mut libc::termios, rate: u32) -> std::io::Result<()> {
    let speed = host_speed(rate).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "unsupported serial baud rate")
    })?;
    if unsafe { libc::cfsetispeed(mode, speed) } != 0
        || unsafe { libc::cfsetospeed(mode, speed) } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(unix, feature = "serial-unix"))]
fn apply_host_config(file: &File, config: u16) -> std::io::Result<()> {
    let baud = match config & 0x03ff {
        763 => 150,
        380 => 300,
        189 => 600,
        94 => 1200,
        62 => 1800,
        46 => 2400,
        22 => 4800,
        10 => 9600,
        4 => 19200,
        1 => 38400,
        0 => 57600,
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "unsupported serial config baud",
            ));
        }
    };
    update_host_termios(file, |mode| {
        mode.c_cflag &= !(libc::CSTOPB | libc::CSIZE | libc::PARENB | libc::PARODD);
        if config & 0xc000 == 0xc000 {
            mode.c_cflag |= libc::CSTOPB;
        }
        match config & 0x0c00 {
            0x0000 => mode.c_cflag |= libc::CS5,
            0x0400 => mode.c_cflag |= libc::CS6,
            0x0800 => mode.c_cflag |= libc::CS7,
            0x0c00 => mode.c_cflag |= libc::CS8,
            _ => unreachable!("validated serial data bits"),
        }
        mode.c_iflag &= !libc::INPCK;
        match config & 0x3000 {
            0x0000 => {}
            0x1000 => {
                mode.c_iflag |= libc::INPCK;
                mode.c_cflag |= libc::PARENB | libc::PARODD;
            }
            0x3000 => {
                mode.c_iflag |= libc::INPCK;
                mode.c_cflag |= libc::PARENB;
            }
            _ => unreachable!("validated serial parity"),
        }
        set_host_speed(mode, baud)
    })
}

#[cfg(all(unix, feature = "serial-unix"))]
fn apply_host_baud(file: &File, rate: u32) -> std::io::Result<()> {
    update_host_termios(file, |mode| set_host_speed(mode, rate))
}

#[cfg(all(unix, feature = "serial-unix"))]
fn apply_host_handshake(
    file: &File,
    cs_param: &[u8; 12],
    with_dtr: bool,
) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        update_host_termios(file, |mode| {
            let enabled = cs_param[1] != 0 || (with_dtr && cs_param[7] != 0);
            if enabled {
                mode.c_cflag |= libc::CRTSCTS;
            } else {
                mode.c_cflag &= !libc::CRTSCTS;
            }
            Ok(())
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (file, cs_param, with_dtr);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "serial hardware flow control is unavailable on this platform",
        ))
    }
}

#[cfg(all(unix, feature = "serial-unix"))]
fn apply_host_hupcl(file: &File, enabled: bool) -> std::io::Result<()> {
    update_host_termios(file, |mode| {
        if enabled {
            mode.c_cflag |= libc::HUPCL;
        } else {
            mode.c_cflag &= !libc::HUPCL;
        }
        Ok(())
    })
}

#[cfg(all(unix, feature = "serial-unix", target_os = "linux"))]
fn apply_host_break(file: &File, asserted: bool) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    let request = if asserted {
        libc::TIOCSBRK
    } else {
        libc::TIOCCBRK
    };
    if unsafe { libc::ioctl(file.as_raw_fd(), request) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(unix, feature = "serial-unix", not(target_os = "linux")))]
fn apply_host_break(_file: &File, _asserted: bool) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "serial break control is unavailable on this platform",
    ))
}

#[cfg(all(unix, feature = "serial-unix"))]
fn apply_host_flush(file: &File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    if unsafe { libc::tcflush(file.as_raw_fd(), libc::TCIOFLUSH) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(unix, feature = "serial-unix", target_os = "linux"))]
fn apply_host_modem_line(file: &File, line: libc::c_int, asserted: bool) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    let mut line = line;
    let request = if asserted {
        libc::TIOCMBIS
    } else {
        libc::TIOCMBIC
    };
    if unsafe { libc::ioctl(file.as_raw_fd(), request, &mut line) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(unix, feature = "serial-unix", not(target_os = "linux")))]
fn apply_host_modem_line(_file: &File, _line: libc::c_int, _asserted: bool) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "serial modem-line control is unavailable on this platform",
    ))
}
fn read_host_device(file: &mut File, max: usize) -> std::io::Result<Vec<u8>> {
    #[cfg(all(unix, feature = "serial-unix"))]
    let disconnected = {
        use std::os::unix::io::AsRawFd;

        let mut readiness = libc::pollfd {
            fd: file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `file` owns the descriptor and `readiness` is writable.
        let ready = unsafe { libc::poll(&mut readiness, 1, 0) };
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                return Ok(Vec::new());
            }
            return Err(error);
        }
        if ready == 0 {
            return Ok(Vec::new());
        }
        let disconnected = readiness.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0;
        if disconnected && readiness.revents & libc::POLLIN == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "serial peer disconnected",
            ));
        }
        disconnected
    };
    #[cfg(not(all(unix, feature = "serial-unix")))]
    let disconnected = false;

    let mut buffer = vec![0u8; max];
    match file.read(&mut buffer) {
        Ok(0) if disconnected => Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "serial peer disconnected",
        )),
        Ok(read) => {
            buffer.truncate(read);
            Ok(buffer)
        }
        Err(error) if host_io_is_backpressure(error.kind()) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

#[cfg(all(unix, feature = "serial-unix"))]
fn open_host_device(path: &PathBuf) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;

    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let fd = file.as_raw_fd();
    // SAFETY: fd is an open file descriptor owned by `file`.
    unsafe {
        let mut termios: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut termios) == 0 {
            libc::cfmakeraw(&mut termios);
            termios.c_cflag |= libc::HUPCL;
            libc::tcsetattr(fd, libc::TCSAFLUSH, &mut termios);
        }
    }
    Ok(file)
}

#[cfg(not(all(unix, feature = "serial-unix")))]
fn open_host_device(_path: &PathBuf) -> std::io::Result<File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Unix serial backend requires the serial-unix feature",
    ))
}

impl super::dispatch::TrapDispatcher {
    pub(crate) fn configure_serial_port_path(&mut self, port: usize, path: PathBuf) {
        self.serial_driver
            .with_mut(|driver| driver.configure_port_path(port, path));
    }

    fn serial_apply_publications(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
        publications: Vec<SerialPublication>,
    ) -> usize {
        let mut callbacks = 0;
        for publication in publications {
            if !publication.buffer_bytes.is_empty() {
                bus.write_bytes(publication.buffer, &publication.buffer_bytes);
            }
            if let Some(actual) = publication.io_act_count {
                bus.write_long(publication.parameter_block + 40, actual as u32);
            }
            if let Some(cs_param) = publication.cs_param {
                bus.write_bytes(publication.parameter_block + 28, &cs_param);
            }
            bus.write_word(publication.parameter_block + 16, publication.io_result as u16);
            if publication.clear_completion {
                bus.write_long(publication.parameter_block + 12, 0);
            }
            if publication.callback_addr != 0 {
                self.pending_file_completions.push_back(
                    crate::process_context::PendingFileCompletion {
                        parameter_block: publication.parameter_block,
                        completion_addr: publication.callback_addr,
                        result: publication.io_result,
                    },
                );
                callbacks += 1;
            }
        }
        callbacks
    }

    pub(crate) fn serial_submit_io(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
        spec: SerialIoRequestSpec,
    ) -> SerialIoSubmit {
        let (submit, publications) = self.serial_driver.with_mut(|driver| driver.submit_io(spec));
        self.serial_apply_publications(bus, publications);
        submit
    }

    pub(crate) fn serial_submit_control(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
        reference: SerialRef,
        cs_code: u16,
        cs_param: &mut [u8; 12],
        mode: SerialIoMode,
        parameter_block: u32,
        completion_addr: u32,
    ) -> i16 {
        let (result, publications) = self.serial_driver.with_mut(|driver| {
            driver.submit_control(
                reference,
                cs_code,
                cs_param,
                mode,
                parameter_block,
                completion_addr,
            )
        });
        self.serial_apply_publications(bus, publications);
        result
    }

    pub(crate) fn serial_submit_status(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
        reference: SerialRef,
        cs_code: u16,
        cs_param: &mut [u8; 12],
        mode: SerialIoMode,
        parameter_block: u32,
        completion_addr: u32,
    ) -> i16 {
        let (result, publications) = self.serial_driver.with_mut(|driver| {
            driver.submit_status(
                reference,
                cs_code,
                cs_param,
                mode,
                parameter_block,
                completion_addr,
            )
        });
        self.serial_apply_publications(bus, publications);
        result
    }

    pub(crate) fn serial_cancel_control(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
        reference: SerialRef,
    ) -> i16 {
        let (result, publications) =
            self.serial_driver.with_mut(|driver| driver.cancel_control(reference));
        self.serial_apply_publications(bus, publications);
        result
    }

    pub(crate) fn serial_close_ref(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
        refnum: u16,
    ) -> bool {
        let (closed, publications) = self.serial_driver.with_mut(|driver| driver.close_ref(refnum));
        self.serial_apply_publications(bus, publications);
        closed
    }

    /// Read any available bytes from configured host devices and feed them
    /// into the shared serial channels.
    pub(crate) fn serial_poll_host_input(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
    ) -> usize {
        let mut total = 0;
        let mut publications = Vec::new();
        for port in 0..2 {
            let (delivered, port_publications) = self
                .serial_driver
                .with_mut(|driver| driver.poll_read(port));
            total += delivered;
            publications.extend(port_publications);
        }
        let control_publications = self.serial_driver.with_mut(|driver| driver.poll_control());
        publications.extend(control_publications);
        self.serial_apply_publications(bus, publications);
        total
    }

    pub(crate) fn serial_poll_pending(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
    ) -> usize {
        let publications = self.serial_driver.with_mut(|driver| driver.poll_control());
        self.serial_apply_publications(bus, publications)
    }

    pub(crate) fn serial_poll_host_output(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
    ) -> usize {
        let mut completed = 0;
        let mut publications = Vec::new();
        for port in 0..2 {
            let port_publications = self
                .serial_driver
                .with_mut(|driver| driver.poll_write(port));
            completed += port_publications.len();
            publications.extend(port_publications);
        }
        self.serial_apply_publications(bus, publications);
        completed
    }

    /// Feed bytes received from a serial peer into a channel and complete a
    /// pending read if one is waiting.
    pub(crate) fn serial_receive_input(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
        port: usize,
        bytes: &[u8],
    ) -> usize {
        let (total, publications) = self
            .serial_driver
            .with_mut(|driver| driver.deliver_input(port, bytes));
        self.serial_apply_publications(bus, publications);
        total
    }

    pub(crate) fn has_pending_serial_sync(&self) -> bool {
        self.pending_serial_sync.is_some()
    }

    pub(crate) fn service_pending_serial_sync(&mut self, cpu: &mut impl CpuOps) -> bool {
        let Some(parameter_block) = self.pending_serial_sync else {
            return true;
        };
        if let Some(result) = self
            .serial_driver
            .with_mut(|driver| driver.take_sync_result(parameter_block))
        {
            self.pending_serial_sync = None;
            cpu.write_reg(Register::D0, result as i32 as u32);
            true
        } else {
            false
        }
    }
}
#[cfg(all(test, unix, feature = "serial-unix"))]
mod unix_backend_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};

    fn open_test_pty() -> (File, PathBuf) {
        // SAFETY: each returned descriptor is checked and transferred to File.
        unsafe {
            let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
            assert!(master >= 0, "posix_openpt failed");
            assert_eq!(libc::grantpt(master), 0, "grantpt failed");
            assert_eq!(libc::unlockpt(master), 0, "unlockpt failed");
            let name = libc::ptsname(master);
            assert!(!name.is_null(), "ptsname failed");
            let path = std::ffi::CStr::from_ptr(name)
                .to_str()
                .expect("PTY path is UTF-8")
                .into();
            (File::from_raw_fd(master), path)
        }
    }

    fn open_test_driver(path: PathBuf) -> (SerialDriverState, SerialRef) {
        let mut driver = SerialDriverState::default();
        driver.configure_port_path(0, path);
        assert_eq!(driver.open_channel(0, SerialSide::Output), NO_ERR);
        (
            driver,
            SerialRef {
                port: 0,
                side: SerialSide::Output,
            },
        )
    }

    fn current_termios(driver: &SerialDriverState) -> libc::termios {
        let fd = driver.ports[0]
            .file
            .as_ref()
            .expect("opened PTY")
            .as_raw_fd();
        // SAFETY: the driver retains the PTY file descriptor and `termios` is writable.
        let mut termios: libc::termios = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::tcgetattr(fd, &mut termios) }, 0);
        termios
    }
    fn assert_same_termios(left: &libc::termios, right: &libc::termios) {
        assert_eq!(left.c_iflag, right.c_iflag);
        assert_eq!(left.c_oflag, right.c_oflag);
        assert_eq!(left.c_cflag, right.c_cflag);
        assert_eq!(left.c_lflag, right.c_lflag);
        assert_eq!(unsafe { libc::cfgetispeed(left) }, unsafe {
            libc::cfgetispeed(right)
        });
        assert_eq!(unsafe { libc::cfgetospeed(left) }, unsafe {
            libc::cfgetospeed(right)
        });
    }

    #[test]
    fn detached_configured_clone_reopens_backend_before_io() {
        let (mut master, path) = open_test_pty();
        let (driver, _) = open_test_driver(path.clone());
        let mut detached = driver.clone();

        assert_eq!(detached.write_output(0, b"lost"), Err(WRITE_ERR));
        assert_eq!(detached.read_host_input(0, 2), Err(READ_ERR));
        assert_eq!(detached.open_channel(0, SerialSide::Output), NO_ERR);

        master.write_all(b"rx").unwrap();
        wait_for_pty_input(&path);
        assert_eq!(detached.take_input(0, 2).unwrap(), b"rx");

        assert_eq!(detached.write_output(0, b"tx"), Ok(2));
        let mut received = [0; 2];
        master.read_exact(&mut received).unwrap();
        assert_eq!(&received, b"tx");
    }

    #[test]
    fn pty_control_applies_config_and_baud_to_host_termios() {
        let (_master, path) = open_test_pty();
        let (mut driver, reference) = open_test_driver(path);

        let mut config = [0u8; 12];
        config[0..2].copy_from_slice(&0xCC0Au16.to_be_bytes());
        assert_eq!(driver.control(reference, 8, &mut config), NO_ERR);
        let termios = current_termios(&driver);
        assert_eq!(termios.c_cflag & libc::CSIZE, libc::CS8);
        assert_ne!(termios.c_cflag & libc::CSTOPB, 0);
        assert_eq!(termios.c_cflag & libc::PARENB, 0);
        assert_eq!(termios.c_iflag & libc::INPCK, 0);
        assert_eq!(unsafe { libc::cfgetispeed(&termios) }, libc::B9600);
        assert_eq!(unsafe { libc::cfgetospeed(&termios) }, libc::B9600);

        // A PTY may silently reject CS6; that must return controlErr and roll back.
        let before_six_bit = current_termios(&driver);
        config[0..2].copy_from_slice(&0xD40Au16.to_be_bytes());
        let result = driver.control(reference, 8, &mut config);
        let termios = current_termios(&driver);
        if result == NO_ERR {
            assert_eq!(termios.c_cflag & libc::CSIZE, libc::CS6);
            assert_ne!(termios.c_cflag & libc::PARENB, 0);
            assert_ne!(termios.c_cflag & libc::PARODD, 0);
            assert_ne!(termios.c_iflag & libc::INPCK, 0);
        } else {
            assert_eq!(result, CONTROL_ERR);
            assert_same_termios(&termios, &before_six_bit);
        }

        // Odd parity uses POSIX c_cflag bits, not BasiliskII's c_oflag typo.
        let before_odd = current_termios(&driver);
        config[0..2].copy_from_slice(&0xDC0Au16.to_be_bytes());
        let result = driver.control(reference, 8, &mut config);
        let termios = current_termios(&driver);
        if result == NO_ERR {
            assert_eq!(termios.c_cflag & libc::CSIZE, libc::CS8);
            assert_ne!(termios.c_cflag & libc::PARENB, 0);
            assert_ne!(termios.c_cflag & libc::PARODD, 0);
            assert_ne!(termios.c_iflag & libc::INPCK, 0);
        } else {
            assert_eq!(result, CONTROL_ERR);
            assert_same_termios(&termios, &before_odd);
        }

        let before_even = current_termios(&driver);
        config[0..2].copy_from_slice(&0xFC0Au16.to_be_bytes());
        let result = driver.control(reference, 8, &mut config);
        let termios = current_termios(&driver);
        if result == NO_ERR {
            assert_eq!(termios.c_cflag & libc::CSIZE, libc::CS8);
            assert_ne!(termios.c_cflag & libc::PARENB, 0);
            assert_eq!(termios.c_cflag & libc::PARODD, 0);
            assert_ne!(termios.c_iflag & libc::INPCK, 0);
        } else {
            assert_eq!(result, CONTROL_ERR);
            assert_same_termios(&termios, &before_even);
        }

        let mut baud = [0u8; 12];
        baud[0..2].copy_from_slice(&19200u16.to_be_bytes());
        assert_eq!(driver.control(reference, 13, &mut baud), NO_ERR);
        assert_eq!(u16::from_be_bytes([baud[0], baud[1]]), 19200);
        let termios = current_termios(&driver);
        assert_eq!(unsafe { libc::cfgetispeed(&termios) }, libc::B19200);
        assert_eq!(unsafe { libc::cfgetospeed(&termios) }, libc::B19200);

        for (code, speed) in [
            (115, libc::B115200),
            (230, libc::B230400),
            (0x4A46, libc::B230400),
        ] {
            let before = current_termios(&driver);
            let result = driver.control(reference, code, &mut [0; 12]);
            let termios = current_termios(&driver);
            if result == NO_ERR {
                assert_eq!(unsafe { libc::cfgetispeed(&termios) }, speed);
                assert_eq!(unsafe { libc::cfgetospeed(&termios) }, speed);
            } else {
                assert_eq!(result, CONTROL_ERR);
                assert_same_termios(&termios, &before);
            }
        }

        #[cfg(target_os = "linux")]
        {
            let mut handshake = [0u8; 12];
            handshake[1] = 1; // SerShk.fCTS
            let before = current_termios(&driver);
            let result = driver.control(reference, 10, &mut handshake);
            let termios = current_termios(&driver);
            if result == NO_ERR {
                assert_ne!(termios.c_cflag & libc::CRTSCTS, 0);
            } else {
                assert_eq!(result, CONTROL_ERR);
                assert_same_termios(&termios, &before);
            }

            handshake[1] = 0;
            handshake[7] = 1; // SerShk.fDTR, honored by the extended call
            let before = current_termios(&driver);
            let result = driver.control(reference, 14, &mut handshake);
            let termios = current_termios(&driver);
            if result == NO_ERR {
                assert_ne!(termios.c_cflag & libc::CRTSCTS, 0);
            } else {
                assert_eq!(result, CONTROL_ERR);
                assert_same_termios(&termios, &before);
            }

            let before = current_termios(&driver);
            let result = driver.control(reference, 10, &mut handshake);
            let termios = current_termios(&driver);
            if result == NO_ERR {
                assert_eq!(termios.c_cflag & libc::CRTSCTS, 0);
            } else {
                assert_eq!(result, CONTROL_ERR);
                assert_same_termios(&termios, &before);
            }
        }
    }

    #[test]
    fn pty_misc_control_changes_hupcl_and_flushes_channel() {
        let (mut master, path) = open_test_pty();
        let (mut driver, reference) = open_test_driver(path.clone());

        let mut options = [0u8; 12];
        options[0] = 0x80; // Preserve DTR means clear HUPCL.
        assert_eq!(driver.control(reference, 16, &mut options), NO_ERR);
        assert_eq!(current_termios(&driver).c_cflag & libc::HUPCL, 0);

        options[0] = 0;
        assert_eq!(driver.control(reference, 16, &mut options), NO_ERR);
        assert_ne!(current_termios(&driver).c_cflag & libc::HUPCL, 0);

        master.write_all(b"flush").unwrap();
        wait_for_pty_input(&path);
        assert_eq!(driver.control(reference, 27, &mut [0; 12]), NO_ERR);
        assert!(driver.read_host_input(0, 5).unwrap().is_empty());
    }
}
