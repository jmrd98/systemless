use super::*;
use crate::trap::serial::{
    SerialIoDirection, SerialIoMode, SerialIoRequestSpec, SerialIoSubmit, SerialRef, SerialSide,
};

fn write_68k_serial_completion_probe(
    bus: &mut crate::memory::MacMemoryBus,
    callback: u32,
    counter: u32,
    observed_result: u32,
    observed_act: u32,
) {
    let words = [
        0x227C,
        (counter >> 16) as u16,
        counter as u16, // MOVE.L #counter,A1
        0x5291,         // ADDQ.L #1,(A1)
        0x247C,
        (observed_result >> 16) as u16,
        observed_result as u16, // MOVE.L #observed_result,A2
        0x3228,
        0x0010, // MOVE.W 16(A0),D1
        0x3481, // MOVE.W D1,(A2)
        0x267C,
        (observed_act >> 16) as u16,
        observed_act as u16, // MOVE.L #observed_act,A3
        0x2428,
        0x0028, // MOVE.L 40(A0),D2
        0x2682, // MOVE.L D2,(A3)
        0x4E75, // RTS
    ];
    for (index, word) in words.into_iter().enumerate() {
        bus.write_word(callback + index as u32 * 2, word);
    }
}

fn write_ppc_serial_completion_probe(
    memory: &mut crate::loader::ppc::PpcSectionMem,
    callback: u32,
    counter: u32,
    observed_result: u32,
    observed_act: u32,
) {
    let words = [
        0x3C80_0000 | u32::from((counter >> 16) as u16), // lis r4,counter@h
        0x6084_0000 | u32::from(counter as u16),         // ori r4,r4,counter@l
        0x80A4_0000,                                     // lwz r5,0(r4)
        0x38A5_0001,                                     // addi r5,r5,1
        0x90A4_0000,                                     // stw r5,0(r4)
        0x3CC0_0000 | u32::from((observed_result >> 16) as u16), // lis r6
        0x60C6_0000 | u32::from(observed_result as u16), // ori r6,r6
        0xA8A3_0010,                                     // lha r5,16(r3)
        0x90A6_0000,                                     // stw r5,0(r6)
        0x3CE0_0000 | u32::from((observed_act >> 16) as u16), // lis r7
        0x60E7_0000 | u32::from(observed_act as u16),    // ori r7,r7
        0x80A3_0028,                                     // lwz r5,40(r3)
        0x90A7_0000,                                     // stw r5,0(r7)
        0x4E80_0020,                                     // blr
    ];
    for (index, word) in words.into_iter().enumerate() {
        memory
            .write_u32_be(callback + index as u32 * 4, word)
            .expect("PPC completion probe memory");
    }
}

#[cfg(all(unix, feature = "serial-unix"))]
fn open_serial_runner_pty() -> (std::fs::File, std::path::PathBuf) {
    use std::os::fd::FromRawFd;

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
        (std::fs::File::from_raw_fd(master), path)
    }
}

#[test]
fn fixture_runner_config_applies_serial_port_paths() {
    let config = FixtureRunnerConfig {
        serial_port_a: Some("/nonexistent/serial-a".into()),
        serial_port_b: Some("/nonexistent/serial-b".into()),
        ..FixtureRunnerConfig::default()
    };
    let runner = FixtureRunner::new(1024 * 1024, config);

    assert_eq!(
        runner.dispatcher.serial_driver.configured_name(".AOut"),
        Some((0, SerialSide::Output))
    );
    assert_eq!(
        runner.dispatcher.serial_driver.configured_name(".BOut"),
        Some((1, SerialSide::Output))
    );
    assert_eq!(
        runner
            .dispatcher
            .serial_driver
            .with_mut(|driver| driver.open_channel(0, SerialSide::Output)),
        -23
    );
}

