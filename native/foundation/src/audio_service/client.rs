use crate::{Result, invalid};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    time::Duration,
};

pub fn path() -> Result<PathBuf> {
    Ok(crate::state::xdg("XDG_RUNTIME_DIR", ".runtime")?.join("desktop-foundation-audio.sock"))
}
pub fn connect() -> Result<UnixStream> {
    connect_at(&path()?)
}

pub fn send(value: &Value) -> Result<()> {
    let mut stream = connect()?;
    serde_json::to_writer(&mut stream, value)?;
    stream.write_all(b"\n")?;
    Ok(())
}
pub fn request(value: &Value) -> Result<Value> {
    let mut stream = connect()?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    serde_json::to_writer(&mut stream, value)?;
    stream.write_all(b"\n")?;
    read(&mut BufReader::new(stream))
}
pub fn read(reader: &mut impl BufRead) -> Result<Value> {
    let mut bytes = Vec::new();
    std::io::Read::take(reader, 1024 * 1024 + 1).read_until(b'\n', &mut bytes)?;
    if bytes.len() > 1024 * 1024 || bytes.last() != Some(&b'\n') {
        return Err(invalid("Audio response is incomplete or too large"));
    }
    let value: Value = serde_json::from_slice(&bytes)?;
    if let Some(error) = value["error"].as_str() {
        return Err(invalid(error));
    }
    Ok(value)
}
pub fn subscribe() -> Result<UnixStream> {
    let mut stream = connect()?;
    stream.set_read_timeout(None)?;
    stream.write_all(b"{\"op\":\"subscribe\"}\n")?;
    Ok(stream)
}

pub(super) fn connect_at(path: &Path) -> Result<UnixStream> {
    let metadata = std::fs::symlink_metadata(path)?;
    // SAFETY: geteuid has no arguments or retained pointers.
    let uid = unsafe { libc::geteuid() };
    if !metadata.file_type().is_socket() || metadata.uid() != uid {
        return Err(invalid("Audio socket is not owned"));
    }
    // A full listener backlog must fail promptly rather than stall a volume key.
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: all-zero sockaddr_un is a valid initialized address buffer.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() >= address.sun_path.len() {
        return Err(invalid("Audio socket path is too long"));
    }
    address.sun_family = libc::AF_UNIX as _;
    for (out, byte) in address.sun_path.iter_mut().zip(bytes) {
        *out = *byte as _;
    }
    // SAFETY: socket creates a fresh descriptor with no borrowed pointers.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: successful socket returned a new owned descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: address is initialized and has the supplied allocation length.
    if unsafe {
        libc::connect(
            fd.as_raw_fd(),
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as _,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    let stream = UnixStream::from(fd);
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(50)))?;
    stream.set_write_timeout(Some(Duration::from_millis(50)))?;
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: credentials is writable and size describes its exact allocation.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut size,
        )
    };
    if result != 0 || size as usize != std::mem::size_of::<libc::ucred>() || credentials.uid != uid
    {
        return Err(invalid("Audio peer is not its owner"));
    }
    Ok(stream)
}
