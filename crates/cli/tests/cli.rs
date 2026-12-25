//! Command line smoke tests.

use assert_cmd::Command;
use predicates::str::contains;

fn ironpipe() -> Command {
    Command::new(env!("CARGO_BIN_EXE_ironpipe"))
}

#[test]
fn prints_the_version() {
    ironpipe()
        .arg("--version")
        .assert()
        .success()
        .stdout(contains(env!("CARGO_PKG_VERSION")));
}