#[test]
fn fixture_runner_shared_serial_configuration_reaches_both_cpu_paths() {
    let config = FixtureRunnerConfig {
        serial_port_a: Some("/nonexistent/serial-shared".into()),
        ..FixtureRunnerConfig::default()
    };
    let mut runner = FixtureRunner::new(8 * 1024 * 1024, config);
    let native = load_pef_application(&crate::loader::ppc::tests::synthetic_pef_with_import(
        b"OpenDriver",
    ))
    .unwrap();
    runner.init_ppc_app(native);
    let ppc_app = runner
        .native
        .adapter_mut(NativeEngineRole::Application)
        .expect("native application installed");
    assert!(runner
        .dispatcher
        .serial_driver
        .ptr_eq(&ppc_app.process_file_system.serial_driver));

    for serial in [
        &runner.dispatcher.serial_driver,
        &ppc_app.process_file_system.serial_driver,
    ] {
        assert_eq!(
            serial.with_ref(|driver| driver.configured_name(".AOut")),
            Some((0, SerialSide::Output))
        );
        assert_eq!(
            serial.with_ref(|driver| driver.configured_name(".AIn")),
            Some((0, SerialSide::Input))
        );
        assert_eq!(
            serial.with_ref(|driver| driver.configured_name(".BOut")),
            None
        );
        assert_eq!(
            serial.with_mut(|driver| driver.open_channel(0, SerialSide::Output)),
            -23,
            "both CPU paths observe the configured host path"
        );
    }
}

#[test]
fn fixture_runner_shared_serial_channel_visible_across_cpu_paths() {
    let mut runner = FixtureRunner::new(8 * 1024 * 1024, FixtureRunnerConfig::default());
    runner
        .dispatcher
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let native = load_pef_application(&crate::loader::ppc::tests::synthetic_pef_with_import(
        b"OpenDriver",
    ))
    .unwrap();
    runner.init_ppc_app(native);
    let ppc_app = runner
        .native
        .adapter_mut(NativeEngineRole::Application)
        .expect("native application installed");
    assert!(runner
        .dispatcher
        .serial_driver
        .ptr_eq(&ppc_app.process_file_system.serial_driver));

    let refnum = runner
        .dispatcher
        .serial_driver
        .with_ref(|driver| driver.driver_refnum(0, SerialSide::Output))
        .expect("configured serial output entry");
    assert_eq!(
        ppc_app
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.ref_info(refnum)),
        Some(crate::trap::serial::SerialRef {
            port: 0,
            side: SerialSide::Output,
        })
    );
    assert_eq!(
        runner
            .dispatcher
            .serial_driver
            .with_mut(|driver| driver.open_channel(0, SerialSide::Output)),
        0
    );
    assert_eq!(
        ppc_app
            .process_file_system
            .serial_driver
            .with_mut(|driver| driver.open_channel(0, SerialSide::Input)),
        0
    );
    assert_eq!(
        ppc_app
            .process_file_system
            .serial_driver
            .with_mut(|driver| driver.write_output(0, b"shared")),
        Ok(6)
    );
    assert_eq!(
        runner
            .dispatcher
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        b"shared"
    );
}

