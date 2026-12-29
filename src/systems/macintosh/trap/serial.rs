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

#[derive(Debug, Default)]
pub(crate) struct SerialDriverState {
    ports: [SerialPortState; 2],
    refs: HashMap<u16, SerialRef>,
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
            refs: HashMap::new(),
        }
    }
}

#[derive(Debug, Default)]
struct SerialPortState {
    configured: bool,
    device_path: Option<PathBuf>,
    file: Option<File>,
    output_open: bool,
    config_word: u16,
    baud_rate: u16,
    input: VecDeque<u8>,
    output: Vec<u8>,
    cumulative_errors: u16,
    pending_read: Option<SerialPendingRead>,
    read_error: Option<i16>,
}

#[derive(Debug)]
struct SerialPendingRead {
    parameter_block: u32,
    buffer: u32,
    count: usize,
    completion_addr: u32,
}

impl SerialPortState {
    fn snapshot_clone(&self) -> Self {
        Self {
            configured: self.configured,
            device_path: self.device_path.clone(),
            file: None,
            output_open: self.output_open,
            config_word: self.config_word,
            baud_rate: self.baud_rate,
            input: self.input.clone(),
            output: self.output.clone(),
            cumulative_errors: self.cumulative_errors,
            pending_read: None,
            read_error: None,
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
        state.output_open = false;
    }

    pub(crate) fn open_channel(&mut self, port: usize, side: SerialSide) -> i16 {
        if side != SerialSide::Output {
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
                Ok(file) => self.ports[port].file = Some(file),
                Err(_) => return OPEN_ERR,
            }
        }
        self.ports[port].output_open = true;
        NO_ERR
    }

    pub(crate) fn open_ref(&mut self, refnum: u16, port: usize, side: SerialSide) {
        self.refs.insert(refnum, SerialRef { port, side });
    }

    pub(crate) fn ref_info(&self, refnum: u16) -> Option<SerialRef> {
        self.refs.get(&refnum).copied()
    }

    pub(crate) fn output_open(&self, port: usize) -> bool {
        self.ports[port].output_open
    }

    pub(crate) fn control(
        &mut self,
        reference: SerialRef,
        cs_code: u16,
        cs_param: &mut [u8; 12],
    ) -> i16 {
        if !self.ports[reference.port].output_open {
            return NOT_OPEN_ERR;
        }
        match cs_code {
            1 => {
                self.ports[reference.port].input.clear();
                NO_ERR
            }
            8 => {
                let config = u16::from_be_bytes([cs_param[0], cs_param[1]]);
                if !Self::valid_config(config) {
                    return PARAM_ERR;
                }
                self.ports[reference.port].config_word = config;
                NO_ERR
            }
            9 => NO_ERR,
            10 | 11 | 12 | 14 | 16 | 17 | 18 | 19 | 20 | 27 | 28 | 30 | 31 => NO_ERR,
            115 | 230 | 0x4A46 | 0x6A66 => NO_ERR,
            13 => {
                let requested = u16::from_be_bytes([cs_param[0], cs_param[1]]);
                let actual = Self::clamp_baud(requested);
                cs_param[0..2].copy_from_slice(&actual.to_be_bytes());
                self.ports[reference.port].baud_rate = actual;
                NO_ERR
            }
            _ => CONTROL_ERR,
        }
    }

    #[cfg(test)]
    pub(crate) fn push_input(&mut self, port: usize, bytes: &[u8]) {
        self.ports[port].input.extend(bytes);
    }

