use super::*;

fn set_ppc_import_symbol(loaded: &mut PpcLoadedApp, symbol: &str) {
    loaded.imports[0].symbol_name = symbol.to_string();
}

fn open_ppc_serial_pair(loaded: &mut PpcLoadedApp, region: u32) -> (u16, u16) {
    let out_name = region;
    let out_ref = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, out_name, b".AOut");
    loaded.cpu.gpr[3] = out_name;
    loaded.cpu.gpr[4] = out_ref;
    run_test_import(loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let out_refnum = loaded.memory.read_u16_be(out_ref).unwrap();

    let in_name = region + 0x80;
    let in_ref = region + 0xc0;
    write_ppc_pstring(&mut loaded.memory, in_name, b".AIn");
    loaded.cpu.gpr[3] = in_name;
    loaded.cpu.gpr[4] = in_ref;
    run_test_import(loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let in_refnum = loaded.memory.read_u16_be(in_ref).unwrap();
    (out_refnum, in_refnum)
}

fn open_ppc_serial_driver(
    loaded: &mut PpcLoadedApp,
    name_addr: u32,
    ref_addr: u32,
    name: &[u8],
) -> u16 {
    write_ppc_pstring(&mut loaded.memory, name_addr, name);
    loaded.memory.write_u16_be(ref_addr, 0x7fff).unwrap();
    loaded.cpu.gpr[3] = name_addr;
    loaded.cpu.gpr[4] = ref_addr;
    run_test_import(loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    loaded.memory.read_u16_be(ref_addr).unwrap()
}

fn run_ppc_serial_pb_write(
    loaded: &mut PpcLoadedApp,
    symbol: &str,
    pb: u32,
    buffer: u32,
    refnum: u16,
    bytes: &[u8],
) {
    set_ppc_import_symbol(loaded, symbol);
    for (index, byte) in bytes.iter().enumerate() {
        loaded
            .memory
            .write_u8(buffer + index as u32, *byte)
            .unwrap();
    }
    loaded.memory.write_u32_be(pb + 12, 0).unwrap();
    loaded.memory.write_u16_be(pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(pb + 24, refnum).unwrap();
    loaded.memory.write_u32_be(pb + 32, buffer).unwrap();
    loaded.memory.write_u32_be(pb + 36, bytes.len() as u32).unwrap();
    loaded.memory.write_u32_be(pb + 40, 0x7777_7777).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(loaded, PpcImportDispatcherTarget::PBWrite);
}

fn run_ppc_serial_pb_read(
    loaded: &mut PpcLoadedApp,
    symbol: &str,
    pb: u32,
    buffer: u32,
    refnum: u16,
    count: u32,
) {
    set_ppc_import_symbol(loaded, symbol);
    loaded.memory.write_u32_be(pb + 12, 0).unwrap();
    loaded.memory.write_u16_be(pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(pb + 24, refnum).unwrap();
    loaded.memory.write_u32_be(pb + 32, buffer).unwrap();
    loaded.memory.write_u32_be(pb + 36, count).unwrap();
    loaded.memory.write_u32_be(pb + 40, 0x7777_7777).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(loaded, PpcImportDispatcherTarget::PBRead);
}

#[test]
fn auto_sleep_control_tracks_nested_disables() {
    assert_eq!(
        dispatcher_target_for_import("CarbonLib", "AutoSleepControl"),
        PpcImportDispatcherTarget::AutoSleepControl
    );
    assert_eq!(
        dispatcher_target_for_import("CarbonLib", "IsAutoSlpControlDisabled"),
        PpcImportDispatcherTarget::IsAutoSlpControlDisabled
    );

    let pef = synthetic_pef_with_library_import(b"CarbonLib", b"AutoSleepControl");
    let mut loaded = load_pef_application(&pef).unwrap();
    loaded.cpu.gpr[3] = 0;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::AutoSleepControl);
    assert_eq!(loaded.toolbox_startup.auto_sleep_disable_level, 1);
    loaded.cpu.gpr[3] = 0;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::AutoSleepControl);
    assert_eq!(loaded.toolbox_startup.auto_sleep_disable_level, 2);
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::IsAutoSlpControlDisabled,
    );
    assert_eq!(loaded.cpu.gpr[3], 1);

    loaded.cpu.gpr[3] = 1;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::AutoSleepControl);
    assert_eq!(loaded.toolbox_startup.auto_sleep_disable_level, 1);
    loaded.cpu.gpr[3] = 1;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::AutoSleepControl);
    assert_eq!(loaded.toolbox_startup.auto_sleep_disable_level, 0);
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::IsAutoSlpControlDisabled,
    );
    assert_eq!(loaded.cpu.gpr[3], 0);

    loaded.cpu.gpr[3] = 1;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::AutoSleepControl);
    assert_eq!(loaded.toolbox_startup.auto_sleep_disable_level, 0);
}

#[test]
fn get_dctl_entry_exposes_only_the_main_device() {
    let pef = synthetic_pef_with_import(b"GetDCtlEntry");
    let mut loaded = load_pef_application(&pef).unwrap();

    loaded.cpu.gpr[3] = 0;
    let probe = loaded.run_with_hle_imports(64);
    assert_eq!(probe.handled_import_count, 1);
    assert_eq!(probe.unsupported_import_index, None);
    assert_eq!(loaded.cpu.gpr[3], PPC_MAIN_DCE_HANDLE);

    loaded.cpu.pc = loaded.entry_pc;
    loaded.cpu.lr = PPC_HALT_PC;
    loaded.cpu.gpr[3] = 1;
    let probe = loaded.run_with_hle_imports(64);
    assert_eq!(probe.handled_import_count, 1);
    assert_eq!(probe.unsupported_import_index, None);
    assert_eq!(loaded.cpu.gpr[3], 0);
}

#[test]
fn open_driver_reports_open_err_and_clears_the_output_refnum() {
    let pef = synthetic_pef_with_import(b"OpenDriver");
    let mut loaded = load_pef_application(&pef).unwrap();
    let name = PPC_DATA_BASE + 0x1000;
    let refnum = PPC_DATA_BASE + 0x1040;
    loaded.memory.add_region(name, vec![0; 0x42]);
    loaded.memory.write_u16_be(refnum, 0x7fff).unwrap();
    write_ppc_pstring(&mut loaded.memory, name, b".AIn");
    loaded.cpu.gpr[3] = name;
    loaded.cpu.gpr[4] = refnum;

    let probe = loaded.run_with_hle_imports(64);

    assert_eq!(probe.handled_import_count, 1);
    assert_eq!(probe.unsupported_import_index, None);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_OPEN_ERR));
    assert_eq!(loaded.memory.read_u16_be(refnum), Some(0));
}

#[test]
fn open_driver_uses_configured_serial_channel() {
    let pef = synthetic_pef_with_import(b"OpenDriver");
    let mut loaded = load_pef_application(&pef).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let name = PPC_DATA_BASE + 0x1000;
    let refnum = PPC_DATA_BASE + 0x1040;
    loaded.memory.add_region(name, vec![0; 0x42]);
    loaded.memory.write_u16_be(refnum, 0x7fff).unwrap();
    write_ppc_pstring(&mut loaded.memory, name, b".AOut");
    loaded.cpu.gpr[3] = name;
    loaded.cpu.gpr[4] = refnum;

    let probe = loaded.run_with_hle_imports(64);

    assert_eq!(probe.handled_import_count, 1);
    assert_eq!(probe.unsupported_import_index, None);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let opened = loaded.memory.read_u16_be(refnum).unwrap() as i16;
    assert!(opened < 0);
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.ref_info(opened as u16).map(|r| (r.port, r.side))),
        Some((0, crate::trap::serial::SerialSide::Output))
    );
}

#[test]
fn pbclose_closes_serial_refnum() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"OpenDriver")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x5800;
    loaded.memory.add_region(region, vec![0; 0x200]);
    let name = region;
    let refnum_out = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, name, b".AOut");
    loaded.cpu.gpr[3] = name;
    loaded.cpu.gpr[4] = refnum_out;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let refnum = loaded.memory.read_u16_be(refnum_out).unwrap();

    let input_name = region + 0x80;
    let input_ref_out = region + 0xc0;
    write_ppc_pstring(&mut loaded.memory, input_name, b".AIn");
    loaded.cpu.gpr[3] = input_name;
    loaded.cpu.gpr[4] = input_ref_out;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let input_ref = loaded.memory.read_u16_be(input_ref_out).unwrap();

    let pending_pb = region + 0x100;
    set_ppc_import_symbol(&mut loaded, "PBReadAsync");
    loaded
        .memory
        .write_u32_be(pending_pb + 12, region + 0x1c0)
        .unwrap();
    loaded
        .memory
        .write_u16_be(pending_pb + 24, input_ref)
        .unwrap();
    loaded
        .memory
        .write_u32_be(pending_pb + 32, region + 0x180)
        .unwrap();
    loaded.memory.write_u32_be(pending_pb + 36, 4).unwrap();
    loaded.cpu.gpr[3] = pending_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.memory.read_u16_be(pending_pb + 16), Some(1));

    let pb = region + 0x140;
    loaded.memory.write_u16_be(pb + 24, refnum).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBClose);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(PPC_NO_ERR as u16));
    assert_eq!(
        loaded.memory.read_u16_be(pending_pb + 16),
        Some((-27i16) as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(pending_pb + 40), Some(0));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pending_pb, region + 0x1c0))
    );
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn serial_ppc_repeated_open_close_reopen_and_closed_side_errors() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"OpenDriver")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x7000;
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (output_ref, input_ref) = open_ppc_serial_pair(&mut loaded, region);
    assert_ne!(output_ref, input_ref);
    assert!((output_ref as i16) < 0);
    assert!((input_ref as i16) < 0);

    assert_eq!(
        open_ppc_serial_driver(&mut loaded, region + 0x200, region + 0x240, b".AOut"),
        output_ref
    );
    assert_eq!(
        open_ppc_serial_driver(&mut loaded, region + 0x280, region + 0x2c0, b".AIn"),
        input_ref
    );

    let write_pb = region + 0x300;
    let write_buffer = region + 0x380;
    run_ppc_serial_pb_write(
        &mut loaded,
        "PBWrite",
        write_pb,
        write_buffer,
        output_ref,
        b"keep",
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some(PPC_NO_ERR as u16));
    assert_eq!(loaded.memory.read_u32_be(write_pb + 40), Some(4));
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        b"keep"
    );
    assert_eq!(
        open_ppc_serial_driver(&mut loaded, region + 0x200, region + 0x240, b".AOut"),
        output_ref
    );
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        b"keep"
    );

    loaded.cpu.gpr[3] = input_ref as u32;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::CloseDriver),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    loaded.cpu.gpr[3] = input_ref as u32;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::CloseDriver),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));

    let read_pb = region + 0x400;
    let read_buffer = region + 0x480;
    run_ppc_serial_pb_read(&mut loaded, "PBRead", read_pb, read_buffer, input_ref, 1);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(-28));
    assert_eq!(loaded.memory.read_u16_be(read_pb + 16), Some((-28i16) as u16));
    assert_eq!(loaded.memory.read_u32_be(read_pb + 40), Some(0));

    let status_pb = region + 0x500;
    loaded.memory.write_u16_be(status_pb + 24, input_ref).unwrap();
    loaded.memory.write_u16_be(status_pb + 26, 9).unwrap();
    loaded.cpu.gpr[3] = status_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBStatus);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(-28));
    assert_eq!(loaded.memory.read_u16_be(status_pb + 16), Some((-28i16) as u16));

    let control_pb = region + 0x540;
    loaded.memory.write_u16_be(control_pb + 24, input_ref).unwrap();
    loaded.memory.write_u16_be(control_pb + 26, 9).unwrap();
    loaded.cpu.gpr[3] = control_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBControl);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(-28));
    assert_eq!(loaded.memory.read_u16_be(control_pb + 16), Some((-28i16) as u16));

    run_ppc_serial_pb_write(
        &mut loaded,
        "PBWrite",
        write_pb,
        write_buffer,
        output_ref,
        b"more",
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        b"keepmore"
    );

    let close_pb = region + 0x600;
    loaded.memory.write_u16_be(close_pb + 24, output_ref).unwrap();
    loaded.cpu.gpr[3] = close_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBClose);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(close_pb + 16), Some(PPC_NO_ERR as u16));
    loaded.memory.write_u16_be(close_pb + 24, output_ref).unwrap();
    loaded.cpu.gpr[3] = close_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBClose);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(close_pb + 16), Some(PPC_NO_ERR as u16));

    run_ppc_serial_pb_write(
        &mut loaded,
        "PBWrite",
        write_pb,
        write_buffer,
        output_ref,
        b"x",
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(-28));
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some((-28i16) as u16));

    assert_eq!(
        open_ppc_serial_driver(&mut loaded, region + 0x200, region + 0x240, b".AOut"),
        output_ref
    );
    assert_eq!(
        open_ppc_serial_driver(&mut loaded, region + 0x280, region + 0x2c0, b".AIn"),
        input_ref
    );
    run_ppc_serial_pb_write(
        &mut loaded,
        "PBWrite",
        write_pb,
        write_buffer,
        output_ref,
        b"new",
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        b"new"
    );
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.push_input(0, b"z"));
    run_ppc_serial_pb_read(&mut loaded, "PBRead", read_pb, read_buffer, input_ref, 1);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u8(read_buffer), Some(b'z'));
}