#[test]
#[cfg(all(unix, feature = "serial-unix"))]
fn fixture_runner_detached_serial_snapshot_preserves_path_and_requires_reopen() {
    use crate::trap::serial::{
        SerialIoDirection, SerialIoMode, SerialIoRequestSpec, SerialIoSubmit, SerialRef,
    };

    let config = FixtureRunnerConfig {
        serial_port_a: Some("/dev/null".into()),
        ..FixtureRunnerConfig::default()
    };
    let mut runner = FixtureRunner::new(1024 * 1024, config);
    let output_reference = SerialRef {
        port: 0,
        side: SerialSide::Output,
    };
    assert_eq!(
        runner
            .dispatcher
            .serial_driver
            .with_mut(|driver| driver.open_channel(0, SerialSide::Output)),
        0
    );
    assert_eq!(
        runner
            .dispatcher
            .serial_driver
            .with_mut(|driver| driver.open_channel(0, SerialSide::Input)),
        0
    );
    runner.dispatcher.serial_driver.with_mut(|driver| {
        driver.push_input(0, b"stale");
        let (submit, _) = driver.submit_io(SerialIoRequestSpec {
            reference: output_reference,
            direction: SerialIoDirection::Write,
            mode: SerialIoMode::Asynchronous,
            parameter_block: 0x310000,
            buffer: 0x310100,
            request_count: 1,
            completion_addr: 0x310200,
            write_bytes: vec![b'x'],
        });
        assert_eq!(submit, SerialIoSubmit::Queued);
    });
    let out_ref = runner
        .dispatcher
        .serial_driver
        .with_ref(|driver| driver.driver_refnum(0, SerialSide::Output))
        .expect("configured serial output entry");
    let snapshot = runner.process_context.detached_vfs_snapshot();
    assert_eq!(
        snapshot.serial_driver.configured_name(".AOut"),
        Some((0, SerialSide::Output))
    );
    assert_eq!(
        snapshot.serial_driver.ref_info(out_ref),
        Some(output_reference)
    );

    let replacement_config = FixtureRunnerConfig {
        serial_port_a: runner.config.serial_port_a.clone(),
        serial_port_b: runner.config.serial_port_b.clone(),
        ..FixtureRunnerConfig::default()
    };
    let mut replacement =
        FixtureRunner::new_with_file_system(1024 * 1024, replacement_config, snapshot);
    let replacement_driver = &replacement.dispatcher.serial_driver;
    assert_eq!(
        replacement_driver.with_ref(|driver| driver.configured_name(".AOut")),
        Some((0, SerialSide::Output))
    );
    let (submit, publications) = replacement_driver.with_mut(|driver| {
        driver.submit_io(SerialIoRequestSpec {
            reference: output_reference,
            direction: SerialIoDirection::Write,
            mode: SerialIoMode::Synchronous,
            parameter_block: 0x310040,
            buffer: 0x310140,
            request_count: 1,
            completion_addr: 0,
            write_bytes: vec![b'y'],
        })
    });
    assert_eq!(submit, SerialIoSubmit::Completed(-28));
    assert_eq!(publications[0].io_result, -28);
    assert!(replacement_driver
        .with_mut(|driver| driver.poll_write(0))
        .is_empty());

    assert_eq!(
        replacement_driver.with_mut(|driver| driver.open_channel(0, SerialSide::Output)),
        0
    );
    assert_eq!(
        replacement_driver.with_ref(|driver| driver.driver_refnum(0, SerialSide::Output)),
        Some(out_ref)
    );
    assert_eq!(
        replacement_driver.with_mut(|driver| driver.open_channel(0, SerialSide::Input)),
        0
    );
    assert_eq!(
        replacement_driver.with_mut(|driver| driver.take_input(0, 16)),
        Ok(Vec::new())
    );
    assert_eq!(
        replacement_driver.with_mut(|driver| driver.write_output(0, b"fresh")),
        Ok(5)
    );
}