    pub(crate) fn read_host_input(&mut self, port: usize, max: usize) -> Result<Vec<u8>, i16> {
        let Some(file) = self.ports[port].file.as_mut() else {
            return Ok(Vec::new());
        };
        match read_host_device(file, max) {
            Ok(bytes) => Ok(bytes),
            Err(_) => {
                self.ports[port].read_error = Some(READ_ERR);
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
        Ok(Vec::new())
    }

    pub(crate) fn close_ref(&mut self, refnum: u16) -> bool {
        let Some(reference) = self.refs.remove(&refnum) else {
            return false;
        };
        if reference.side == SerialSide::Output {
            let port = &mut self.ports[reference.port];
            port.output_open = false;
            port.file = None;
            port.input.clear();
            port.pending_read = None;
            port.read_error = None;
        }
        true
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
        state.output.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    #[cfg(test)]
    pub(crate) fn output_bytes(&self, port: usize) -> &[u8] {
        &self.ports[port].output
    }

    pub(crate) fn queue_read(
        &mut self,
        port: usize,
        parameter_block: u32,
        buffer: u32,
        count: usize,
        completion_addr: u32,
    ) {
        self.ports[port].pending_read = Some(SerialPendingRead {
            parameter_block,
            buffer,
            count,
            completion_addr,
        });
    }

    pub(crate) fn take_pending_read_error(&mut self, port: usize) -> Option<(u32, u32, i16)> {
        let pending = self.ports[port].pending_read.take()?;
        let error = self.ports[port].read_error.take().unwrap_or(READ_ERR);
        Some((pending.parameter_block, pending.completion_addr, error))
    }

    pub(crate) fn cancel_pending_read(&mut self, port: usize) -> Option<(u32, u32)> {
        self.ports[port]
            .pending_read
            .take()
            .map(|pending| (pending.parameter_block, pending.completion_addr))
    }

    pub(crate) fn deliver_input_to_pending_read(
        &mut self,
        port: usize,
        bytes: &[u8],
    ) -> Option<(u32, u32, u32, Vec<u8>)> {
        let state = &mut self.ports[port];
        state.input.extend(bytes);
        let pending = state.pending_read.as_ref()?;
        let count = pending.count.min(state.input.len());
        if count == 0 {
            return None;
        }
        let pending = state.pending_read.take().expect("pending read was checked");
        let data = state.input.drain(..count).collect();
        Some((
            pending.parameter_block,
            pending.buffer,
            pending.completion_addr,
            data,
        ))
    }

    pub(crate) fn status(
        &mut self,
        reference: SerialRef,
        cs_code: u16,
        cs_param: &mut [u8; 12],
    ) -> i16 {
        if !self.ports[reference.port].output_open {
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
                    u8::from(port.pending_read.is_some()),
                    0, // wrPend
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
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(Vec::new()),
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

    pub(crate) fn serial_control(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
        reference: SerialRef,
        cs_code: u16,
        cs_param: &mut [u8; 12],
    ) -> i16 {
        let (result, aborted) = self.serial_driver.with_mut(|driver| {
            let result = driver.control(reference, cs_code, cs_param);
            let aborted = if result == NO_ERR && cs_code == 1 {
                driver.ports[reference.port].pending_read.take()
            } else {
                None
            };
            (result, aborted)
        });
        if let Some(pending) = aborted {
            bus.write_long(pending.parameter_block + 40, 0);
            self.pending_file_completions.push_back(
                crate::process_context::PendingFileCompletion {
                    parameter_block: pending.parameter_block,
                    completion_addr: pending.completion_addr,
                    result: ABORT_ERR,
                },
            );
        }
        result
    }

    /// Read any available bytes from configured host devices and feed them
    /// into the shared serial channels.
    pub(crate) fn serial_poll_host_input(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
    ) -> usize {
        let mut total = 0;
        for port in 0..2 {
            match self
                .serial_driver
                .with_mut(|driver| driver.read_host_input(port, 256))
            {
                Ok(data) if !data.is_empty() => {
                    total += self.serial_receive_input(bus, port, &data);
                }
                Err(error) => {
                    let pending = self.serial_driver.with_mut(|driver| {
                        let pending = driver.ports[port].pending_read.take();
                        if pending.is_some() {
                            driver.ports[port].read_error = None;
                        }
                        pending
                    });
                    if let Some(pending) = pending {
                        bus.write_long(pending.parameter_block + 40, 0);
                        self.pending_file_completions.push_back(
                            crate::process_context::PendingFileCompletion {
                                parameter_block: pending.parameter_block,
                                completion_addr: pending.completion_addr,
                                result: error,
                            },
                        );
                    }
                }
                Ok(_) => {}
            }
        }
        total
    }

    /// Feed bytes received from a serial peer into a channel and complete a
    /// pending read if one is waiting.
    pub(crate) fn serial_receive_input(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
        port: usize,
        bytes: &[u8],
    ) -> usize {
        let completed = self.serial_driver.with_mut(|driver| {
            let state = &mut driver.ports[port];
            state.input.extend(bytes);
            let pending = state.pending_read.take()?;
            let take = pending.count.min(state.input.len());
            if take == 0 {
                state.pending_read = Some(pending);
                return None;
            }
            let data: Vec<u8> = state.input.drain(..take).collect();
            Some((pending, data))
        });
        let Some((pending, data)) = completed else {
            return 0;
        };
        bus.write_bytes(pending.buffer, &data);
        bus.write_long(pending.parameter_block + 40, data.len() as u32);
        self.pending_file_completions.push_back(
            crate::process_context::PendingFileCompletion {
                parameter_block: pending.parameter_block,
                completion_addr: pending.completion_addr,
                result: 0,
            },
        );
        data.len()
    }
}