#[test]
fn serial_ppc_input_close_aborts_input_read_once_and_preserves_output() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x7800;
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (output_ref, input_ref) = open_ppc_serial_pair(&mut loaded, region);

    let read_pb = region + 0x200;
    let read_buffer = region + 0x280;
    let read_completion = region + 0x300;
    set_ppc_import_symbol(&mut loaded, "PBReadAsync");
    loaded
        .memory
        .write_u32_be(read_pb + 12, read_completion)
        .unwrap();
    loaded.memory.write_u16_be(read_pb + 24, input_ref).unwrap();
    loaded
        .memory
        .write_u32_be(read_pb + 32, read_buffer)
        .unwrap();
    loaded.memory.write_u32_be(read_pb + 36, 2).unwrap();
    loaded.cpu.gpr[3] = read_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);

    let write_pb = region + 0x340;
    let write_buffer = region + 0x3c0;
    let write_completion = region + 0x400;
    loaded.memory.write_u8(write_buffer, b'x').unwrap();
    set_ppc_import_symbol(&mut loaded, "PBWriteAsync");
    loaded
        .memory
        .write_u32_be(write_pb + 12, write_completion)
        .unwrap();
    loaded
        .memory
        .write_u16_be(write_pb + 24, output_ref)
        .unwrap();
    loaded
        .memory
        .write_u32_be(write_pb + 32, write_buffer)
        .unwrap();
    loaded.memory.write_u32_be(write_pb + 36, 1).unwrap();
    loaded.cpu.gpr[3] = write_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBWrite);
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some(1));

    loaded.cpu.gpr[3] = input_ref as u32;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::CloseDriver),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(read_pb + 16), Some((-27i16) as u16));
    assert_eq!(loaded.memory.read_u32_be(read_pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some(1));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((read_pb, read_completion))
    );
    assert!(loaded.pending_file_completions.is_empty());

    assert_eq!(loaded.serial_poll_host_output(), 1);
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some(PPC_NO_ERR as u16));
    assert_eq!(loaded.memory.read_u32_be(write_pb + 40), Some(1));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((write_pb, write_completion))
    );
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        b"x"
    );

    run_ppc_serial_pb_read(&mut loaded, "PBRead", read_pb, read_buffer, input_ref, 1);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(-28));
    assert_eq!(loaded.memory.read_u16_be(read_pb + 16), Some((-28i16) as u16));

    loaded.cpu.gpr[3] = input_ref as u32;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::CloseDriver),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert!(loaded.pending_file_completions.is_empty());

    assert_eq!(
        open_ppc_serial_driver(&mut loaded, region + 0x500, region + 0x540, b".AIn"),
        input_ref
    );
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.push_input(0, b"z"));
    run_ppc_serial_pb_read(&mut loaded, "PBRead", read_pb, read_buffer, input_ref, 1);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u8(read_buffer), Some(b'z'));
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        b"x"
    );
}

#[test]
fn serial_ppc_output_close_aborts_pending_read_and_write_once() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x8000;
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (output_ref, input_ref) = open_ppc_serial_pair(&mut loaded, region);

    let read_pb = region + 0x200;
    let read_completion = region + 0x300;
    set_ppc_import_symbol(&mut loaded, "PBReadAsync");
    loaded
        .memory
        .write_u32_be(read_pb + 12, read_completion)
        .unwrap();
    loaded.memory.write_u16_be(read_pb + 24, input_ref).unwrap();
    loaded
        .memory
        .write_u32_be(read_pb + 32, region + 0x280)
        .unwrap();
    loaded.memory.write_u32_be(read_pb + 36, 2).unwrap();
    loaded.cpu.gpr[3] = read_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);

    let write_pb = region + 0x340;
    let write_completion = region + 0x400;
    loaded.memory.write_u8(region + 0x3c0, b'x').unwrap();
    set_ppc_import_symbol(&mut loaded, "PBWriteAsync");
    loaded
        .memory
        .write_u32_be(write_pb + 12, write_completion)
        .unwrap();
    loaded
        .memory
        .write_u16_be(write_pb + 24, output_ref)
        .unwrap();
    loaded
        .memory
        .write_u32_be(write_pb + 32, region + 0x3c0)
        .unwrap();
    loaded.memory.write_u32_be(write_pb + 36, 1).unwrap();
    loaded.cpu.gpr[3] = write_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBWrite);

    let close_pb = region + 0x500;
    loaded.memory.write_u16_be(close_pb + 24, output_ref).unwrap();
    loaded.cpu.gpr[3] = close_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBClose);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    for pb in [read_pb, write_pb] {
        assert_eq!(loaded.memory.read_u16_be(pb + 16), Some((-27i16) as u16));
        assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
    }
    let mut completions = Vec::new();
    while let Some(completion) = loaded.pending_file_completions.pop_front() {
        completions.push(completion);
    }
    completions.sort_by_key(|(pb, _)| *pb);
    assert_eq!(
        completions,
        vec![
            (read_pb, read_completion),
            (write_pb, write_completion),
        ]
    );

    loaded.memory.write_u16_be(close_pb + 24, output_ref).unwrap();
    loaded.cpu.gpr[3] = close_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBClose);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert!(loaded.pending_file_completions.is_empty());
    assert_eq!(loaded.serial_poll_host_input(), 0);
    assert_eq!(loaded.serial_poll_host_output(), 0);
    assert!(loaded.pending_file_completions.is_empty());
    assert_eq!(loaded.memory.read_u16_be(read_pb + 16), Some((-27i16) as u16));
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some((-27i16) as u16));
}

#[test]
fn close_driver_releases_serial_refnum() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"OpenDriver")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x1800;
    loaded.memory.add_region(region, vec![0; 0x400]);
    let output_name = region;
    let output_ref_out = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, output_name, b".AOut");
    loaded.cpu.gpr[3] = output_name;
    loaded.cpu.gpr[4] = output_ref_out;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let output_ref = loaded.memory.read_u16_be(output_ref_out).unwrap();

    let input_name = region + 0x80;
    let input_ref_out = region + 0xc0;
    write_ppc_pstring(&mut loaded.memory, input_name, b".AIn");
    loaded.cpu.gpr[3] = input_name;
    loaded.cpu.gpr[4] = input_ref_out;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let input_ref = loaded.memory.read_u16_be(input_ref_out).unwrap();

    let pending_pb = region + 0x200;
    set_ppc_import_symbol(&mut loaded, "PBReadAsync");
    loaded
        .memory
        .write_u32_be(pending_pb + 12, region + 0x380)
        .unwrap();
    loaded
        .memory
        .write_u16_be(pending_pb + 24, input_ref)
        .unwrap();
    loaded
        .memory
        .write_u32_be(pending_pb + 32, region + 0x300)
        .unwrap();
    loaded.memory.write_u32_be(pending_pb + 36, 4).unwrap();
    loaded.cpu.gpr[3] = pending_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.memory.read_u16_be(pending_pb + 16), Some(1));

    loaded.cpu.gpr[3] = output_ref as u32;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::CloseDriver),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(
        loaded.memory.read_u16_be(pending_pb + 16),
        Some((-27i16) as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(pending_pb + 40), Some(0));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pending_pb, region + 0x380))
    );
    assert!(loaded.pending_file_completions.is_empty());

    loaded.cpu.gpr[3] = output_ref as u32;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::CloseDriver),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
}

#[test]
fn pbcontrol_and_pbstatus_use_configured_serial_channel() {
    let pef = synthetic_pef_with_import(b"OpenDriver");
    let mut loaded = load_pef_application(&pef).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x2000;
    loaded.memory.add_region(region, vec![0; 0x400]);

    let out_name = region;
    let out_ref = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, out_name, b".AOut");
    loaded.cpu.gpr[3] = out_name;
    loaded.cpu.gpr[4] = out_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let out_refnum = loaded.memory.read_u16_be(out_ref).unwrap();

    let in_name = region + 0x100;
    let in_ref = region + 0x140;
    write_ppc_pstring(&mut loaded.memory, in_name, b".AIn");
    loaded.cpu.gpr[3] = in_name;
    loaded.cpu.gpr[4] = in_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let in_refnum = loaded.memory.read_u16_be(in_ref).unwrap();

    let pb = region + 0x200;
    loaded.memory.write_u16_be(pb + 24, out_refnum).unwrap();
    loaded.memory.write_u16_be(pb + 26, 8).unwrap();
    loaded.memory.write_u16_be(pb + 28, 0xCC0A).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBControl);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(0));

    loaded.memory.write_u16_be(pb + 24, in_refnum).unwrap();
    loaded.memory.write_u16_be(pb + 26, 9).unwrap();
    loaded.memory.write_u16_be(pb + 28, 0xAAAA).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBStatus);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(0));
    assert_eq!(loaded.memory.read_u8(pb + 28), Some(9));
}

