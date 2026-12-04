use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};

fn script(path: &Path, contents: &str) {
    fs::write(path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn mode_stops_only_widgets_then_wakes_the_shell_for_an_explicit_request() {
    let dir = std::env::temp_dir().join(format!("df-widget-mode-cli-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let bin = dir.join("bin");
    let runtime = dir.join("runtime");
    for path in [&bin, &runtime] {
        fs::create_dir(path).unwrap();
    }
    let config = dir.join("regular.kdl");
    fs::write(&config, "// saved preferences\n").unwrap();
    fs::write(dir.join("shell-state"), "active\n").unwrap();
    script(
        &bin.join("systemctl"),
        r#"#!/bin/sh
echo "systemctl $*" >> "$DF_FIXTURE/log"
case "$2" in
    show)
        case "$3" in
            --property=Result) echo start-limit-hit;;
            *) cat "$DF_FIXTURE/shell-state";;
        esac;;
    reset-failed) echo inactive > "$DF_FIXTURE/shell-state"; touch "$DF_FIXTURE/fresh-start";;
    stop) echo inactive > "$DF_FIXTURE/shell-state";;
    start)
        if [ "$(cat "$DF_FIXTURE/shell-state")" != active ]; then
            test -f "$DF_FIXTURE/fresh-start" || exit 1
            rm "$DF_FIXTURE/fresh-start"
        fi
        echo active > "$DF_FIXTURE/shell-state";;
    *) exit 1;;
esac
"#,
    );
    script(
        &bin.join("niri"),
        r#"#!/bin/sh
echo "niri $*" >> "$DF_FIXTURE/log"
for path do :; done
test -r "$path"
"#,
    );
    script(
        &bin.join("quickshell"),
        r#"#!/bin/sh
echo "quickshell $6" >> "$DF_FIXTURE/log"
test "$(cat "$DF_FIXTURE/shell-state")" = active || exit 1
case "$6" in
    widgetWorkPending)
        if [ -f "$DF_FIXTURE/widget-warming" ]; then rm "$DF_FIXTURE/widget-warming"; exit 255; fi
        if [ -f "$DF_FIXTURE/widget-busy" ]; then echo true; else echo false; fi;;
    status) echo '{}';;
esac
"#,
    );
    script(
        &bin.join("notify-send"),
        r#"#!/bin/sh
printf '%s\n' "$@" >> "$DF_FIXTURE/notices"
"#,
    );
    let run = |args: &[&str]| -> Output {
        Command::new(env!("CARGO_BIN_EXE_desktop-foundationctl"))
            .arg("--root")
            .arg(&dir)
            .args(args)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("NIRI_CONFIG", &config)
            .env("PATH", format!("{}:/usr/bin", bin.display()))
            .env("DF_FIXTURE", &dir)
            .output()
            .unwrap()
    };
    fs::write(dir.join("widget-busy"), "").unwrap();
    assert!(!run(&["widget-performance", "shortcut"]).status.success());
    assert_eq!(
        fs::read_to_string(dir.join("shell-state")).unwrap(),
        "active\n"
    );
    fs::remove_file(dir.join("widget-busy")).unwrap();
    fs::write(dir.join("log"), "").unwrap();
    fs::write(dir.join("widget-warming"), "").unwrap();
    let enabled = run(&["widget-performance", "shortcut"]);
    assert!(
        enabled.status.success(),
        "{}",
        String::from_utf8_lossy(&enabled.stderr)
    );
    let overlay = runtime.join("desktop-foundation-widgets-suspended.kdl");
    assert!(
        fs::read_to_string(&overlay)
            .unwrap()
            .contains("animations { off; }")
    );
    assert!(!run(&["shell", "call", "status"]).status.success());
    assert!(
        !fs::read_to_string(dir.join("log"))
            .unwrap()
            .contains("--user start")
    );
    for _ in 0..5 {
        fs::write(dir.join("shell-state"), "inactive\n").unwrap();
        assert!(run(&["shell", "call", "toggleLauncher"]).status.success());
    }
    fs::write(dir.join("shell-state"), "inactive\n").unwrap();
    assert!(run(&["shell", "call", "startScreensaver"]).status.success());
    fs::write(dir.join("shell-state"), "failed\n").unwrap();
    assert!(run(&["shell", "call", "toggleLauncher"]).status.success());
    assert!(run(&["widget-performance", "toggle"]).status.success());
    let notices = fs::read_to_string(dir.join("notices")).unwrap();
    let summaries: Vec<_> = notices
        .lines()
        .filter(|line| {
            line.to_ascii_lowercase()
                .starts_with("ultimate performance")
        })
        .collect();
    assert_eq!(
        summaries,
        [
            "Ultimate Performance could not switch",
            "Ultimate performance on",
            "Ultimate performance off"
        ]
    );
    assert!(notices.contains("Ultimate performance on\n\n"));
    assert!(notices.ends_with("Ultimate performance off\n\n"));
    assert!(!overlay.exists());
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "// saved preferences\n"
    );
    let log = fs::read_to_string(dir.join("log")).unwrap();
    assert!(log.contains(
        "--user stop desktop-foundation-monitor.service desktop-foundation-shell.service"
    ));
    assert!(!log.contains("recording"));
    assert!(log.contains(&format!("load-config-file --path {}", config.display())));
    fs::remove_dir_all(dir).unwrap();
}
