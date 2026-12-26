//! На отдельном томе только сокет. Браузер не получает путь к источнику,
//! настройки службы, права Telegram или каталог с документами.
use crate::browser;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

const INPUT: usize = 1024 * 1024;
const OUTPUT: usize = 8 * INPUT;

fn deadline(end: Instant) -> io::Result<Duration> {
    end.checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| ErrorKind::TimedOut.into())
}

fn send(mut stream: &UnixStream, data: &[u8], end: Instant) -> io::Result<()> {
    let mut left = data;
    while !left.is_empty() {
        stream.set_write_timeout(Some(deadline(end)?))?;
        let written = stream.write(left)?;
        if written == 0 {
            return Err(ErrorKind::WriteZero.into());
        }
        left = &left[written..];
    }
    Ok(())
}

fn receive(mut stream: &UnixStream, limit: usize, end: Instant) -> io::Result<Vec<u8>> {
    let mut result = Vec::new();
    let mut buf = [0; 8192];
    loop {
        stream.set_read_timeout(Some(deadline(end)?))?;
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Ok(result);
        }
        if result.len() + n > limit {
            return Err(ErrorKind::InvalidData.into());
        }
        result.extend_from_slice(&buf[..n]);
    }
}

fn check(path: &Path) -> io::Result<()> {
    if path.is_absolute() && path.symlink_metadata()?.file_type().is_socket() {
        Ok(())
    } else {
        Err(ErrorKind::InvalidInput.into())
    }
}

pub(crate) fn render(socket: &Path, html: &str, challenge: bool) -> io::Result<String> {
    if html.len() > INPUT {
        return Err(ErrorKind::InvalidData.into());
    }
    check(socket)?;
    let end = Instant::now() + Duration::from_secs(55);
    let stream = UnixStream::connect(socket)?;
    send(&stream, &[u8::from(challenge)], end)?;
    send(&stream, html.as_bytes(), end)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    String::from_utf8(receive(&stream, OUTPUT, end)?).map_err(|_| ErrorKind::InvalidData.into())
}

fn handle(stream: UnixStream) -> io::Result<()> {
    let end = Instant::now() + Duration::from_secs(5);
    let data = receive(&stream, INPUT + 1, end)?;
    let Some((&mode, input)) = data.split_first() else {
        return Err(ErrorKind::InvalidInput.into());
    };
    if mode > 1 {
        return Err(ErrorKind::InvalidInput.into());
    }
    let html = std::str::from_utf8(input).map_err(|_| ErrorKind::InvalidData)?;
    let dump = browser::render(html, mode == 1)?;
    send(
        &stream,
        dump.as_bytes(),
        Instant::now() + Duration::from_secs(5),
    )
}

pub fn serve(socket: &Path) -> io::Result<()> {
    if !socket.is_absolute() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(socket.with_extension("lock"))?;
    lock.try_lock()?;
    match socket.symlink_metadata() {
        Ok(_) => {
            check(socket)?;
            fs::remove_file(socket)?;
        }
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
    for incoming in listener.incoming() {
        if handle(incoming?).is_err() {
            eprintln!("Не удалось обработать задание Chromium.");
        }
    }
    Ok(())
}