#[test]
fn serial_runner_68k_async_read_completion_callback_delivers_guest_final_state() {
    let mut runner = FixtureRunner::new(8 * 1024 * 1024, FixtureRunnerConfig::default());
    runner.dispatcher.serial_driver.with_mut(|driver| {
        driver.enable_for_test();
        assert_eq!(driver.open_channel(0, SerialSide::Output), 0);
        assert_eq!(driver.open_channel(0, SerialSide::Input), 0);
        driver.push_input(0, b"hi");
    });
    let input_ref = runner
        .dispatcher
        .serial_driver
        .with_ref(|driver| driver.driver_refnum(0, SerialSide::Input))
        .expect("configured serial input reference");

    let pb = runner.bus.alloc(64);
    let buffer = runner.bus.alloc(8);
    let callback = runner.bus.alloc(64);
    let counter = runner.bus.alloc(4);
    let observed_result = runner.bus.alloc(4);
    let observed_act = runner.bus.alloc(4);
    runner.bus.fill_bytes(pb, 64, 0);
    runner.bus.fill_bytes(buffer, 8, 0xA5);
    runner.bus.write_long(counter, 0);
    runner.bus.write_long(observed_result, 0);
    runner.bus.write_long(observed_act, 0);
    write_68k_serial_completion_probe(
        &mut runner.bus,
        callback,
        counter,
        observed_result,
        observed_act,
    );
    let foreground_pc = 0x0001_0000u32;
    for offset in 0..64u32 {
        runner.bus.write_word(foreground_pc + offset * 2, 0x4E71); // NOP
    }
    runner.m68k.cpu.write_reg(Register::PC, foreground_pc);
    runner.m68k.cpu.write_reg(Register::A7, 0x007F_FFC0);
    runner.bus.write_word(pb + 24, input_ref);

    let submit = runner.dispatcher.serial_submit_io(
        &mut runner.bus,
        SerialIoRequestSpec {
            reference: SerialRef {
                port: 0,
                side: SerialSide::Input,
            },
            direction: SerialIoDirection::Read,
            mode: SerialIoMode::Asynchronous,
            parameter_block: pb,
            buffer,
            request_count: 2,
            completion_addr: callback,
            write_bytes: Vec::new(),
        },
    );
    assert_eq!(submit, SerialIoSubmit::Queued);
    assert_eq!(runner.bus.read_word(pb + 16), 1);

    let (_steps, _running) = runner.run_steps(64, None);

    assert_eq!(runner.bus.read_word(pb + 16) as i16, 0);
    assert_eq!(runner.bus.read_long(pb + 40), 2);
    assert_eq!(runner.bus.read_bytes(buffer, 2), b"hi");
    assert_eq!(runner.bus.read_long(counter), 1);
    assert_eq!(runner.bus.read_word(observed_result) as i16, 0);
    assert_eq!(runner.bus.read_long(observed_act), 2);
    assert!(runner.dispatcher.pending_file_completions.is_empty());
    assert!(runner.active_interrupt_callback.is_none());

    let (_steps, _running) = runner.run_steps(16, None);
    assert_eq!(
        runner.bus.read_long(counter),
        1,
        "the guest completion routine must execute exactly once"
    );
}

#[test]
fn serial_runner_ppc_async_read_completion_callback_delivers_guest_final_state() {
    let mut native = load_pef_application(
        &crate::loader::ppc::tests::synthetic_pef_with_import(b"PBReadAsync"),
    )
    .unwrap();
    let region = PPC_DATA_BASE + 0x4000;
    let pb = region + 0x100;
    let buffer = region + 0x200;
    let callback = region + 0x300;
    let counter = region + 0x400;
    let observed_result = region + 0x410;
    let observed_act = region + 0x420;
    native.memory.add_region(region, vec![0; 0x600]);
    write_ppc_serial_completion_probe(
        &mut native.memory,
        callback,
        counter,
        observed_result,
        observed_act,
    );
    for (index, byte) in b"ppc".iter().copied().enumerate() {
        native
            .memory
            .write_u8(buffer + index as u32, byte)
            .unwrap();
    }
    native.memory.write_u32_be(pb + 12, callback).unwrap();
    native.memory.write_u16_be(pb + 16, 0x7FFF).unwrap();
    native.memory.write_u32_be(pb + 32, buffer).unwrap();
    native.memory.write_u32_be(pb + 36, 3).unwrap();
    native.memory.write_u32_be(pb + 40, 0x7777_7777).unwrap();

    let mut runner = FixtureRunner::new(64 * 1024 * 1024, FixtureRunnerConfig::default());
    runner.dispatcher.enable_serial_test_ports();
    runner.init_ppc_app(native);
    let input_ref = runner
        .dispatcher
        .serial_driver
        .with_ref(|driver| driver.driver_refnum(0, SerialSide::Input))
        .expect("configured serial input reference");
    runner.dispatcher.serial_driver.with_mut(|driver| {
        assert_eq!(driver.open_channel(0, SerialSide::Output), 0);
        assert_eq!(driver.open_channel(0, SerialSide::Input), 0);
        driver.push_input(0, b"ppc");
    });
    {
        let ppc = runner.native.application_mut().unwrap();
        ppc.memory.write_u16_be(pb + 24, input_ref).unwrap();
        ppc.cpu.gpr[3] = pb;
        ppc.cpu.pc = ppc.entry_pc;
        ppc.cpu.lr = ppc.halt_pc;
    }

    let (_steps, _running) = runner.run_steps(1024, None);

    let ppc = runner.native.application_mut().unwrap();
    assert_eq!(ppc.memory.read_u32_be(counter), Some(1));
    assert_eq!(ppc.memory.read_u32_be(observed_result), Some(0));
    assert_eq!(ppc.memory.read_u32_be(observed_act), Some(3));
    assert_eq!(ppc.memory.read_u16_be(pb + 16), Some(0));
    assert_eq!(ppc.memory.read_u32_be(pb + 40), Some(3));
    let bytes: Vec<u8> = (0..3)
        .map(|index| ppc.memory.read_u8(buffer + index).unwrap())
        .collect();
    assert_eq!(bytes, b"ppc");
    assert!(ppc.pending_file_completions.is_empty());
}

