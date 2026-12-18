const TITLE: &str = "Desktop Foundation unified authentication (trial)";
fn refuse(s: &str) -> io::Error {
    io::Error::other(s)
}
const PRIVATE_MENU: &str = "timeout: no\nremember_last_entry: no\n";
fn menu_mode(old: &str) -> io::Result<&'static str> {
    if old.contains('\0') || old.trim_end().ends_with('\\') {
        return Err(refuse("Invalid Limine menu ending or embedded NUL"));
    }
    let mut remember = None;
    let mut entries = false;
    for line in old.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        entries |= line.starts_with('/');
        if line.contains(TITLE) || line.contains("df.unified=") || line.contains("/df-unified/") {
            return Err(refuse(
                "Existing DF trial reference in limine.conf. No changes made",
            ));
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("remember_last_entry") {
            if remember.is_some() {
                return Err(refuse(
                    "Duplicate remember_last_entry directives in limine.conf",
                ));
            }
            remember = Some(match value.trim().to_ascii_lowercase().as_str() {
                "yes" => true,
                "no" => false,
                _ => {
                    return Err(refuse(
                        "Unsupported remember_last_entry value in limine.conf",
                    ));
                }
            });
        }
    }
    if !entries {
        return Err(refuse("No Limine menu headings found"));
    }
    Ok(if remember == Some(true) {
        "separate"
    } else {
        "append"
    })
}
fn trial_menu(old: &str, cmd: &str, volume: &str, kernel: &str, image: &str) -> io::Result<String> {
    let old = if menu_mode(old)? == "separate" {
        PRIVATE_MENU
    } else {
        old
    };
    for digest in [kernel, image] {
        if digest.len() != 128 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(refuse("Missing BLAKE2b asset digest"));
        }
    }
    if cmd.is_empty()
        || cmd.len() > 2000
        || cmd.contains(['\n', '\r', '\0', '$', '#', '\\'])
        || !df_unified_auth::trial::compatible(cmd, volume)
    {
        return Err(refuse("Unsupported kernel options or root mapping"));
    }
    Ok(format!(
        "{old}\n/{TITLE}\n    protocol: linux\n    path: boot():/df-unified/vmlinuz#{kernel}\n    module_path: boot():/df-unified/trial.img#{image}\n    cmdline: {cmd} df.unified=trial\n"
    ))
}
fn digest(path: &str) -> io::Result<String> {
    let out = Command::new("/usr/bin/b2sum")
        .env_clear()
        .arg(path)
        .output()?;
    if !out.status.success() {
        return Err(refuse("Cannot hash trial file"));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .into())
}
fn policy() -> io::Result<df_unified_auth::trial::Trial> {
    let text = fs::read_to_string("/etc/desktop-foundation/unified-boot")?;
    let t = df_unified_auth::trial::Trial::parse(&text).map_err(|_| refuse("Invalid policy"))?;
    if t.binding.matches_running_root() != Ok(true)
        || std::env::var("SUDO_UID").ok() != Some(t.binding.uid.to_string())
        || std::env::var("SUDO_USER").ok() != Some(t.user.clone())
    {
        return Err(refuse("Trial account or root mismatch"));
    }
    Ok(t)
}
fn action() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return run();
    }
    if args.len() != 1 {
        return Err(refuse("Unexpected arguments"));
    }
    if args[0] == "--menu-mode" {
        println!("{}", menu_mode(&fs::read_to_string("/boot/limine.conf")?)?);
        return Ok(());
    }
    let t = policy()?;
    match args[0].as_str() {
        "--enroll" => {
            let dir = fs::File::open(format!(
                "/var/lib/desktop-foundation/unified/{}",
                t.binding.uid
            ))?;
            df_unified_auth::provision::provision(
                &t.user,
                t.binding.uid,
                &t.volume,
                t.binding.slot,
                &dir,
            )
        }
        "--compose" => {
            let base = Path::new("/boot");
            let old = fs::read_to_string(base.join("limine.conf"))?;
            let cmd = fs::read_to_string("/proc/cmdline")?;
            let new = trial_menu(
                &old,
                cmd.trim_end(),
                &t.volume,
                &digest("/boot/df-unified/vmlinuz")?,
                &digest("/boot/df-unified/trial.img")?,
            )?;
            let check = inspect(base, new.strip_prefix(&old).unwrap_or(&new), "");
            if check.verified != 1 {
                return Err(refuse("Trial asset verification failed"));
            }
            print!("{new}");
            Ok(())
        }
        _ => Err(refuse("Unknown trial operation")),
    }
}
#[test]
fn append_only_trial() {
    let old =
        "timeout: 5\ndefault_entry: 1\n/CachyOS\n  //Linux\n    protocol: linux\n/EFI fallback\n";
    let cmd = "quiet root=/dev/mapper/luks-abc rd.luks.uuid=abc";
    let hash = "a".repeat(128);
    let render = |s: &str, c: &str| trial_menu(s, c, "abc", &hash, &hash);
    let new = render(old, cmd).unwrap();
    assert!(new.starts_with(old));
    assert_eq!(new.matches("df.unified=trial").count(), 1);
    assert!(render(&new, cmd).is_err());
    let remembered = format!("remember_last_entry: yes\n{old}");
    let separate = render(&remembered, cmd).unwrap();
    assert!(separate.starts_with(PRIVATE_MENU));
    assert!(!separate.contains("CachyOS"));
    assert_eq!(separate.matches(TITLE).count(), 1);
    assert_eq!(menu_mode(&format!("# {TITLE}\n{old}")).unwrap(), "append");
    assert!(menu_mode(&format!("remember_last_entry: no\n{remembered}")).is_err());
    assert!(menu_mode("timeout: 5").is_err());
    assert!(menu_mode(&format!("remember_last_entry: maybe\n{old}")).is_err());
    for bad in [
        "resume=foo",
        "single",
        "rd.luks.uuid=other",
        "df.unified=x",
        "root=/dev/sda",
        "\n/Bad",
    ] {
        assert!(render(old, &format!("{cmd} {bad}")).is_err());
    }
}