#[test]
fn serial_status_and_pbstatus_preserve_guest_memory_guards() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"OpenDriver")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x3000;
    loaded.memory.add_region(region, vec![0; 0x400]);

    let name = region;
    let refnum_out = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, name, b".AOut");
    loaded.cpu.gpr[3] = name;
    loaded.cpu.gpr[4] = refnum_out;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let refnum = loaded.memory.read_u16_be(refnum_out).unwrap();

    let read_pb = region + 0x80;
    set_ppc_import_symbol(&mut loaded, "PBReadAsync");
    loaded.memory.write_u32_be(read_pb + 12, region + 0x300).unwrap();
    loaded.memory.write_u16_be(read_pb + 24, refnum).unwrap();
    loaded.memory.write_u32_be(read_pb + 32, region + 0x280).unwrap();
    loaded.memory.write_u32_be(read_pb + 36, 1).unwrap();
    loaded.cpu.gpr[3] = read_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.memory.read_u16_be(read_pb + 16), Some(1));

    let pb = region + 0x100;
    loaded.memory.write_u16_be(pb + 24, refnum).unwrap();
    loaded.memory.write_u16_be(pb + 26, 8).unwrap();
    for offset in 0..12 {
        loaded.memory.write_u8(pb + 28 + offset, 0xAA).unwrap();
    }
    for offset in 0..24 {
        loaded.memory.write_u8(pb + 40 + offset, 0xCC).unwrap();
    }
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBStatus);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(PPC_NO_ERR as u16));
    for offset in 0..8 {
        assert_eq!(
            loaded.memory.read_u8(pb + 28 + offset),
            Some(if offset == 2 { 1 } else { 0 })
        );
    }
    for offset in 8..12 {
        assert_eq!(loaded.memory.read_u8(pb + 28 + offset), Some(0xAA));
    }
    for offset in 0..24 {
        assert_eq!(loaded.memory.read_u8(pb + 40 + offset), Some(0xCC));
    }

    let status = region + 0x180;
    for offset in 0..16 {
        loaded.memory.write_u8(status + offset, 0xAA).unwrap();
    }
    loaded.cpu.gpr[3] = refnum as u32;
    loaded.cpu.gpr[4] = status;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::SerStatus),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    for offset in 0..6 {
        assert_eq!(
            loaded.memory.read_u8(status + offset),
            Some(if offset == 2 { 1 } else { 0 })
        );
    }
    for offset in 6..16 {
        assert_eq!(loaded.memory.read_u8(status + offset), Some(0xAA));
    }
}

#[test]
fn pbread_and_pbwrite_use_configured_serial_channel() {
    let pef = synthetic_pef_with_import(b"OpenDriver");
    let mut loaded = load_pef_application(&pef).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x3000;
    loaded.memory.add_region(region, vec![0; 0x600]);

    let out_name = region;
    let out_ref = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, out_name, b".AOut");
    loaded.cpu.gpr[3] = out_name;
    loaded.cpu.gpr[4] = out_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let out_refnum = loaded.memory.read_u16_be(out_ref).unwrap();

    let in_name = region + 0x100;
    let in_ref = region + 0x140;
    write_ppc_pstring(&mut loaded.memory, in_name, b".AIn");
    loaded.cpu.gpr[3] = in_name;
    loaded.cpu.gpr[4] = in_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let in_refnum = loaded.memory.read_u16_be(in_ref).unwrap();

    let pb = region + 0x200;
    let write_buf = region + 0x300;
    for (index, byte) in b"hello".iter().enumerate() {
        loaded
            .memory
            .write_u8(write_buf + index as u32, *byte)
            .unwrap();
    }
    loaded.memory.write_u16_be(pb + 24, out_refnum).unwrap();
    loaded.memory.write_u32_be(pb + 32, write_buf).unwrap();
    loaded.memory.write_u32_be(pb + 36, 5).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBWrite);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(0));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(5));
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        b"hello"
    );

    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.push_input(0, b"world"));
    let read_buf = region + 0x380;
    loaded.memory.write_u16_be(pb + 24, in_refnum).unwrap();
    loaded.memory.write_u32_be(pb + 32, read_buf).unwrap();
    loaded.memory.write_u32_be(pb + 36, 5).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(0));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(5));
    for (index, expected) in b"world".iter().enumerate() {
        assert_eq!(
            loaded.memory.read_u8(read_buf + index as u32),
            Some(*expected)
        );
    }

    loaded.memory.write_u32_be(pb + 36, 1).unwrap();
    loaded.memory.write_u32_be(pb + 12, region + 0x3c0).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.push_input(0, b"z"));
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(PPC_NO_ERR as u16));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(1));
    assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(0));
    assert_eq!(loaded.memory.read_u8(read_buf), Some(b'z'));
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn serial_ppc_async_pbwrite_completes_and_queues_callback() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBWriteAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x4a00;
    loaded.memory.add_region(region, vec![0; 0x400]);

    let out_name = region;
    let out_ref = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, out_name, b".AOut");
    loaded.cpu.gpr[3] = out_name;
    loaded.cpu.gpr[4] = out_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let refnum = loaded.memory.read_u16_be(out_ref).unwrap();

    let pb = region + 0x100;
    let write_buf = region + 0x200;
    let completion_addr = region + 0x300;
    for (index, byte) in b"hello".iter().enumerate() {
        loaded
            .memory
            .write_u8(write_buf + index as u32, *byte)
            .unwrap();
    }
    loaded.memory.write_u32_be(pb + 12, completion_addr).unwrap();
    loaded.memory.write_u16_be(pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(pb + 24, refnum).unwrap();
    loaded.memory.write_u32_be(pb + 32, write_buf).unwrap();
    loaded.memory.write_u32_be(pb + 36, 5).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBWrite);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
    assert!(loaded.pending_file_completions.is_empty());
    assert_eq!(loaded.serial_poll_host_output(), 1);
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(PPC_NO_ERR as u16));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(5));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, completion_addr))
    );
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn killio_aborts_pending_ppc_serial_io() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBWriteAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x5000;
    loaded.memory.add_region(region, vec![0; 0x400]);

    let out_name = region;
    let out_ref = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, out_name, b".AOut");
    loaded.cpu.gpr[3] = out_name;
    loaded.cpu.gpr[4] = out_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let out_refnum = loaded.memory.read_u16_be(out_ref).unwrap();

    let in_name = region + 0x80;
    let in_ref = region + 0xc0;
    write_ppc_pstring(&mut loaded.memory, in_name, b".AIn");
    loaded.cpu.gpr[3] = in_name;
    loaded.cpu.gpr[4] = in_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let in_refnum = loaded.memory.read_u16_be(in_ref).unwrap();

    let pb = region + 0x100;
    let second_pb = region + 0x140;
    loaded.memory.write_u32_be(pb + 12, region + 0x300).unwrap();
    loaded.memory.write_u16_be(pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(pb + 24, in_refnum).unwrap();
    loaded.memory.write_u32_be(pb + 32, region + 0x200).unwrap();
    set_ppc_import_symbol(&mut loaded, "PBReadAsync");
    loaded.memory.write_u32_be(pb + 36, 2).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));

    loaded.memory.write_u32_be(second_pb + 12, region + 0x340).unwrap();
    loaded.memory.write_u16_be(second_pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(second_pb + 24, in_refnum).unwrap();
    loaded.memory.write_u32_be(second_pb + 32, region + 0x240).unwrap();
    loaded.memory.write_u32_be(second_pb + 36, 2).unwrap();
    loaded.cpu.gpr[3] = second_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(second_pb + 16), Some(1));

    let write_pb = region + 0x180;
    let write_buffer = region + 0x280;
    let write_completion = region + 0x380;
    loaded.memory.write_u8(write_buffer, b'x').unwrap();
    loaded.memory.write_u8(write_buffer + 1, b'y').unwrap();
    loaded
        .memory
        .write_u32_be(write_pb + 12, write_completion)
        .unwrap();
    loaded.memory.write_u16_be(write_pb + 16, 0x7fff).unwrap();
    loaded
        .memory
        .write_u16_be(write_pb + 24, out_refnum)
        .unwrap();
    loaded
        .memory
        .write_u32_be(write_pb + 32, write_buffer)
        .unwrap();
    set_ppc_import_symbol(&mut loaded, "PBWriteAsync");
    loaded.memory.write_u32_be(write_pb + 36, 2).unwrap();
    loaded.cpu.gpr[3] = write_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBWrite);
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(write_pb + 40), Some(0));

    loaded.cpu.gpr[3] = out_refnum as u32;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::KillIO),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some((-27i16) as u16));
    assert_eq!(loaded.memory.read_u16_be(second_pb + 16), Some((-27i16) as u16));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u32_be(second_pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some((-27i16) as u16));
    assert_eq!(loaded.memory.read_u32_be(write_pb + 40), Some(0));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, region + 0x300))
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((second_pb, region + 0x340))
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((write_pb, write_completion))
    );
    assert!(loaded.pending_file_completions.is_empty());

    loaded.memory.write_u16_be(pb + 24, in_refnum).unwrap();
    loaded.memory.write_u16_be(pb + 26, 8).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBStatus);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u8(pb + 30), Some(0), "rdPend clears");
    assert_eq!(loaded.memory.read_u8(pb + 31), Some(0), "wrPend clears");
}

#[test]
fn async_pbread_waits_for_serial_input() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x4800;
    loaded.memory.add_region(region, vec![0; 0x400]);

    let out_name = region;
    let out_ref = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, out_name, b".AOut");
    loaded.cpu.gpr[3] = out_name;
    loaded.cpu.gpr[4] = out_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));

    let in_name = region + 0x80;
    let in_ref = region + 0xc0;
    write_ppc_pstring(&mut loaded.memory, in_name, b".AIn");
    loaded.cpu.gpr[3] = in_name;
    loaded.cpu.gpr[4] = in_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let refnum = loaded.memory.read_u16_be(in_ref).unwrap();

    let pb = region + 0x100;
    let second_pb = region + 0x140;
    loaded.memory.write_u32_be(pb + 12, region + 0x300).unwrap();
    loaded.memory.write_u16_be(pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(pb + 24, refnum).unwrap();
    loaded.memory.write_u32_be(pb + 32, region + 0x200).unwrap();
    loaded.memory.write_u32_be(pb + 36, 2).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));
    assert!(
        loaded.pending_file_completions.is_empty(),
        "a pending serial read must not queue an immediate completion callback"
    );

    loaded.memory.write_u32_be(second_pb + 12, region + 0x340).unwrap();
    loaded.memory.write_u16_be(second_pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(second_pb + 24, refnum).unwrap();
    loaded.memory.write_u32_be(second_pb + 32, region + 0x240).unwrap();
    loaded.memory.write_u32_be(second_pb + 36, 2).unwrap();
    loaded.cpu.gpr[3] = second_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(second_pb + 16), Some(1));
    assert!(loaded.pending_file_completions.is_empty());

    let status_pb = region + 0x380;
    loaded.memory.write_u16_be(status_pb + 24, refnum).unwrap();
    loaded.memory.write_u16_be(status_pb + 26, 8).unwrap();
    loaded.cpu.gpr[3] = status_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBStatus);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(
        loaded.memory.read_u8(status_pb + 30),
        Some(1),
        "rdPend is set"
    );
    assert_eq!(loaded.serial_receive_input(0, b"abcd"), 4);
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(PPC_NO_ERR as u16));
    assert_eq!(loaded.memory.read_u16_be(second_pb + 16), Some(PPC_NO_ERR as u16));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(2));
    assert_eq!(loaded.memory.read_u32_be(second_pb + 40), Some(2));
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, region + 0x200, 2),
        Some(b"ab".to_vec())
    );
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, region + 0x240, 2),
        Some(b"cd".to_vec())
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, region + 0x300))
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((second_pb, region + 0x340))
    );
    assert!(loaded.pending_file_completions.is_empty());

    assert_eq!(loaded.serial_receive_input(0, b"extra"), 0);
    assert!(loaded.pending_file_completions.is_empty());
    loaded.memory.write_u16_be(status_pb + 24, refnum).unwrap();
    loaded.memory.write_u16_be(status_pb + 26, 8).unwrap();
    loaded.cpu.gpr[3] = status_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBStatus);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(
        loaded.memory.read_u8(status_pb + 30),
        Some(0),
        "rdPend clears"
    );
}