#[test]
fn serial_runner_cancel_and_close_deliver_abort_callbacks_once() {
    let mut runner = FixtureRunner::new(8 * 1024 * 1024, FixtureRunnerConfig::default());
    runner.dispatcher.serial_driver.with_mut(|driver| {
        driver.enable_for_test();
        assert_eq!(driver.open_channel(0, SerialSide::Output), 0);
        assert_eq!(driver.open_channel(0, SerialSide::Input), 0);
        assert_eq!(driver.open_channel(1, SerialSide::Output), 0);
    });
    let output_ref_port1 = runner
        .dispatcher
        .serial_driver
        .with_ref(|driver| driver.driver_refnum(1, SerialSide::Output))
        .expect("port B serial output reference");

    let read_pb = runner.bus.alloc(64);
    let read_buffer = runner.bus.alloc(8);
    let read_callback = runner.bus.alloc(64);
    let read_counter = runner.bus.alloc(4);
    let read_result = runner.bus.alloc(4);
    let read_act = runner.bus.alloc(4);
    let write_pb = runner.bus.alloc(64);
    let write_buffer = runner.bus.alloc(8);
    let write_callback = runner.bus.alloc(64);
    let write_counter = runner.bus.alloc(4);
    let write_result = runner.bus.alloc(4);
    let write_act = runner.bus.alloc(4);
    runner.bus.fill_bytes(read_pb, 64, 0);
    runner.bus.fill_bytes(read_buffer, 8, 0xAA);
    runner.bus.fill_bytes(write_pb, 64, 0);
    runner.bus.fill_bytes(write_buffer, 8, 0xCC);
    for slot in [
        read_counter,
        read_result,
        read_act,
        write_counter,
        write_result,
        write_act,
    ] {
        runner.bus.write_long(slot, 0);
    }
    write_68k_serial_completion_probe(
        &mut runner.bus,
        read_callback,
        read_counter,
        read_result,
        read_act,
    );
    write_68k_serial_completion_probe(
        &mut runner.bus,
        write_callback,
        write_counter,
        write_result,
        write_act,
    );
    let foreground_pc = 0x0001_0000u32;
    for offset in 0..64u32 {
        runner.bus.write_word(foreground_pc + offset * 2, 0x4E71); // NOP
    }
    runner.m68k.cpu.write_reg(Register::PC, foreground_pc);
    runner.m68k.cpu.write_reg(Register::A7, 0x007F_FFC0);

    assert_eq!(
        runner.dispatcher.serial_submit_io(
            &mut runner.bus,
            SerialIoRequestSpec {
                reference: SerialRef {
                    port: 0,
                    side: SerialSide::Input,
                },
                direction: SerialIoDirection::Read,
                mode: SerialIoMode::Asynchronous,
                parameter_block: read_pb,
                buffer: read_buffer,
                request_count: 2,
                completion_addr: read_callback,
                write_bytes: Vec::new(),
            },
        ),
        SerialIoSubmit::Queued
    );
    assert_eq!(
        runner.dispatcher.serial_submit_io(
            &mut runner.bus,
            SerialIoRequestSpec {
                reference: SerialRef {
                    port: 1,
                    side: SerialSide::Output,
                },
                direction: SerialIoDirection::Write,
                mode: SerialIoMode::Asynchronous,
                parameter_block: write_pb,
                buffer: write_buffer,
                request_count: 2,
                completion_addr: write_callback,
                write_bytes: b"no".to_vec(),
            },
        ),
        SerialIoSubmit::Queued
    );

    assert_eq!(
        runner.dispatcher.serial_cancel_control(
            &mut runner.bus,
            SerialRef {
                port: 0,
                side: SerialSide::Output,
            },
        ),
        0
    );
    assert!(runner
        .dispatcher
        .serial_close_ref(&mut runner.bus, output_ref_port1));
    assert_eq!(runner.dispatcher.pending_file_completions.len(), 2);

    for _ in 0..8 {
        let _ = runner.run_steps(128, None);
        if runner.dispatcher.pending_file_completions.is_empty()
            && runner.active_interrupt_callback.is_none()
        {
            break;
        }
    }

    assert_eq!(runner.bus.read_long(read_counter), 1);
    assert_eq!(runner.bus.read_long(write_counter), 1);
    for (pb, observed_result, observed_act) in [
        (read_pb, read_result, read_act),
        (write_pb, write_result, write_act),
    ] {
        assert_eq!(runner.bus.read_word(pb + 16) as i16, -27);
        assert_eq!(runner.bus.read_long(pb + 40), 0);
        assert_eq!(runner.bus.read_word(observed_result) as i16, -27);
        assert_eq!(runner.bus.read_long(observed_act), 0);
    }
    assert_eq!(runner.bus.read_bytes(read_buffer, 2), vec![0xAA, 0xAA]);
    assert_eq!(runner.bus.read_bytes(write_buffer, 2), vec![0xCC, 0xCC]);
    assert!(runner.dispatcher.pending_file_completions.is_empty());
    assert!(runner.active_interrupt_callback.is_none());
    assert_eq!(runner.dispatcher.serial_poll_host_input(&mut runner.bus), 0);
    assert_eq!(runner.dispatcher.serial_poll_host_output(&mut runner.bus), 0);
    let (_steps, _running) = runner.run_steps(16, None);
    assert_eq!(runner.bus.read_long(read_counter), 1);
    assert_eq!(runner.bus.read_long(write_counter), 1);
}

