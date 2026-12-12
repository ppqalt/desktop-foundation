fn main() {
    unsafe {
        libc::umask(0o077);
    }
    if let Err(error) = desktop_foundationctl::maintenance::privileged(
        &std::env::args().skip(1).collect::<Vec<_>>(),
    ) {
        eprintln!("System maintenance: {error}");
        std::process::exit(1);
    }
}