#[test]
#[cfg(all(unix, feature = "serial-unix"))]
fn ppc_serial_pty_poll_completes_pending_read() {
    use std::io::Write;
    use std::os::unix::io::FromRawFd;

    let master_fd = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    assert!(master_fd >= 0, "posix_openpt failed");
    assert_eq!(unsafe { libc::grantpt(master_fd) }, 0, "grantpt failed");
    assert_eq!(unsafe { libc::unlockpt(master_fd) }, 0, "unlockpt failed");
    let slave_name = unsafe { libc::ptsname(master_fd) };
    assert!(!slave_name.is_null(), "ptsname failed");
    let slave_path = std::path::PathBuf::from(
        unsafe { std::ffi::CStr::from_ptr(slave_name) }
            .to_str()
            .unwrap(),
    );
    let mut master = unsafe { std::fs::File::from_raw_fd(master_fd) };
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.configure_port_path(0, slave_path.clone()));
    let region = PPC_DATA_BASE + 0x6800;
    loaded.memory.add_region(region, vec![0; 0x500]);

    let out_name = region;
    let out_ref = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, out_name, b".AOut");
    loaded.cpu.gpr[3] = out_name;
    loaded.cpu.gpr[4] = out_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let out_refnum = loaded.memory.read_u16_be(out_ref).unwrap();
    assert!((out_refnum as i16) < 0);

    let in_name = region + 0x80;
    let in_ref = region + 0xc0;
    write_ppc_pstring(&mut loaded.memory, in_name, b".AIn");
    loaded.cpu.gpr[3] = in_name;
    loaded.cpu.gpr[4] = in_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let in_refnum = loaded.memory.read_u16_be(in_ref).unwrap();

    let pb = region + 0x100;
    let read_buf = region + 0x200;
    let completion = region + 0x300;
    loaded.memory.write_u32_be(pb + 12, completion).unwrap();
    loaded.memory.write_u16_be(pb + 24, in_refnum).unwrap();
    loaded.memory.write_u32_be(pb + 32, read_buf).unwrap();
    loaded.memory.write_u32_be(pb + 36, 4).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));
    assert!(loaded.pending_file_completions.is_empty());

    master.write_all(b"data").unwrap();
    crate::systems::macintosh::trap::serial::wait_for_pty_input(&slave_path);

    assert_eq!(loaded.serial_poll_host_input(), 4);
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(PPC_NO_ERR as u16));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(4));
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, read_buf, 4),
        Some(b"data".to_vec())
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
}
#[test]
#[cfg(all(unix, target_os = "linux", feature = "serial-unix"))]
fn ppc_serial_pty_async_write_completes_full_count_after_peer_drain() {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::io::FromRawFd;

    let master_fd = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    assert!(master_fd >= 0, "posix_openpt failed");
    assert_eq!(unsafe { libc::grantpt(master_fd) }, 0, "grantpt failed");
    assert_eq!(unsafe { libc::unlockpt(master_fd) }, 0, "unlockpt failed");
    let slave_name = unsafe { libc::ptsname(master_fd) };
    assert!(!slave_name.is_null(), "ptsname failed");
    let slave_path = std::path::PathBuf::from(
        unsafe { std::ffi::CStr::from_ptr(slave_name) }
            .to_str()
            .unwrap(),
    );
    let mut master = unsafe { std::fs::File::from_raw_fd(master_fd) };

    let request_count = 1024 * 1024usize;
    let region = PPC_DATA_BASE + 0x7c00;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBWriteAsync")).unwrap();
    loaded
        .memory
        .add_region(region, vec![b'x'; 0x1000 + request_count]);
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.configure_port_path(0, slave_path));

    let out_name = region;
    let out_ref = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, out_name, b".AOut");
    loaded.cpu.gpr[3] = out_name;
    loaded.cpu.gpr[4] = out_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    let refnum = loaded.memory.read_u16_be(out_ref).unwrap();

    let pb = region + 0x100;
    let write_buffer = region + 0x1000;
    let completion = region + 0x800;
    loaded.memory.write_u32_be(pb + 12, completion).unwrap();
    loaded.memory.write_u16_be(pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(pb + 24, refnum).unwrap();
    loaded
        .memory
        .write_u32_be(pb + 32, write_buffer)
        .unwrap();
    loaded
        .memory
        .write_u32_be(pb + 36, request_count as u32)
        .unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBWrite);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));

    let mut received = Vec::with_capacity(request_count);
    let mut completed = false;
    for _ in 0..100_000 {
        loaded.serial_poll_host_output();
        loop {
            let mut readiness = libc::pollfd {
                fd: master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut readiness, 1, 0) };
            if ready <= 0 || readiness.revents & libc::POLLIN == 0 {
                break;
            }
            let mut chunk = [0u8; 65536];
            match master.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => received.extend_from_slice(&chunk[..read]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("PTY master read failed: {error}"),
            }
        }
        if !loaded.pending_file_completions.is_empty() {
            completed = true;
            break;
        }
    }
    assert!(
        completed,
        "async write must complete only after the full count is sent"
    );
    assert_eq!(
        loaded.memory.read_u32_be(pb + 40),
        Some(request_count as u32)
    );
    assert_eq!(
        loaded.memory.read_u16_be(pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
    assert_eq!(received.len(), request_count);
    assert!(received.iter().all(|byte| *byte == b'x'));
}

#[test]
fn serial_ppc_pbread_async_with_buffered_data_completes_once_with_and_without_completion() {
    let region = PPC_DATA_BASE + 0x9000;
    let mut loaded =
        load_pef_application(&synthetic_pef_with_import(b"PBReadAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (_out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);
    set_ppc_import_symbol(&mut loaded, "PBReadAsync");
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.push_input(0, b"data"));

    let pb = region + 0x180;
    let read_buf = region + 0x280;
    let completion = region + 0x380;
    loaded.memory.write_u32_be(pb + 12, completion).unwrap();
    loaded.memory.write_u16_be(pb + 24, in_ref).unwrap();
    loaded.memory.write_u32_be(pb + 32, read_buf).unwrap();
    loaded.memory.write_u32_be(pb + 36, 4).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(completion));
    assert_eq!(loaded.memory.read_u8(read_buf), Some(0));
    assert!(loaded.pending_file_completions.is_empty());

    loaded.serial_poll_host_input();
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, read_buf, 4),
        Some(b"data".to_vec())
    );
    assert_eq!(
        loaded.memory.read_u16_be(pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(4));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
    loaded.serial_poll_host_input();
    assert!(loaded.pending_file_completions.is_empty());

    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.push_input(0, b"more"));
    let null_pb = region + 0x1c0;
    let null_buf = region + 0x2c0;
    loaded.memory.write_u32_be(null_pb + 12, 0).unwrap();
    loaded.memory.write_u16_be(null_pb + 24, in_ref).unwrap();
    loaded.memory.write_u32_be(null_pb + 32, null_buf).unwrap();
    loaded.memory.write_u32_be(null_pb + 36, 4).unwrap();
    loaded.cpu.gpr[3] = null_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(null_pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(null_pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u32_be(null_pb + 12), Some(0));
    assert!(loaded.pending_file_completions.is_empty());

    loaded.serial_poll_host_input();
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, null_buf, 4),
        Some(b"more".to_vec())
    );
    assert_eq!(
        loaded.memory.read_u16_be(null_pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(null_pb + 40), Some(4));
    assert_eq!(loaded.memory.read_u32_be(null_pb + 12), Some(0));
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn serial_ppc_synchronous_read_parks_and_resumes_once_after_delayed_input() {
    let region = PPC_DATA_BASE + 0x9800;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadSync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (_out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);
    set_ppc_import_symbol(&mut loaded, "PBReadSync");

    let pb = region + 0x180;
    let read_buf = region + 0x280;
    let stale_completion = region + 0x380;
    loaded.memory.write_u32_be(pb + 12, stale_completion).unwrap();
    loaded.memory.write_u16_be(pb + 16, 0x7777).unwrap();
    loaded.memory.write_u16_be(pb + 24, in_ref).unwrap();
    loaded.memory.write_u32_be(pb + 32, read_buf).unwrap();
    loaded.memory.write_u32_be(pb + 36, 4).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);

    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(0x7777));
    assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(stale_completion));
    assert!(loaded.pending_file_completions.is_empty());
    assert!(loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| matches!(
            driver.sync_resume_state(pb),
            crate::trap::serial::SerialSyncResume::Pending
        )));

    assert_eq!(loaded.serial_receive_input(0, b"ab"), 0);
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(0x7777));
    assert_eq!(loaded.serial_receive_input(0, b"cd"), 4);
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, read_buf, 4),
        Some(b"abcd".to_vec())
    );
    assert_eq!(
        loaded.memory.read_u16_be(pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(4));
    assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(0));
    assert!(loaded.pending_file_completions.is_empty());

    let probe = loaded.run_with_hle_imports(64);
    assert_eq!(probe.handled_import_count, 1);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert!(loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| matches!(
            driver.sync_resume_state(pb),
            crate::trap::serial::SerialSyncResume::None
        )));
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn serial_ppc_zero_length_synchronous_requests_complete_immediately() {
    let region = PPC_DATA_BASE + 0xa000;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadSync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);
    for (symbol, target, refnum) in [
        ("PBReadSync", PpcImportDispatcherTarget::PBRead, in_ref),
        ("PBWriteSync", PpcImportDispatcherTarget::PBWrite, out_ref),
    ] {
        set_ppc_import_symbol(&mut loaded, symbol);
        let pb = region + 0x180;
        let buffer = region + 0x280;
        for offset in 0..0x60 {
            loaded.memory.write_u8(pb + offset, 0).unwrap();
        }
        loaded.memory.write_u32_be(pb + 12, region + 0x380).unwrap();
        loaded.memory.write_u16_be(pb + 16, 0x7777).unwrap();
        loaded.memory.write_u16_be(pb + 24, refnum).unwrap();
        loaded.memory.write_u32_be(pb + 32, buffer).unwrap();
        loaded.memory.write_u32_be(pb + 36, 0).unwrap();
        loaded.memory.write_u32_be(pb + 40, 0x7777).unwrap();
        loaded.cpu.gpr[3] = pb;
        run_test_import(&mut loaded, target);

        assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
        assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(PPC_NO_ERR as u16));
        assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
        assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(0));
        assert!(loaded.pending_file_completions.is_empty());
    }
}

