//! Typed Device Manager dispatch for PowerPC imports.

use super::*;
use crate::process_context::SharedProcessValue;
use crate::trap::serial::SerialIoMode;

const NOT_OPEN_ERR: i16 = -28;

fn ppc_apply_device_serial_publications(
    memory: &mut PpcSectionMem,
    pending_file_completions: &mut VecDeque<(u32, u32)>,
    publications: Vec<crate::trap::serial::SerialPublication>,
) -> usize {
    super::dispatch_files::ppc_apply_serial_publications(
        memory,
        pending_file_completions,
        publications,
    )
}

pub(super) struct PpcDeviceDispatchContext<'a> {
    pub(super) binding: &'a PpcImportBinding,
    pub(super) cpu: &'a mut PpcCpu,
    pub(super) memory: &'a mut PpcSectionMem,
    pub(super) current_gdevice: u32,
    pub(super) screen_clut: &'a mut [[u16; 3]; 256],
    pub(super) display_gamma: &'a SharedProcessDisplayGamma,
    pub(super) toolbox_startup: &'a mut PpcToolboxStartupState,
    pub(super) sound: &'a mut PpcSoundState,
    pub(super) serial_driver: &'a SharedProcessValue<crate::trap::serial::SerialDriverState>,
    pub(super) next_file_ref_num: &'a mut i16,
    pub(super) pending_file_completions: &'a mut VecDeque<(u32, u32)>,
}

