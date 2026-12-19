// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

use systemd_nspawn::parse_nspawn;

#[test]
fn parse_nspawn_extracts_exec_boot_flag() {
    // Arrange
    let text = "[Exec]\nBoot=yes\n";

    // Act
    let cfg = parse_nspawn(text);

    // Assert
    assert_eq!(cfg.get("Exec", "Boot"), vec!["yes".to_string()]);
}