#[test]
#[cfg(all(unix, target_os = "linux", feature = "serial-unix"))]
fn serial_ppc_async_write_error_completion_preserves_pointer() {
    let region = PPC_DATA_BASE + 0xa800;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBWriteAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.configure_port_path(0, std::path::PathBuf::from("/dev/full")));
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (out_ref, _in_ref) = open_ppc_serial_pair(&mut loaded, region);
    set_ppc_import_symbol(&mut loaded, "PBWriteAsync");

    let pb = region + 0x180;
    let write_buf = region + 0x280;
    let completion = region + 0x380;
    loaded.memory.write_u8(write_buf, b'x').unwrap();
    loaded.memory.write_u32_be(pb + 12, completion).unwrap();
    loaded.memory.write_u16_be(pb + 24, out_ref).unwrap();
    loaded.memory.write_u32_be(pb + 32, write_buf).unwrap();
    loaded.memory.write_u32_be(pb + 36, 1).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBWrite);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(completion));
    assert!(loaded.pending_file_completions.is_empty());

    loaded.serial_poll_host_output();
    assert_eq!(
        loaded.memory.read_u16_be(pb + 16),
        Some((-20i16) as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(completion));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
#[cfg(all(unix, feature = "serial-unix"))]
fn serial_ppc_async_read_error_completion_preserves_pointer() {
    use std::os::unix::io::FromRawFd;

    let master_fd = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    assert!(master_fd >= 0, "posix_openpt failed");
    assert_eq!(unsafe { libc::grantpt(master_fd) }, 0, "grantpt failed");
    assert_eq!(unsafe { libc::unlockpt(master_fd) }, 0, "unlockpt failed");
    let slave_name = unsafe { libc::ptsname(master_fd) };
    assert!(!slave_name.is_null(), "ptsname failed");
    let slave_path = std::path::PathBuf::from(
        unsafe { std::ffi::CStr::from_ptr(slave_name) }
            .to_str()
            .unwrap(),
    );
    let master = unsafe { std::fs::File::from_raw_fd(master_fd) };

    let region = PPC_DATA_BASE + 0xb000;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.configure_port_path(0, slave_path));
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (_out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);
    set_ppc_import_symbol(&mut loaded, "PBReadAsync");

    let pb = region + 0x180;
    let read_buf = region + 0x280;
    let completion = region + 0x380;
    loaded.memory.write_u32_be(pb + 12, completion).unwrap();
    loaded.memory.write_u16_be(pb + 24, in_ref).unwrap();
    loaded.memory.write_u32_be(pb + 32, read_buf).unwrap();
    loaded.memory.write_u32_be(pb + 36, 1).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));

    drop(master);
    loaded.serial_poll_host_input();
    assert_eq!(
        loaded.memory.read_u16_be(pb + 16),
        Some((-19i16) as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(completion));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn serial_ppc_pbcontrol_code1_cancels_pending_io() {
    let region = PPC_DATA_BASE + 0xb800;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBControl")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);

    let read_pb = region + 0x180;
    let read_completion = region + 0x380;
    let write_pb = region + 0x1c0;
    let write_completion = region + 0x3c0;
    set_ppc_import_symbol(&mut loaded, "PBReadAsync");
    loaded
        .memory
        .write_u32_be(read_pb + 12, read_completion)
        .unwrap();
    loaded.memory.write_u16_be(read_pb + 24, in_ref).unwrap();
    loaded
        .memory
        .write_u32_be(read_pb + 32, region + 0x280)
        .unwrap();
    loaded.memory.write_u32_be(read_pb + 36, 2).unwrap();
    loaded.cpu.gpr[3] = read_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.memory.read_u16_be(read_pb + 16), Some(1));

    set_ppc_import_symbol(&mut loaded, "PBWriteAsync");
    loaded.memory.write_u8(region + 0x2c0, b'x').unwrap();
    loaded
        .memory
        .write_u32_be(write_pb + 12, write_completion)
        .unwrap();
    loaded.memory.write_u16_be(write_pb + 24, out_ref).unwrap();
    loaded
        .memory
        .write_u32_be(write_pb + 32, region + 0x2c0)
        .unwrap();
    loaded.memory.write_u32_be(write_pb + 36, 1).unwrap();
    loaded.cpu.gpr[3] = write_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBWrite);
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some(1));

    set_ppc_import_symbol(&mut loaded, "PBControl");
    let control_pb = region + 0x200;
    loaded.memory.write_u16_be(control_pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(control_pb + 24, out_ref).unwrap();
    loaded.memory.write_u16_be(control_pb + 26, 1).unwrap();
    loaded.cpu.gpr[3] = control_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBControl);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(
        loaded.memory.read_u16_be(control_pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(
        loaded.memory.read_u16_be(read_pb + 16),
        Some((-27i16) as u16)
    );
    assert_eq!(
        loaded.memory.read_u16_be(write_pb + 16),
        Some((-27i16) as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(read_pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u32_be(write_pb + 40), Some(0));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((read_pb, read_completion))
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((write_pb, write_completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn serial_ppc_async_control_and_status_complete_once_later() {
    let region = PPC_DATA_BASE + 0xc000;
    let mut loaded =
        load_pef_application(&synthetic_pef_with_import(b"PBControlAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);

    set_ppc_import_symbol(&mut loaded, "PBControlAsync");
    let control_pb = region + 0x180;
    let control_completion = region + 0x380;
    loaded
        .memory
        .write_u32_be(control_pb + 12, control_completion)
        .unwrap();
    loaded
        .memory
        .write_u16_be(control_pb + 24, out_ref)
        .unwrap();
    loaded.memory.write_u16_be(control_pb + 26, 13).unwrap();
    loaded.memory.write_u16_be(control_pb + 28, 57000).unwrap();
    loaded.memory.write_u16_be(control_pb + 16, 0x7777).unwrap();
    loaded.cpu.gpr[3] = control_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBControlAsync);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(control_pb + 16), Some(1));
    assert_eq!(
        loaded.memory.read_u32_be(control_pb + 12),
        Some(control_completion)
    );
    assert_eq!(loaded.memory.read_u16_be(control_pb + 28), Some(57000));
    assert!(loaded.pending_file_completions.is_empty());

    assert_eq!(loaded.serial_poll_pending(), 1);
    assert_eq!(
        loaded.memory.read_u16_be(control_pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(loaded.memory.read_u16_be(control_pb + 28), Some(57600));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((control_pb, control_completion))
    );
    assert_eq!(loaded.serial_poll_pending(), 0);
    assert!(loaded.pending_file_completions.is_empty());

    set_ppc_import_symbol(&mut loaded, "PBStatusAsync");
    let status_pb = region + 0x1c0;
    loaded.memory.write_u32_be(status_pb + 12, 0).unwrap();
    loaded.memory.write_u16_be(status_pb + 24, in_ref).unwrap();
    loaded.memory.write_u16_be(status_pb + 26, 9).unwrap();
    loaded.memory.write_u8(status_pb + 28, 0xAA).unwrap();
    loaded.memory.write_u16_be(status_pb + 16, 0x7777).unwrap();
    loaded.cpu.gpr[3] = status_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBStatusAsync);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(status_pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u8(status_pb + 28), Some(0xAA));
    assert!(loaded.pending_file_completions.is_empty());

    assert_eq!(loaded.serial_poll_pending(), 0);
    assert_eq!(
        loaded.memory.read_u16_be(status_pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(loaded.memory.read_u8(status_pb + 28), Some(9));
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
#[cfg(all(unix, target_os = "linux", feature = "serial-unix"))]
fn serial_ppc_control_flush_failure_preserves_pending_queues() {
    let region = PPC_DATA_BASE + 0xc800;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.configure_port_path(0, std::path::PathBuf::from("/dev/full")));
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);

    set_ppc_import_symbol(&mut loaded, "PBReadAsync");
    let read_pb = region + 0x180;
    let read_completion = region + 0x380;
    loaded
        .memory
        .write_u32_be(read_pb + 12, read_completion)
        .unwrap();
    loaded.memory.write_u16_be(read_pb + 24, in_ref).unwrap();
    loaded
        .memory
        .write_u32_be(read_pb + 32, region + 0x280)
        .unwrap();
    loaded.memory.write_u32_be(read_pb + 36, 2).unwrap();
    loaded.cpu.gpr[3] = read_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.memory.read_u16_be(read_pb + 16), Some(1));

    set_ppc_import_symbol(&mut loaded, "PBWriteAsync");
    let write_pb = region + 0x1c0;
    let write_completion = region + 0x3c0;
    loaded.memory.write_u8(region + 0x2c0, b'x').unwrap();
    loaded
        .memory
        .write_u32_be(write_pb + 12, write_completion)
        .unwrap();
    loaded.memory.write_u16_be(write_pb + 24, out_ref).unwrap();
    loaded
        .memory
        .write_u32_be(write_pb + 32, region + 0x2c0)
        .unwrap();
    loaded.memory.write_u32_be(write_pb + 36, 1).unwrap();
    loaded.cpu.gpr[3] = write_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBWrite);
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some(1));

    set_ppc_import_symbol(&mut loaded, "PBControl");
    let control_pb = region + 0x200;
    loaded.memory.write_u16_be(control_pb + 24, out_ref).unwrap();
    loaded.memory.write_u16_be(control_pb + 26, 1).unwrap();
    loaded.cpu.gpr[3] = control_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBControl);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(-17));
    assert_eq!(loaded.memory.read_u16_be(read_pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some(1));
    assert!(loaded.pending_file_completions.is_empty());

    set_ppc_import_symbol(&mut loaded, "PBStatus");
    let status_pb = region + 0x240;
    loaded.memory.write_u16_be(status_pb + 24, out_ref).unwrap();
    loaded.memory.write_u16_be(status_pb + 26, 8).unwrap();
    loaded.cpu.gpr[3] = status_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBStatus);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u8(status_pb + 30), Some(1));
    assert_eq!(loaded.memory.read_u8(status_pb + 31), Some(1));
}

#[test]
fn serial_convenience_imports_use_configured_channel() {
    let pef = synthetic_pef_with_import(b"OpenDriver");
    let mut loaded = load_pef_application(&pef).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x4000;
    loaded.memory.add_region(region, vec![0; 0x800]);

    let out_name = region;
    let out_ref = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, out_name, b".AOut");
    loaded.cpu.gpr[3] = out_name;
    loaded.cpu.gpr[4] = out_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let out_refnum = loaded.memory.read_u16_be(out_ref).unwrap();

    let in_name = region + 0x100;
    let in_ref = region + 0x140;
    write_ppc_pstring(&mut loaded.memory, in_name, b".AIn");
    loaded.cpu.gpr[3] = in_name;
    loaded.cpu.gpr[4] = in_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let in_refnum = loaded.memory.read_u16_be(in_ref).unwrap();

    loaded.cpu.gpr[3] = out_refnum as u32;
    loaded.cpu.gpr[4] = 0xCC0A;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::SerReset),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));

    loaded.cpu.gpr[3] = out_refnum as u32;
    loaded.cpu.gpr[4] = region + 0x300;
    loaded.cpu.gpr[5] = 64;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::SerSetBuf),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));

    loaded.cpu.gpr[3] = out_refnum as u32;
    loaded.cpu.gpr[4] = region + 0x320;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::SerHShake),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));

    for operation in [
        PpcSerialOperation::SerSetBrk,
        PpcSerialOperation::SerClrBrk,
        PpcSerialOperation::KillIO,
    ] {
        loaded.cpu.gpr[3] = out_refnum as u32;
        run_test_import(
            &mut loaded,
            PpcImportDispatcherTarget::SerialCompat(operation),
        );
        assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    }

    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.push_input(0, b"abc"));
    let count_pointer = region + 0x360;
    for offset in 0..12 {
        loaded
            .memory
            .write_u8(count_pointer - 4 + offset, 0xAA)
            .unwrap();
    }
    loaded.cpu.gpr[3] = in_refnum as u32;
    loaded.cpu.gpr[4] = count_pointer;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::SerGetBuf),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u32_be(count_pointer), Some(3));
    for offset in 0..4 {
        assert_eq!(
            loaded.memory.read_u8(count_pointer - 4 + offset),
            Some(0xAA)
        );
        assert_eq!(
            loaded.memory.read_u8(count_pointer + 4 + offset),
            Some(0xAA)
        );
    }

    loaded.cpu.gpr[3] = 0x7ffe;
    loaded.cpu.gpr[4] = count_pointer;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::SerGetBuf),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(-28));
    assert_eq!(loaded.memory.read_u32_be(count_pointer), Some(3));
    for offset in 0..4 {
        assert_eq!(
            loaded.memory.read_u8(count_pointer - 4 + offset),
            Some(0xAA)
        );
        assert_eq!(
            loaded.memory.read_u8(count_pointer + 4 + offset),
            Some(0xAA)
        );
    }

    let status = region + 0x340;
    loaded.cpu.gpr[3] = in_refnum as u32;
    loaded.cpu.gpr[4] = status;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::SerStatus),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u8(status), Some(0));

    loaded.cpu.gpr[3] = out_refnum as u32;
    run_test_import(
        &mut loaded,
        PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::CloseDriver),
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
}