pub(super) fn dispatch_device_import(
    context: PpcDeviceDispatchContext<'_>,
) -> Option<PpcImportAction> {
    let PpcDeviceDispatchContext {
        binding,
        cpu,
        memory,
        current_gdevice,
        screen_clut,
        display_gamma,
        toolbox_startup,
        sound,
        serial_driver,
        next_file_ref_num,
        pending_file_completions,
    } = context;

    match binding.dispatcher_target {
        PpcImportDispatcherTarget::AutoSleepControl => {
            // AutoSleepControl(Boolean enableSleep): false increments the
            // disable level, and true decrements it. A classic guest cannot
            // put the host to sleep, but this preserves the guest's Power
            // Manager state and its paired query.
            // Inside Macintosh: Devices (1994), pp. 6-43–6-44.
            if cpu.gpr[3] as u8 == 0 {
                toolbox_startup.auto_sleep_disable_level =
                    toolbox_startup.auto_sleep_disable_level.saturating_add(1);
            } else {
                toolbox_startup.auto_sleep_disable_level =
                    toolbox_startup.auto_sleep_disable_level.saturating_sub(1);
            }
            Some(PpcImportAction::ReturnPreserve)
        }
        PpcImportDispatcherTarget::IsAutoSlpControlDisabled => {
            // Boolean IsAutoSlpControlDisabled(); Devices (1994), p. 6-44.
            Some(PpcImportAction::Return(u32::from(
                toolbox_startup.auto_sleep_disable_level != 0,
            )))
        }
        PpcImportDispatcherTarget::GetDCtlEntry => {
            Some(PpcImportAction::Return(if cpu.gpr[3] as u16 as i16 == 0 {
                PPC_MAIN_DCE_HANDLE
            } else {
                0
            }))
        }
        PpcImportDispatcherTarget::GetADBInfo => {
            // Inside Macintosh: Devices (1994), pp. 5-37 and 5-43--5-44:
            // the standard ADB table exposes the keyboard at address 2 and
            // mouse at address 3 through a packed ten-byte ADBDataBlock.
            let info_ptr = cpu.gpr[3];
            let address = cpu.gpr[4] as u8;
            let device = match address {
                2 => Some((2u8, 2u8)),
                3 => Some((1u8, 3u8)),
                _ => None,
            };
            let result = if let Some((handler_id, original_address)) = device {
                if info_ptr != 0 && ppc_memory_can_write_bytes(memory, info_ptr, 10) {
                    let _ = memory.write_u8(info_ptr, handler_id);
                    let _ = memory.write_u8(info_ptr + 1, original_address);
                    let _ = memory.write_u32_be(info_ptr + 2, 0);
                    let _ = memory.write_u32_be(info_ptr + 6, 0);
                }
                PPC_NO_ERR
            } else {
                -1
            };
            Some(PpcImportAction::Return(ppc_i16_result(result)))
        }
        PpcImportDispatcherTarget::OpenDriver => {
            let name = ppc_read_pstring_bytes(memory, cpu.gpr[3])
                .map(|name| decode_mac_roman(&name))
                .unwrap_or_default();
            if cpu.gpr[4] != 0 && ppc_memory_can_write_bytes(memory, cpu.gpr[4], 2) {
                let _ = memory.write_u16_be(cpu.gpr[4], 0);
            }
            if let Some((port, side)) =
                serial_driver.with_ref(|driver| driver.configured_name(&name))
            {
                let open_result = serial_driver.with_mut(|driver| driver.open_channel(port, side));
                if open_result == PPC_NO_ERR {
                    let ref_num = *next_file_ref_num;
                    if let Some(next) = ref_num.checked_add(1) {
                        *next_file_ref_num = next;
                        serial_driver.with_mut(|driver| {
                            driver.open_ref(ref_num as u16, port, side);
                        });
                        if cpu.gpr[4] != 0 && ppc_memory_can_write_bytes(memory, cpu.gpr[4], 2) {
                            let _ = memory.write_u16_be(cpu.gpr[4], ref_num as u16);
                        }
                        return Some(PpcImportAction::Return(ppc_i16_result(PPC_NO_ERR)));
                    }
                }
                if ppc_hle_trace_enabled() {
                    eprintln!("[PPC-TRACE] OpenDriver name={name:?} -> openErr");
                }
                return Some(PpcImportAction::Return(ppc_i16_result(PPC_OPEN_ERR)));
            }
            if ppc_hle_trace_enabled() {
                eprintln!("[PPC-TRACE] OpenDriver name={name:?} -> openErr");
            }
            // Inside Macintosh: Devices (1994), pp. 1-13 and 1-40--1-41:
            // OpenDriver searches installed units and DRVR resources. PPC HLE
            // exposes neither legacy serial nor AppleTalk device drivers, so
            // the documented openErr response disables those optional paths.
            Some(PpcImportAction::Return(ppc_i16_result(PPC_OPEN_ERR)))
        }
        PpcImportDispatcherTarget::SerialCompat(operation) => {
            Some(ppc_serial_compat(
                operation,
                cpu,
                memory,
                serial_driver,
                pending_file_completions,
            ))
        }
        PpcImportDispatcherTarget::PBKillIO => {
            let pb = cpu.gpr[3];
            let result = match pb
                .checked_add(24)
                .and_then(|address| memory.read_u16_be(address))
            {
                Some(refnum) => {
                    let result = if let Some(reference) =
                        serial_driver.with_ref(|driver| driver.ref_info(refnum))
                    {
                        let (result, publications) =
                            serial_driver.with_mut(|driver| driver.cancel_control(reference));
                        ppc_apply_device_serial_publications(
                            memory,
                            pending_file_completions,
                            publications,
                        );
                        result
                    } else {
                        NOT_OPEN_ERR
                    };
                    let _ = memory.write_u16_be(pb + 16, result as u16);
                    result
                }
                None => PPC_PARAM_ERR,
            };
            Some(PpcImportAction::Return(ppc_i16_result(result)))
        }
        PpcImportDispatcherTarget::Status => {
            // No legacy device drivers are installed. A status request for a
            // driver that failed OpenDriver must report the absent unit.
            // Inside Macintosh: Devices (1994), pp. 1-76--1-79.
            Some(PpcImportAction::Return(ppc_i16_result(PPC_OPEN_ERR)))
        }
        PpcImportDispatcherTarget::Control => {
            if cpu.gpr[3] as u16 as i16 == -4 {
                let result = legacy_sound_control(memory, sound, cpu.gpr[4] as u16, cpu.gpr[5]);
                return Some(PpcImportAction::Return(ppc_i16_result(result)));
            }
            Some(PpcImportAction::Return(ppc_i16_result(ppc_control(
                cpu,
                memory,
                current_gdevice,
                screen_clut,
                display_gamma,
                toolbox_startup,
            ))))
        }
        PpcImportDispatcherTarget::PBControl | PpcImportDispatcherTarget::PBControlAsync => {
            let mode = if matches!(
                binding.dispatcher_target,
                PpcImportDispatcherTarget::PBControlAsync
            ) {
                SerialIoMode::Asynchronous
            } else {
                SerialIoMode::Synchronous
            };
            let pb = cpu.gpr[3];
            if pb.checked_add(24).and_then(|p| memory.read_u16_be(p)) == Some((-4i16) as u16) {
                let result = pb
                    .checked_add(28)
                    .and_then(|param| {
                        let code = memory.read_u16_be(pb + 26)?;
                        Some(legacy_sound_control(memory, sound, code, param))
                    })
                    .unwrap_or(PPC_PARAM_ERR);
                let _ = memory.write_u16_be(pb + 16, result as u16);
                return Some(PpcImportAction::Return(ppc_i16_result(result)));
            }
            if let Some(reference) = pb
                .checked_add(24)
                .and_then(|p| memory.read_u16_be(p))
                .and_then(|refnum| serial_driver.with_ref(|driver| driver.ref_info(refnum)))
            {
                let cs_code = memory.read_u16_be(pb + 26).unwrap_or(0);
                let mut cs_param = [0u8; 12];
                for (index, byte) in cs_param.iter_mut().enumerate() {
                    *byte = memory.read_u8(pb + 28 + index as u32).unwrap_or(0);
                }
                let completion_addr = memory.read_u32_be(pb + 12).unwrap_or(0);
                let (result, publications) = serial_driver.with_mut(|driver| {
                    driver.submit_control(
                        reference,
                        cs_code,
                        &mut cs_param,
                        mode,
                        pb,
                        completion_addr,
                    )
                });
                ppc_apply_device_serial_publications(
                    memory,
                    pending_file_completions,
                    publications,
                );
                return Some(PpcImportAction::Return(ppc_i16_result(result)));
            }
            Some(PpcImportAction::Return(ppc_i16_result(ppc_pb_control(
                cpu,
                memory,
                current_gdevice,
                screen_clut,
                display_gamma,
                toolbox_startup,
            ))))
        }
        PpcImportDispatcherTarget::PBStatus | PpcImportDispatcherTarget::PBStatusAsync => {
            let mode = if matches!(
                binding.dispatcher_target,
                PpcImportDispatcherTarget::PBStatusAsync
            ) {
                SerialIoMode::Asynchronous
            } else {
                SerialIoMode::Synchronous
            };
            let pb = cpu.gpr[3];
            if let Some(reference) = pb
                .checked_add(24)
                .and_then(|p| memory.read_u16_be(p))
                .and_then(|refnum| serial_driver.with_ref(|driver| driver.ref_info(refnum)))
            {
                let cs_code = memory.read_u16_be(pb + 26).unwrap_or(0);
                let mut cs_param = [0u8; 12];
                for (index, byte) in cs_param.iter_mut().enumerate() {
                    *byte = memory.read_u8(pb + 28 + index as u32).unwrap_or(0);
                }
                let completion_addr = memory.read_u32_be(pb + 12).unwrap_or(0);
                let (result, publications) = serial_driver.with_mut(|driver| {
                    driver.submit_status(
                        reference,
                        cs_code,
                        &mut cs_param,
                        mode,
                        pb,
                        completion_addr,
                    )
                });
                ppc_apply_device_serial_publications(
                    memory,
                    pending_file_completions,
                    publications,
                );
                return Some(PpcImportAction::Return(ppc_i16_result(result)));
            }
            Some(PpcImportAction::Return(ppc_i16_result(ppc_pb_status(cpu, memory))))
        }
        _ => None,
    }
}

