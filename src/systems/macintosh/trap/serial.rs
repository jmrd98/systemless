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
    pending_read: VecDeque<SerialPendingRead>,
    pending_write: VecDeque<SerialPendingWrite>,
    read_error: Option<i16>,
}

#[derive(Debug)]
struct SerialPendingRead {
    parameter_block: u32,
    buffer: u32,
    count: usize,
    completion_addr: u32,
}

#[derive(Debug)]
struct SerialPendingWrite {
    parameter_block: u32,
    completion_addr: u32,
    bytes: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct SerialWriteCompletion {
    pub(crate) parameter_block: u32,
    pub(crate) completion_addr: u32,
    pub(crate) result: i16,
    pub(crate) actual_count: usize,
}

impl SerialPortState {
    fn snapshot_clone(&self) -> Self {
        Self {
            configured: self.configured,
            device_path: self.device_path.clone(),
            file: None,
            output_open: false,
            config_word: self.config_word,
            baud_rate: self.baud_rate,
            input: self.input.clone(),
            output: self.output.clone(),
            cumulative_errors: self.cumulative_errors,
            pending_read: VecDeque::new(),
            pending_write: VecDeque::new(),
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
        let port = &mut self.ports[reference.port];
        if !port.output_open {
            return NOT_OPEN_ERR;
        }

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

    pub(crate) fn close_ref(&mut self, refnum: u16) -> (bool, Vec<(u32, u32)>) {
        let Some(reference) = self.refs.remove(&refnum) else {
            return (false, Vec::new());
        };
        let pending = if reference.side == SerialSide::Output {
            let port = &mut self.ports[reference.port];
            port.output_open = false;
            port.file = None;
            port.input.clear();
            port.read_error = None;
            let mut pending = port
                .pending_read
                .drain(..)
                .map(|pending| (pending.parameter_block, pending.completion_addr))
                .collect::<Vec<_>>();
            pending.extend(
                port.pending_write
                    .drain(..)
                    .map(|pending| (pending.parameter_block, pending.completion_addr)),
            );
            pending
        } else {
            Vec::new()
        };
        (true, pending)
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

    pub(crate) fn queue_pending_write(
        &mut self,
        port: usize,
        parameter_block: u32,
        completion_addr: u32,
        bytes: Vec<u8>,
    ) {
        self.ports[port]
            .pending_write
            .push_back(SerialPendingWrite {
                parameter_block,
                completion_addr,
                bytes,
            });
    }

    pub(crate) fn poll_pending_write(&mut self, port: usize) -> Option<SerialWriteCompletion> {
        let state = &mut self.ports[port];
        let pending = state.pending_write.pop_front()?;
        let (result, actual_count) = if let Some(file) = state.file.as_mut() {
            match file.write(&pending.bytes) {
                Ok(actual_count) => (NO_ERR, actual_count),
                Err(_) => (WRITE_ERR, 0),
            }
        } else if state.device_path.is_some() {
            (WRITE_ERR, 0)
        } else {
            state.output.extend_from_slice(&pending.bytes);
            (NO_ERR, pending.bytes.len())
        };
        Some(SerialWriteCompletion {
            parameter_block: pending.parameter_block,
            completion_addr: pending.completion_addr,
            result,
            actual_count,
        })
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
        self.ports[port]
            .pending_read
            .push_back(SerialPendingRead {
                parameter_block,
                buffer,
                count,
                completion_addr,
            });
    }

    pub(crate) fn take_pending_read_errors(&mut self, port: usize) -> Vec<(u32, u32, i16)> {
        let state = &mut self.ports[port];
        let error = state.read_error.take().unwrap_or(READ_ERR);
        state
            .pending_read
            .drain(..)
            .map(|pending| (pending.parameter_block, pending.completion_addr, error))
            .collect()
    }

    pub(crate) fn cancel_pending_io(&mut self, port: usize) -> Vec<(u32, u32)> {
        let state = &mut self.ports[port];
        let mut pending = state
            .pending_read
            .drain(..)
            .map(|request| (request.parameter_block, request.completion_addr))
            .collect::<Vec<_>>();
        pending.extend(
            state
                .pending_write
                .drain(..)
                .map(|request| (request.parameter_block, request.completion_addr)),
        );
        pending
    }

    pub(crate) fn deliver_input_to_pending_reads(
        &mut self,
        port: usize,
        bytes: &[u8],
    ) -> Vec<(u32, u32, u32, Vec<u8>)> {
        let state = &mut self.ports[port];
        state.input.extend(bytes);
        let mut completed = Vec::new();
        while let Some(pending) = state.pending_read.front() {
            let count = pending.count.min(state.input.len());
            if count == 0 {
                break;
            }
            let pending = state
                .pending_read
                .pop_front()
                .expect("pending read was checked");
            let data = state.input.drain(..count).collect();
            completed.push((
                pending.parameter_block,
                pending.buffer,
                pending.completion_addr,
                data,
            ));
        }
        completed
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
            let aborted = if cs_code == 1 && result != NOT_OPEN_ERR {
                driver.cancel_pending_io(reference.port)
            } else {
                Vec::new()
            };
            (result, aborted)
        });
        for (parameter_block, completion_addr) in aborted {
            bus.write_long(parameter_block + 40, 0);
            self.pending_file_completions.push_back(
                crate::process_context::PendingFileCompletion {
                    parameter_block,
                    completion_addr,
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
                Err(_) => {
                    let pending = self
                        .serial_driver
                        .with_mut(|driver| driver.take_pending_read_errors(port));
                    for (parameter_block, completion_addr, error) in pending {
                        bus.write_long(parameter_block + 40, 0);
                        self.pending_file_completions.push_back(
                            crate::process_context::PendingFileCompletion {
                                parameter_block,
                                completion_addr,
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

    pub(crate) fn serial_poll_host_output(
        &mut self,
        bus: &mut crate::memory::MacMemoryBus,
    ) -> usize {
        let mut completed = 0;
        for port in 0..2 {
            let write = self
                .serial_driver
                .with_mut(|driver| driver.poll_pending_write(port));
            if let Some(write) = write {
                bus.write_long(write.parameter_block + 40, write.actual_count as u32);
                self.pending_file_completions.push_back(
                    crate::process_context::PendingFileCompletion {
                        parameter_block: write.parameter_block,
                        completion_addr: write.completion_addr,
                        result: write.result,
                    },
                );
                completed += 1;
            }
        }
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
        let completed = self
            .serial_driver
            .with_mut(|driver| driver.deliver_input_to_pending_reads(port, bytes));
        let mut total = 0;
        for (parameter_block, buffer, completion_addr, data) in completed {
            bus.write_bytes(buffer, &data);
            bus.write_long(parameter_block + 40, data.len() as u32);
            self.pending_file_completions.push_back(
                crate::process_context::PendingFileCompletion {
                    parameter_block,
                    completion_addr,
                    result: 0,
                },
            );
            total += data.len();
        }
        total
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