#[test]
fn serial_ppc_import_variants_map_to_expected_targets() {
    for (symbol, target) in [
        ("PBControl", PpcImportDispatcherTarget::PBControl),
        ("PBControlSync", PpcImportDispatcherTarget::PBControl),
        ("PBControlAsync", PpcImportDispatcherTarget::PBControlAsync),
        ("PBStatus", PpcImportDispatcherTarget::PBStatus),
        ("PBStatusSync", PpcImportDispatcherTarget::PBStatus),
        ("PBStatusAsync", PpcImportDispatcherTarget::PBStatusAsync),
        (
            "KillIO",
            PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::KillIO),
        ),
        ("PBKillIOSync", PpcImportDispatcherTarget::PBKillIO),
        ("PBKillIOAsync", PpcImportDispatcherTarget::PBKillIO),
        ("PBKillIOImmed", PpcImportDispatcherTarget::PBKillIO),
        (
            "SerGetBuf",
            PpcImportDispatcherTarget::SerialCompat(PpcSerialOperation::SerGetBuf),
        ),
    ] {
        assert_eq!(
            dispatcher_target_for_import("InterfaceLib", symbol),
            target,
            "{symbol}"
        );
    }
}

#[test]
fn serial_pbkillo_import_cancels_pending_ppc_io() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBWriteAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    let region = PPC_DATA_BASE + 0x6c00;
    loaded.memory.add_region(region, vec![0; 0x400]);

    let out_name = region;
    let out_ref = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, out_name, b".AOut");
    loaded.cpu.gpr[3] = out_name;
    loaded.cpu.gpr[4] = out_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let out_refnum = loaded.memory.read_u16_be(out_ref).unwrap();

    let in_name = region + 0x80;
    let in_ref = region + 0xc0;
    write_ppc_pstring(&mut loaded.memory, in_name, b".AIn");
    loaded.cpu.gpr[3] = in_name;
    loaded.cpu.gpr[4] = in_ref;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    let in_refnum = loaded.memory.read_u16_be(in_ref).unwrap();

    let read_pb = region + 0x100;
    let read_buffer = region + 0x200;
    let read_completion = region + 0x300;
    loaded
        .memory
        .write_u32_be(read_pb + 12, read_completion)
        .unwrap();
    loaded.memory.write_u16_be(read_pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(read_pb + 24, in_refnum).unwrap();
    loaded
        .memory
        .write_u32_be(read_pb + 32, read_buffer)
        .unwrap();
    loaded.memory.write_u32_be(read_pb + 36, 2).unwrap();
    loaded.memory.write_u32_be(read_pb + 40, 0xffff).unwrap();
    set_ppc_import_symbol(&mut loaded, "PBReadAsync");
    loaded.cpu.gpr[3] = read_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.memory.read_u16_be(read_pb + 16), Some(1));

    let write_pb = region + 0x140;
    let write_buffer = region + 0x240;
    let write_completion = region + 0x340;
    loaded.memory.write_u8(write_buffer, b'x').unwrap();
    loaded.memory.write_u8(write_buffer + 1, b'y').unwrap();
    loaded
        .memory
        .write_u32_be(write_pb + 12, write_completion)
        .unwrap();
    loaded.memory.write_u16_be(write_pb + 16, 0x7fff).unwrap();
    loaded
        .memory
        .write_u16_be(write_pb + 24, out_refnum)
        .unwrap();
    loaded
        .memory
        .write_u32_be(write_pb + 32, write_buffer)
        .unwrap();
    loaded.memory.write_u32_be(write_pb + 36, 2).unwrap();
    loaded.memory.write_u32_be(write_pb + 40, 0xffff).unwrap();
    set_ppc_import_symbol(&mut loaded, "PBWriteAsync");
    loaded.cpu.gpr[3] = write_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBWrite);
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some(1));

    let kill_pb = region + 0x180;
    loaded.memory.write_u16_be(kill_pb + 16, 0x7fff).unwrap();
    loaded
        .memory
        .write_u16_be(kill_pb + 24, out_refnum)
        .unwrap();
    loaded.cpu.gpr[3] = kill_pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBKillIO);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(
        loaded.memory.read_u16_be(kill_pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(
        loaded.memory.read_u16_be(read_pb + 16),
        Some((-27i16) as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(read_pb + 40), Some(0));
    assert_eq!(
        loaded.memory.read_u16_be(write_pb + 16),
        Some((-27i16) as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(write_pb + 40), Some(0));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((read_pb, read_completion))
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((write_pb, write_completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn import_bindings_classify_printing_imports() {
    for (symbol, operation) in [
        ("PrClose", PpcPrintingCompatibilityOperation::PrClose),
        ("PrCloseDoc", PpcPrintingCompatibilityOperation::PrCloseDoc),
        ("PrClosePage", PpcPrintingCompatibilityOperation::PrClosePage),
        ("PrError", PpcPrintingCompatibilityOperation::PrError),
        ("PrGeneral", PpcPrintingCompatibilityOperation::PrGeneral),
        ("PrSetError", PpcPrintingCompatibilityOperation::PrSetError),
        ("PrValidate", PpcPrintingCompatibilityOperation::PrValidate),
        ("PrJobDialog", PpcPrintingCompatibilityOperation::PrJobDialog),
        ("PrOpen", PpcPrintingCompatibilityOperation::PrOpen),
        ("PrOpenDoc", PpcPrintingCompatibilityOperation::PrOpenDoc),
        ("PrOpenPage", PpcPrintingCompatibilityOperation::PrOpenPage),
        ("PrPicFile", PpcPrintingCompatibilityOperation::PrPicFile),
        ("PrStlDialog", PpcPrintingCompatibilityOperation::PrStlDialog),
        ("PrintDefault", PpcPrintingCompatibilityOperation::PrintDefault),
    ] {
        assert_eq!(
            dispatcher_target_for_import("InterfaceLib", symbol),
            PpcImportDispatcherTarget::PrintingCompatibility(operation),
        );
    }
}

#[test]
fn printing_compatibility_dispatch_returns_expected_actions() {
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PrError")).unwrap();
    let mut dispatch = |op| ppc_dispatch_printing_compatibility(
        op, &loaded.cpu, &mut loaded.memory, &mut loaded.toolbox_startup,
    );
    assert_eq!(
        dispatch(PpcPrintingCompatibilityOperation::PrJobDialog),
        PpcImportAction::Return(0)
    );
    assert_eq!(
        dispatch(PpcPrintingCompatibilityOperation::PrStlDialog),
        PpcImportAction::Return(0)
    );
    assert_eq!(
        dispatch(PpcPrintingCompatibilityOperation::PrOpenDoc),
        PpcImportAction::Return(0)
    );
    assert_eq!(
        dispatch(PpcPrintingCompatibilityOperation::PrError),
        PpcImportAction::Return(ppc_i16_result(PPC_NO_ERR))
    );
    assert_eq!(
        dispatch(PpcPrintingCompatibilityOperation::PrintDefault),
        PpcImportAction::Return(ppc_i16_result(PPC_NO_ERR))
    );
    for op in [
        PpcPrintingCompatibilityOperation::PrClose,
        PpcPrintingCompatibilityOperation::PrCloseDoc,
        PpcPrintingCompatibilityOperation::PrClosePage,
        PpcPrintingCompatibilityOperation::PrOpen,
        PpcPrintingCompatibilityOperation::PrOpenPage,
        PpcPrintingCompatibilityOperation::PrPicFile,
    ] {
        assert_eq!(
            dispatch(op),
            PpcImportAction::ReturnPreserve
        );
    }
    drop(dispatch);
    loaded.cpu.gpr[3] = ppc_i16_result(-128);
    assert_eq!(
        ppc_dispatch_printing_compatibility(
            PpcPrintingCompatibilityOperation::PrSetError,
            &loaded.cpu,
            &mut loaded.memory,
            &mut loaded.toolbox_startup,
        ),
        PpcImportAction::ReturnPreserve,
    );
    assert_eq!(
        ppc_dispatch_printing_compatibility(
            PpcPrintingCompatibilityOperation::PrError,
            &loaded.cpu,
            &mut loaded.memory,
            &mut loaded.toolbox_startup,
        ),
        PpcImportAction::Return(ppc_i16_result(-128)),
    );
    let general_data = PPC_DATA_BASE + 0x1800;
    loaded.memory.add_region(general_data, vec![0; 8]);
    loaded.cpu.gpr[3] = general_data;
    assert_eq!(loaded.memory.write_u16_be(general_data, 8), Some(()));
    assert_eq!(
        ppc_dispatch_printing_compatibility(
            PpcPrintingCompatibilityOperation::PrGeneral,
            &loaded.cpu,
            &mut loaded.memory,
            &mut loaded.toolbox_startup,
        ),
        PpcImportAction::ReturnPreserve,
    );
    assert_eq!(loaded.memory.read_u16_be(general_data + 2), Some(2));
    assert_eq!(loaded.toolbox_startup.printing_error, 2);
}

#[test]
fn hle_import_runner_get_adb_info_exposes_standard_devices() {
    for (address, expected) in [(2, [2, 2]), (3, [1, 3])] {
        let pef = synthetic_pef_with_import(b"GetADBInfo");
        let mut loaded = load_pef_application(&pef).unwrap();
        let info_ptr = PPC_DATA_BASE + 0x1000;
        loaded.memory.add_region(info_ptr, vec![0xaa; 12]);
        loaded.cpu.gpr[3] = info_ptr;
        loaded.cpu.gpr[4] = address;

        let probe = loaded.run_with_hle_imports(64);

        assert_eq!(probe.handled_import_count, 1);
        assert_eq!(probe.unsupported_import_index, None);
        assert_eq!(loaded.cpu.gpr[3], 0);
        assert_eq!(loaded.memory.read_u8(info_ptr), Some(expected[0]));
        assert_eq!(loaded.memory.read_u8(info_ptr + 1), Some(expected[1]));
        assert_eq!(loaded.memory.read_u32_be(info_ptr + 2), Some(0));
        assert_eq!(loaded.memory.read_u32_be(info_ptr + 6), Some(0));
        assert_eq!(loaded.memory.read_u16_be(info_ptr + 10), Some(0xaaaa));
    }

    let pef = synthetic_pef_with_import(b"GetADBInfo");
    let mut loaded = load_pef_application(&pef).unwrap();
    loaded.cpu.gpr[3] = 0;
    loaded.cpu.gpr[4] = 4;

    let probe = loaded.run_with_hle_imports(64);

    assert_eq!(probe.handled_import_count, 1);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(-1));
}

fn queue_ppc_async_read(
    loaded: &mut PpcLoadedApp,
    refnum: u16,
    pb: u32,
    buffer: u32,
    count: u32,
    completion: u32,
) {
    set_ppc_import_symbol(loaded, "PBReadAsync");
    loaded.memory.write_u32_be(pb + 12, completion).unwrap();
    loaded.memory.write_u16_be(pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(pb + 24, refnum).unwrap();
    loaded.memory.write_u32_be(pb + 32, buffer).unwrap();
    loaded.memory.write_u32_be(pb + 36, count).unwrap();
    loaded.memory.write_u32_be(pb + 40, 0x7777_7777).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(loaded, PpcImportDispatcherTarget::PBRead);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(completion));
    assert!(loaded.pending_file_completions.is_empty());
}

fn queue_ppc_async_write(
    loaded: &mut PpcLoadedApp,
    refnum: u16,
    pb: u32,
    buffer: u32,
    bytes: &[u8],
    completion: u32,
) {
    for (index, byte) in bytes.iter().enumerate() {
        loaded
            .memory
            .write_u8(buffer + index as u32, *byte)
            .unwrap();
    }
    set_ppc_import_symbol(loaded, "PBWriteAsync");
    loaded.memory.write_u32_be(pb + 12, completion).unwrap();
    loaded.memory.write_u16_be(pb + 16, 0x7fff).unwrap();
    loaded.memory.write_u16_be(pb + 24, refnum).unwrap();
    loaded.memory.write_u32_be(pb + 32, buffer).unwrap();
    loaded.memory.write_u32_be(pb + 36, bytes.len() as u32).unwrap();
    loaded.memory.write_u32_be(pb + 40, 0x7777_7777).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(loaded, PpcImportDispatcherTarget::PBWrite);
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(completion));
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn serial_ppc_multiple_queued_async_writes_complete_fifo_with_exact_bytes() {
    let region = PPC_DATA_BASE + 0xd000;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBWriteAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    loaded.memory.add_region(region, vec![0; 0x1200]);
    let (out_ref, _in_ref) = open_ppc_serial_pair(&mut loaded, region);
    let payloads = [b"first".as_slice(), b"second".as_slice(), b"third".as_slice()];
    let pbs = [region + 0x100, region + 0x140, region + 0x180];
    let completions = [region + 0x800, region + 0x820, region + 0x840];

    for (index, payload) in payloads.iter().enumerate() {
        queue_ppc_async_write(
            &mut loaded,
            out_ref,
            pbs[index],
            region + 0x400 + index as u32 * 0x40,
            payload,
            completions[index],
        );
    }
    assert!(loaded.pending_file_completions.is_empty());

    assert_eq!(loaded.serial_poll_host_output(), 3);
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        b"firstsecondthird"
    );
    for (index, payload) in payloads.iter().enumerate() {
        assert_eq!(
            loaded.memory.read_u16_be(pbs[index] + 16),
            Some(PPC_NO_ERR as u16)
        );
        assert_eq!(
            loaded.memory.read_u32_be(pbs[index] + 40),
            Some(payload.len() as u32)
        );
        assert_eq!(
            loaded.pending_file_completions.pop_front(),
            Some((pbs[index], completions[index]))
        );
    }
    assert!(loaded.pending_file_completions.is_empty());
    assert_eq!(loaded.serial_poll_host_output(), 0);
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn serial_ppc_full_duplex_pending_read_and_write_progress_independently() {
    let region = PPC_DATA_BASE + 0xe000;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    loaded.memory.add_region(region, vec![0; 0x1000]);
    let (out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);

    let pb = region + 0x100;
    let read_buf = region + 0x400;
    let read_completion = region + 0x800;
    queue_ppc_async_read(&mut loaded, in_ref, pb, read_buf, 2, read_completion);
    let write_pb = region + 0x140;
    let write_buf = region + 0x440;
    let write_completion = region + 0x820;
    queue_ppc_async_write(
        &mut loaded,
        out_ref,
        write_pb,
        write_buf,
        b"abc",
        write_completion,
    );

    assert_eq!(loaded.serial_receive_input(0, b"hi"), 2);
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(PPC_NO_ERR as u16));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(2));
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, read_buf, 2),
        Some(b"hi".to_vec())
    );
    assert_eq!(loaded.memory.read_u16_be(write_pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(write_pb + 40), Some(0));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, read_completion))
    );
    assert!(loaded.pending_file_completions.is_empty());

    assert_eq!(loaded.serial_poll_host_output(), 1);
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        b"abc"
    );
    assert_eq!(
        loaded.memory.read_u16_be(write_pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(write_pb + 40), Some(3));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((write_pb, write_completion))
    );
    assert!(loaded.pending_file_completions.is_empty());

    let second_read_pb = region + 0x180;
    let second_read_buf = region + 0x480;
    let second_read_completion = region + 0x840;
    queue_ppc_async_read(
        &mut loaded,
        in_ref,
        second_read_pb,
        second_read_buf,
        2,
        second_read_completion,
    );
    let second_write_pb = region + 0x1c0;
    let second_write_buf = region + 0x4c0;
    let second_write_completion = region + 0x860;
    queue_ppc_async_write(
        &mut loaded,
        out_ref,
        second_write_pb,
        second_write_buf,
        b"zz",
        second_write_completion,
    );

    assert_eq!(loaded.serial_poll_host_output(), 1);
    assert_eq!(
        loaded.memory.read_u16_be(second_write_pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(
        loaded.memory.read_u16_be(second_read_pb + 16),
        Some(1),
        "pending read does not block write completion"
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((second_write_pb, second_write_completion))
    );
    assert!(loaded.pending_file_completions.is_empty());

    assert_eq!(loaded.serial_receive_input(0, b"ok"), 2);
    assert_eq!(
        loaded.memory.read_u16_be(second_read_pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, second_read_buf, 2),
        Some(b"ok".to_vec())
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((second_read_pb, second_read_completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn serial_ppc_partial_read_accumulates_across_deliveries() {
    let region = PPC_DATA_BASE + 0xf000;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (_out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);
    let pb = region + 0x100;
    let read_buf = region + 0x400;
    let completion = region + 0x600;
    for index in 0..4u32 {
        loaded.memory.write_u8(read_buf + index, 0xEE).unwrap();
    }
    queue_ppc_async_read(&mut loaded, in_ref, pb, read_buf, 4, completion);

    assert_eq!(loaded.serial_receive_input(0, b"ab"), 0);
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, read_buf, 4),
        Some(vec![0xEE; 4])
    );
    assert!(loaded.pending_file_completions.is_empty());

    assert_eq!(loaded.serial_receive_input(0, b"cd"), 4);
    assert_eq!(
        loaded.memory.read_u16_be(pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(4));
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, read_buf, 4),
        Some(b"abcd".to_vec())
    );
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
    assert_eq!(loaded.serial_receive_input(0, b"extra"), 0);
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
#[cfg(all(unix, feature = "serial-unix"))]
fn serial_ppc_async_read_error_reports_actual_partial_count() {
    use std::io::Write;
    use std::os::unix::io::FromRawFd;

    let master_fd = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    assert!(master_fd >= 0, "posix_openpt failed");
    assert_eq!(unsafe { libc::grantpt(master_fd) }, 0, "grantpt failed");
    assert_eq!(unsafe { libc::unlockpt(master_fd) }, 0, "unlockpt failed");
    let slave_name = unsafe { libc::ptsname(master_fd) };
    assert!(!slave_name.is_null(), "ptsname failed");
    let slave_path = std::path::PathBuf::from(
        unsafe { std::ffi::CStr::from_ptr(slave_name) }
            .to_str()
            .unwrap(),
    );
    let mut master = unsafe { std::fs::File::from_raw_fd(master_fd) };

    let region = PPC_DATA_BASE + 0x10000;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.configure_port_path(0, slave_path.clone()));
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (_out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);
    let pb = region + 0x180;
    let read_buf = region + 0x280;
    let completion = region + 0x380;
    queue_ppc_async_read(&mut loaded, in_ref, pb, read_buf, 4, completion);
    let second_pb = region + 0x1c0;
    let second_read_buf = region + 0x2c0;
    let second_completion = region + 0x3c0;
    loaded.memory.write_u8(second_read_buf, 0xEE).unwrap();
    queue_ppc_async_read(
        &mut loaded,
        in_ref,
        second_pb,
        second_read_buf,
        1,
        second_completion,
    );

    master.write_all(b"ab").unwrap();
    crate::systems::macintosh::trap::serial::wait_for_pty_input(&slave_path);
    assert_eq!(loaded.serial_poll_host_input(), 0);
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(1));
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(0));
    assert!(loaded.pending_file_completions.is_empty());

    drop(master);
    assert_eq!(loaded.serial_poll_host_input(), 2);
    assert_eq!(
        loaded.memory.read_u16_be(pb + 16),
        Some((-19i16) as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(pb + 40), Some(2));
    assert_eq!(
        ppc_memory_read_bytes(&mut loaded.memory, read_buf, 2),
        Some(b"ab".to_vec())
    );
    assert_eq!(
        loaded.memory.read_u16_be(second_pb + 16),
        Some(1)
    );
    assert_eq!(loaded.memory.read_u32_be(second_pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u8(second_read_buf), Some(0xEE));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((pb, completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
    assert_eq!(loaded.serial_poll_host_input(), 0);
    assert_eq!(
        loaded.memory.read_u16_be(second_pb + 16),
        Some((-19i16) as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(second_pb + 40), Some(0));
    assert_eq!(
        loaded.pending_file_completions.pop_front(),
        Some((second_pb, second_completion))
    );
    assert!(loaded.pending_file_completions.is_empty());
    assert_eq!(loaded.serial_poll_host_input(), 0);
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
#[cfg(all(unix, target_os = "linux", feature = "serial-unix"))]
fn serial_ppc_pty_multiple_queued_writes_complete_fifo_with_exact_bytes() {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::io::FromRawFd;

    let master_fd = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    assert!(master_fd >= 0, "posix_openpt failed");
    assert_eq!(unsafe { libc::grantpt(master_fd) }, 0, "grantpt failed");
    assert_eq!(unsafe { libc::unlockpt(master_fd) }, 0, "unlockpt failed");
    let slave_name = unsafe { libc::ptsname(master_fd) };
    assert!(!slave_name.is_null(), "ptsname failed");
    let slave_path = std::path::PathBuf::from(
        unsafe { std::ffi::CStr::from_ptr(slave_name) }
            .to_str()
            .unwrap(),
    );
    let mut master = unsafe { std::fs::File::from_raw_fd(master_fd) };

    let chunk = 32 * 1024usize;
    let region = PPC_DATA_BASE + 0x10000;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBWriteAsync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.configure_port_path(0, slave_path));
    loaded
        .memory
        .add_region(region, vec![0; 0x400 + chunk * 2]);
    let (out_ref, _in_ref) = open_ppc_serial_pair(&mut loaded, region);
    let first_pb = region + 0x100;
    let second_pb = region + 0x140;
    let first_buf = region + 0x400;
    let second_buf = first_buf + chunk as u32;
    let first_completion = region + 0x200;
    let second_completion = region + 0x220;
    let first = vec![b'A'; chunk];
    let second = vec![b'B'; chunk];
    queue_ppc_async_write(
        &mut loaded,
        out_ref,
        first_pb,
        first_buf,
        &first,
        first_completion,
    );
    queue_ppc_async_write(
        &mut loaded,
        out_ref,
        second_pb,
        second_buf,
        &second,
        second_completion,
    );

    let mut received = Vec::with_capacity(chunk * 2);
    let mut completion_order = Vec::new();
    for _ in 0..100_000 {
        loaded.serial_poll_host_output();
        loop {
            let mut readiness = libc::pollfd {
                fd: master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut readiness, 1, 0) };
            if ready <= 0 || readiness.revents & libc::POLLIN == 0 {
                break;
            }
            let mut read_chunk = [0u8; 65536];
            match master.read(&mut read_chunk) {
                Ok(0) => break,
                Ok(read) => received.extend_from_slice(&read_chunk[..read]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("PTY master read failed: {error}"),
            }
        }
        while let Some(completion) = loaded.pending_file_completions.pop_front() {
            completion_order.push(completion);
        }
        if completion_order.len() == 2 {
            break;
        }
    }
    assert_eq!(
        completion_order,
        vec![(first_pb, first_completion), (second_pb, second_completion)]
    );
    assert_eq!(
        loaded.memory.read_u16_be(first_pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(
        loaded.memory.read_u32_be(first_pb + 40),
        Some(chunk as u32)
    );
    assert_eq!(
        loaded.memory.read_u16_be(second_pb + 16),
        Some(PPC_NO_ERR as u16)
    );
    assert_eq!(
        loaded.memory.read_u32_be(second_pb + 40),
        Some(chunk as u32)
    );
    assert_eq!(received.len(), chunk * 2);
    assert!(received[..chunk].iter().all(|byte| *byte == b'A'));
    assert!(received[chunk..].iter().all(|byte| *byte == b'B'));
    assert_eq!(loaded.serial_poll_host_output(), 0);
    assert!(loaded.pending_file_completions.is_empty());
}


#[test]
fn serial_ppc_configured_host_open_error_clears_refnum() {
    let dir = tempfile::tempdir().unwrap();
    let missing_path = dir.path().join("missing-serial-device");
    let region = PPC_DATA_BASE + 0x11000;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"OpenDriver")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.configure_port_path(0, missing_path));
    loaded.memory.add_region(region, vec![0; 0x200]);

    let name = region;
    let refnum = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, name, b".AOut");
    loaded.memory.write_u16_be(refnum, 0x7fff).unwrap();
    loaded.cpu.gpr[3] = name;
    loaded.cpu.gpr[4] = refnum;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_OPEN_ERR));
    assert_eq!(loaded.memory.read_u16_be(refnum), Some(0));
    assert_eq!(
        loaded
            .process_file_system
            .serial_driver
            .with_ref(|driver| driver.output_bytes(0).to_vec()),
        Vec::<u8>::new()
    );
}

#[test]
fn serial_ppc_synchronous_host_read_and_write_errors_propagate() {
    let region = PPC_DATA_BASE + 0x11800;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"PBReadSync")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);

    let read_pb = region + 0x100;
    let read_buffer = region + 0x200;
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.inject_host_read_error(0, std::io::ErrorKind::Other));
    run_ppc_serial_pb_read(
        &mut loaded,
        "PBReadSync",
        read_pb,
        read_buffer,
        in_ref,
        4,
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(-19));
    assert_eq!(loaded.memory.read_u16_be(read_pb + 16), Some((-19i16) as u16));
    assert_eq!(loaded.memory.read_u32_be(read_pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u32_be(read_pb + 12), Some(0));
    assert!(loaded.pending_file_completions.is_empty());

    let write_pb = region + 0x140;
    let write_buffer = region + 0x240;
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.inject_host_write_error(0, std::io::ErrorKind::Other));
    run_ppc_serial_pb_write(
        &mut loaded,
        "PBWriteSync",
        write_pb,
        write_buffer,
        out_ref,
        b"abc",
    );
    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(-20));
    assert_eq!(
        loaded.memory.read_u16_be(write_pb + 16),
        Some((-20i16) as u16)
    );
    assert_eq!(loaded.memory.read_u32_be(write_pb + 40), Some(0));
    assert_eq!(loaded.memory.read_u32_be(write_pb + 12), Some(0));
    assert!(loaded.pending_file_completions.is_empty());
}

