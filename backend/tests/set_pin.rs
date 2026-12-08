//! `cantina-server set-pin`, run as the built binary against a temporary settings directory.

use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn run(dir: &Path, args: &[&str], stdin: &str) -> io::Result<Output> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cantina-server"))
        .args(args)
        .env("CANTINA_SETTINGS_DIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        pipe.write_all(stdin.as_bytes())?;
    }
    child.wait_with_output()
}

#[test]
fn set_pin_writes_a_private_argon2id_hash_and_replaces_an_existing_one() {
    let dir = tempdir().unwrap();
    let file = dir.join("settings-pin");
    for pin in ["4821\n", "73905162\r\n"] {
        let out = run(&dir, &["set-pin"], pin).unwrap();
        assert!(out.status.success(), "{out:?}");

        let hash = std::fs::read_to_string(&file).unwrap();
        let digits = pin.trim();
        assert!(hash.starts_with("$argon2id$"), "{hash}");
        assert!(!hash.contains(digits));
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!String::from_utf8_lossy(&out.stdout).contains(digits));
        assert!(!String::from_utf8_lossy(&out.stderr).contains(digits));
    }
    assert!(!dir.join("settings-pin.tmp").exists());
}

#[test]
fn set_pin_refuses_a_bad_pin_and_leaves_the_file_alone() {
    let dir = tempdir().unwrap();
    assert!(run(&dir, &["set-pin"], "4821\n").unwrap().status.success());
    let file = dir.join("settings-pin");
    let before = std::fs::read_to_string(&file).unwrap();

    for bad in ["123\n", "123456789\n", "12ab\n", " 4821\n", "\n", ""] {
        let out = run(&dir, &["set-pin"], bad).unwrap();
        assert_eq!(out.status.code(), Some(1), "{bad:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("4 to 8 digits"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before, "{bad:?}");
    }
}

#[test]
fn an_unknown_argument_prints_usage_and_exits_2() {
    let dir = tempdir().unwrap();
    for args in [&["serve"][..], &["set-pin", "1234"]] {
        let out = run(&dir, args, "").unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("usage"));
    }
    assert!(!dir.join("settings-pin").exists());
}

fn tempdir() -> io::Result<PathBuf> {
    let out = Command::new("mktemp").arg("-d").output()?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().into())
}
