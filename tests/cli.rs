use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

fn run_with_stdin(args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("morsekit should start");
    {
        let mut pipe = child.stdin.take().expect("stdin should be piped");
        pipe.write_all(stdin.as_bytes())
            .expect("stdin should accept input");
    }
    child.wait_with_output().expect("morsekit should finish")
}

#[test]
fn decode_reads_morse_from_stdin_when_no_value_is_given() {
    for flag in ["-d", "--decode"] {
        let output = run_with_stdin(&[flag], ". -\n");

        assert!(output.status.success(), "{flag}: {output:?}");
        assert_eq!(output.stdout, b"ET\n");
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn decode_preserves_extra_trailing_lines_from_stdin() {
    for input in [". -\n\n", ". -\r\n\r\n"] {
        let output = run_with_stdin(&["--decode"], input);

        assert!(output.status.success(), "{input:?}: {output:?}");
        assert_eq!(output.stdout, b"ET\n\n");
    }
}

#[test]
fn encode_reads_text_from_stdin_when_no_value_is_given() {
    let output = run_with_stdin(&["--encode"], "Hi\n");

    assert!(output.status.success());
    assert_eq!(output.stdout, b".... ..\n");
    assert!(output.stderr.is_empty());
}

#[test]
fn help_flag_prints_usage_and_exits_successfully() {
    let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .arg("--help")
        .output()
        .expect("--help should run successfully");
    let stdout = String::from_utf8(output.stdout).expect("output should contain valid UTF-8");

    assert!(output.status.success());
    assert!(stdout.contains("Usage:"));
    assert!(stdout.contains("--wpm"));
    assert!(output.stderr.is_empty());
}

#[test]
fn version_flag_prints_package_version_and_exits_successfully() {
    let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .arg("--version")
        .output()
        .expect("--version should run successfully");
    let stdout = String::from_utf8(output.stdout).expect("output should contain valid UTF-8");

    assert!(output.status.success());
    assert_eq!(
        stdout.trim(),
        format!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn invalid_wpm_reports_error_and_exits_with_status_two() {
    let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .arg("--wpm")
        .arg("0")
        .output()
        .expect("--wpm should launch with invalid arguments");
    let stderr = String::from_utf8(output.stderr).expect("output should contain error");

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(stderr.contains("--wpm"));
    assert!(stderr.contains("error:"));
}

#[test]
fn invalid_zero_pitch_reports_error_and_exits_with_status_two() {
    let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .arg("--pitch")
        .arg("0")
        .output()
        .expect("--pitch should launch with invalid arguments");
    let stderr = String::from_utf8(output.stderr).expect("output should contain error");

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(stderr.contains("--pitch"));
    assert!(stderr.contains("error:"));
}

#[test]
fn invalid_negative_pitch_reports_error_and_exits_with_status_two() {
    let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .arg("--pitch=-10")
        .output()
        .expect("--pitch should launch with invalid arguments");
    let stderr = String::from_utf8(output.stderr).expect("output should contain error");

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(stderr.contains("--pitch"));
    assert!(stderr.contains("error:"));
}

#[test]
fn word_gap_threshold_smaller_than_letter_gap_threshold_reports_error_and_exits_with_status_two() {
    let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .args(["--word-gap-threshold", "1", "--letter-gap-threshold", "3"])
        .output()
        .expect("morsekit should launch with invalid arguments");
    let stderr = String::from_utf8(output.stderr).expect("output should contain error");

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(stderr.contains("error:"));
    assert!(stderr.contains("--word-gap-threshold"));
    assert!(stderr.contains("--letter-gap-threshold"));
}

#[test]
fn encode_flag_translates_text_to_morse_and_exits() {
    let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .args(["--encode", "Hello World"])
        .output()
        .expect("--encode should run successfully");
    let stdout = String::from_utf8(output.stdout).expect("output should contain valid UTF-8");

    assert!(output.status.success());
    assert_eq!(stdout.trim(), ".... . .-.. .-.. --- / .-- --- .-. .-.. -..");
    assert!(output.stderr.is_empty());
}

#[test]
fn decode_flag_translates_morse_to_text_and_exits() {
    let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .args(["--decode", ".... . .-.. .-.. --- / .-- --- .-. .-.. -.."])
        .output()
        .expect("--decode should run successfully");
    let stdout = String::from_utf8(output.stdout).expect("output should contain valid UTF-8");

    assert!(output.status.success());
    assert_eq!(stdout.trim(), "HELLO WORLD");
    assert!(output.stderr.is_empty());
}

#[test]
fn decode_accepts_morse_starting_with_a_dash() {
    for flag in ["-d", "--decode"] {
        let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
            .args([flag, "- ..."])
            .output()
            .expect("decode should run successfully");

        assert!(output.status.success(), "{flag}: {output:?}");
        assert_eq!(output.stdout, b"TS\n");
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn decode_flag_handles_extra_spaces_without_splitting_words() {
    let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .args([
            "--decode",
            ".... . .-.. .-.. --- /      .-- ---      .-. .-.. -..",
        ])
        .output()
        .expect("--decode should run successfully");
    let stdout = String::from_utf8(output.stdout).expect("output should contain valid UTF-8");

    assert!(output.status.success());
    assert_eq!(stdout.trim(), "HELLO WORLD");
    assert!(output.stderr.is_empty());
}

#[test]
fn encode_and_decode_flags_conflict() {
    let output = Command::new(env!("CARGO_BIN_EXE_morsekit"))
        .args(["--encode", "SOS", "--decode", "... --- ..."])
        .output()
        .expect("conflicting flags should launch");

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}