#[test]
#[cfg(all(unix, feature = "serial-unix"))]
fn serial_runner_pty_configured_shared_channel_drives_68k_write_and_ppc_read() {
    use std::io::{Read, Write};

    let (mut master, slave_path) = open_serial_runner_pty();
    let config = FixtureRunnerConfig {
        serial_port_a: Some(slave_path.clone()),
        ..FixtureRunnerConfig::default()
    };
    let mut runner = FixtureRunner::new(64 * 1024 * 1024, config);
    let mut native = load_pef_application(
        &crate::loader::ppc::tests::synthetic_pef_with_import(b"PBReadAsync"),
    )
    .unwrap();
    native.imports[0].symbol_name = "PBReadSync".to_string();
    let region = PPC_DATA_BASE + 0x5000;
    let ppc_pb = region + 0x100;
    let ppc_buffer = region + 0x200;
    native.memory.add_region(region, vec![0; 0x400]);
    native.memory.write_u16_be(ppc_pb + 16, 0x7FFF).unwrap();
    native.memory.write_u32_be(ppc_pb + 32, ppc_buffer).unwrap();
    native.memory.write_u32_be(ppc_pb + 36, 4).unwrap();
    native.memory.write_u32_be(ppc_pb + 40, 0x7777_7777).unwrap();
    runner.init_ppc_app(native);

    {
        let ppc = runner.native.application().unwrap();
        assert!(runner
            .dispatcher
            .serial_driver
            .ptr_eq(&ppc.process_file_system.serial_driver));
        for serial in [
            &runner.dispatcher.serial_driver,
            &ppc.process_file_system.serial_driver,
        ] {
            assert_eq!(
                serial.with_ref(|driver| driver.configured_name(".AOut")),
                Some((0, SerialSide::Output))
            );
            assert_eq!(
                serial.with_ref(|driver| driver.configured_name(".AIn")),
                Some((0, SerialSide::Input))
            );
            assert_eq!(
                serial.with_ref(|driver| driver.configured_name(".BOut")),
                None
            );
        }
    }
    assert_eq!(
        runner
            .dispatcher
            .serial_driver
            .with_mut(|driver| driver.open_channel(0, SerialSide::Output)),
        0,
        "configured PTY path must open on the shared channel"
    );
    assert_eq!(
        runner
            .dispatcher
            .serial_driver
            .with_mut(|driver| driver.open_channel(0, SerialSide::Input)),
        0
    );
    let input_ref = runner
        .dispatcher
        .serial_driver
        .with_ref(|driver| driver.driver_refnum(0, SerialSide::Input))
        .expect("configured serial input reference");

    let pb_68k = 0x0030_0000u32;
    let buffer_68k = 0x0030_0100u32;
    runner.bus.fill_bytes(pb_68k, 64, 0);
    runner.bus.write_bytes(buffer_68k, b"68k!");
    assert_eq!(
        runner.dispatcher.serial_submit_io(
            &mut runner.bus,
            SerialIoRequestSpec {
                reference: SerialRef {
                    port: 0,
                    side: SerialSide::Output,
                },
                direction: SerialIoDirection::Write,
                mode: SerialIoMode::Synchronous,
                parameter_block: pb_68k,
                buffer: buffer_68k,
                request_count: 4,
                completion_addr: 0,
                write_bytes: b"68k!".to_vec(),
            },
        ),
        SerialIoSubmit::Completed(0)
    );
    assert_eq!(runner.bus.read_word(pb_68k + 16), 0);
    assert_eq!(runner.bus.read_long(pb_68k + 40), 4);
    let mut received = [0u8; 4];
    master.read_exact(&mut received).unwrap();
    assert_eq!(&received, b"68k!");

    master.write_all(b"PPC!").unwrap();
    crate::trap::serial::wait_for_pty_input(&slave_path);
    {
        let ppc = runner.native.application_mut().unwrap();
        ppc.memory.write_u16_be(ppc_pb + 24, input_ref).unwrap();
        ppc.cpu.gpr[3] = ppc_pb;
        ppc.cpu.pc = ppc.entry_pc;
        ppc.cpu.lr = ppc.halt_pc;
    }
    let (steps, running) = runner.run_steps(128, None);
    assert!(steps > 0);
    assert!(!running, "synchronous PPC PBReadSync returns to halt");

    let ppc = runner.native.application_mut().unwrap();
    assert_eq!(ppc.memory.read_u16_be(ppc_pb + 16), Some(0));
    assert_eq!(ppc.memory.read_u32_be(ppc_pb + 40), Some(4));
    let bytes: Vec<u8> = (0..4)
        .map(|index| ppc.memory.read_u8(ppc_buffer + index).unwrap())
        .collect();
    assert_eq!(bytes, b"PPC!");
}
