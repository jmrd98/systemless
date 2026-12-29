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