#[test]
fn serial_ppc_pipe_command_path_returns_open_err_without_shell_execution() {
    let dir = tempfile::tempdir().unwrap();
    let sentinel = dir.path().join("shell-executed");
    let pipe_path = std::path::PathBuf::from(format!("|touch {}", sentinel.display()));
    let region = PPC_DATA_BASE + 0x12400;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"OpenDriver")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.configure_port_path(0, pipe_path));
    loaded.memory.add_region(region, vec![0; 0x200]);

    let name = region;
    let refnum = region + 0x40;
    write_ppc_pstring(&mut loaded.memory, name, b".AOut");
    loaded.memory.write_u16_be(refnum, 0x7fff).unwrap();
    loaded.cpu.gpr[3] = name;
    loaded.cpu.gpr[4] = refnum;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::OpenDriver);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_OPEN_ERR));
    assert_eq!(loaded.memory.read_u16_be(refnum), Some(0));
    assert!(!sentinel.exists());
}

#[test]
fn serial_ppc_status_extended_version_and_unsupported_codes() {
    let region = PPC_DATA_BASE + 0x12c00;
    let mut loaded = load_pef_application(&synthetic_pef_with_import(b"OpenDriver")).unwrap();
    loaded
        .process_file_system
        .serial_driver
        .with_mut(|driver| driver.enable_for_test());
    loaded.memory.add_region(region, vec![0; 0x800]);
    let (_out_ref, in_ref) = open_ppc_serial_pair(&mut loaded, region);

    let pb = region + 0x100;
    for offset in 0..12 {
        loaded.memory.write_u8(pb + 28 + offset, 0xAA).unwrap();
    }
    for offset in 0..24 {
        loaded.memory.write_u8(pb + 40 + offset, 0xCC).unwrap();
    }
    loaded.memory.write_u16_be(pb + 24, in_ref).unwrap();
    loaded.memory.write_u16_be(pb + 26, 0x8000).unwrap();
    loaded.cpu.gpr[3] = pb;
    run_test_import(&mut loaded, PpcImportDispatcherTarget::PBStatus);

    assert_eq!(loaded.cpu.gpr[3], ppc_i16_result(PPC_NO_ERR));
    assert_eq!(loaded.memory.read_u16_be(pb + 16), Some(PPC_NO_ERR as u16));
    assert_eq!(loaded.memory.read_u8(pb + 28), Some(9));
    for offset in 1..4 {
        assert_eq!(loaded.memory.read_u8(pb + 28 + offset), Some(0xAA));
    }
    assert_eq!(loaded.memory.read_u16_be(pb + 32), Some(0x1997));
    assert_eq!(loaded.memory.read_u16_be(pb + 34), Some(0x0616));
    for offset in 8..12 {
        assert_eq!(loaded.memory.read_u8(pb + 28 + offset), Some(0xAA));
    }
    for offset in 0..24 {
        assert_eq!(loaded.memory.read_u8(pb + 40 + offset), Some(0xCC));
    }

    for code in [0x0001u16, 0x1234, 0x8001] {
        for offset in 0..12 {
            loaded.memory.write_u8(pb + 28 + offset, 0xAA).unwrap();
        }
        for offset in 0..24 {
            loaded.memory.write_u8(pb + 40 + offset, 0xCC).unwrap();
        }
        loaded.memory.write_u32_be(pb + 12, region + 0x500).unwrap();
        loaded.memory.write_u16_be(pb + 16, 0x7777).unwrap();
        loaded.memory.write_u16_be(pb + 24, in_ref).unwrap();
        loaded.memory.write_u16_be(pb + 26, code).unwrap();
        loaded.cpu.gpr[3] = pb;
        run_test_import(&mut loaded, PpcImportDispatcherTarget::PBStatus);

        assert_eq!(
            loaded.cpu.gpr[3],
            ppc_i16_result(-18),
            "PBStatus csCode {code:#x}"
        );
        assert_eq!(
            loaded.memory.read_u16_be(pb + 16),
            Some((-18i16) as u16),
            "PBStatus csCode {code:#x} ioResult"
        );
        assert_eq!(loaded.memory.read_u32_be(pb + 12), Some(0));
        for offset in 0..12 {
            assert_eq!(
                loaded.memory.read_u8(pb + 28 + offset),
                Some(0xAA),
                "PBStatus csCode {code:#x} must preserve csParam byte {offset}"
            );
        }
        for offset in 0..24 {
            assert_eq!(loaded.memory.read_u8(pb + 40 + offset), Some(0xCC));
        }
    }
}
