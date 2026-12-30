use super::*;
use crate::trap::serial::SerialSide;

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
