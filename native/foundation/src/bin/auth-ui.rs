fn main() {
    unsafe {
        libc::umask(0o077);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let allowed = matches!(args.as_slice(), [value] if matches!(value.as_str(), "greeter" | "greeter-shell"))
        || (args.as_slice() == ["publish"] && unsafe { libc::geteuid() } == 0);
    if !allowed {
        eprintln!("Unsupported authentication operation");
        std::process::exit(1);
    }
    if desktop_foundationctl::authentication_ui::run(std::path::Path::new("/"), &args).is_err() {
        eprintln!("Authentication interface unavailable; conventional login retained");
        std::process::exit(1);
    }
}