fn ppc_serial_compat(
    operation: PpcSerialOperation,
    cpu: &PpcCpu,
    memory: &mut PpcSectionMem,
    serial_driver: &SharedProcessValue<crate::trap::serial::SerialDriverState>,
    pending_file_completions: &mut VecDeque<(u32, u32)>,
) -> PpcImportAction {
    let refnum = cpu.gpr[3] as u16;
    let Some(reference) = serial_driver.with_ref(|driver| driver.ref_info(refnum)) else {
        return PpcImportAction::Return(ppc_i16_result(NOT_OPEN_ERR));
    };
    match operation {
        PpcSerialOperation::CloseDriver => {
            let (closed, publications) = serial_driver.with_mut(|driver| driver.close_ref(refnum));
            ppc_apply_device_serial_publications(
                memory,
                pending_file_completions,
                publications,
            );
            PpcImportAction::Return(ppc_i16_result(if closed { 0 } else { NOT_OPEN_ERR }))
        }
        PpcSerialOperation::KillIO => {
            let (result, publications) =
                serial_driver.with_mut(|driver| driver.cancel_control(reference));
            ppc_apply_device_serial_publications(
                memory,
                pending_file_completions,
                publications,
            );
            PpcImportAction::Return(ppc_i16_result(result))
        }
        PpcSerialOperation::SerReset => {
            let mut param = [0u8; 12];
            param[0..2].copy_from_slice(&(cpu.gpr[4] as u16).to_be_bytes());
            let result = serial_driver.with_mut(|driver| driver.control(reference, 8, &mut param));
            PpcImportAction::Return(ppc_i16_result(result))
        }
        PpcSerialOperation::SerSetBuf => {
            let mut param = [0u8; 12];
            param[0..4].copy_from_slice(&cpu.gpr[4].to_be_bytes());
            param[4..6].copy_from_slice(&(cpu.gpr[5] as u16).to_be_bytes());
            let result = serial_driver.with_mut(|driver| driver.control(reference, 9, &mut param));
            PpcImportAction::Return(ppc_i16_result(result))
        }
        PpcSerialOperation::SerHShake => {
            let mut param = [0u8; 12];
            let pointer = cpu.gpr[4];
            for (index, byte) in param.iter_mut().take(8).enumerate() {
                *byte = memory.read_u8(pointer + index as u32).unwrap_or(0);
            }
            let result = serial_driver.with_mut(|driver| driver.control(reference, 10, &mut param));
            PpcImportAction::Return(ppc_i16_result(result))
        }
        PpcSerialOperation::SerSetBrk | PpcSerialOperation::SerClrBrk => {
            let code = if operation == PpcSerialOperation::SerSetBrk {
                12
            } else {
                11
            };
            let mut param = [0u8; 12];
            let result =
                serial_driver.with_mut(|driver| driver.control(reference, code, &mut param));
            PpcImportAction::Return(ppc_i16_result(result))
        }
        PpcSerialOperation::SerGetBuf => {
            let mut param = [0u8; 12];
            let result = serial_driver.with_mut(|driver| driver.status(reference, 2, &mut param));
            if result == 0 {
                let count = u32::from_be_bytes([param[0], param[1], param[2], param[3]]);
                let _ = memory.write_u32_be(cpu.gpr[4], count);
            }
            PpcImportAction::Return(ppc_i16_result(result))
        }
        PpcSerialOperation::SerStatus => {
            let pointer = cpu.gpr[4];
            let mut param = [0u8; 12];
            let result = serial_driver.with_mut(|driver| driver.status(reference, 8, &mut param));
            if result == 0 {
                let status = [
                    param[0], // cumErrs
                    param[1], // xOffSent
                    param[2], // rdPend
                    param[3], // wrPend
                    param[4], // ctsHold
                    param[5], // xOffHold
                ];
                for (index, byte) in status.into_iter().enumerate() {
                    let _ = memory.write_u8(pointer + index as u32, byte);
                }
            }
            PpcImportAction::Return(ppc_i16_result(result))
        }
    }
}

fn legacy_sound_control(
    memory: &mut PpcSectionMem,
    sound: &mut PpcSoundState,
    code: u16,
    param: u32,
) -> i16 {
    if !matches!(code, 2 | 3) {
        return -17; // controlErr
    }
    let Some(value) = memory.read_u16_be(param) else {
        return PPC_PARAM_ERR;
    };
    if code == 3 {
        // Square-wave amplitude, reflected in SoundLevel; see the 68k path.
        let _ = memory.write_u8(
            crate::memory::globals::addr::SOUND_LEVEL,
            value.min(255) as u8,
        );
    } else {
        super::dispatch_sound::set_legacy_sound_volume(memory, sound, value.min(7) as u8);
    }
    PPC_NO_ERR
}
