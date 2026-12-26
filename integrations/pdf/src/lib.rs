//! Адаптер принимает только байты уже проверенного оригинала. Имена дел,
//! путь к оригиналу и предполагаемое время в дочерние процессы не попадают.
use legalflow_matching::pdf::Text;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const UNAVAILABLE: &str = "Не удалось запустить чтение PDF. Проверьте Poppler и Python.";
const FAILED: &str = "Не удалось разобрать PDF. Сверьте оригинал.";
const LIMIT: u64 = 4 * 1024 * 1024;

fn program(name: &str, linux: &str) -> io::Result<PathBuf> {
    let path = std::env::var_os(name)
        .map(PathBuf::from)
        .or_else(|| cfg!(target_os = "linux").then(|| PathBuf::from(linux)));
    path.filter(|p| p.is_absolute() && p.is_file())
        .ok_or(io::ErrorKind::NotFound.into())
}

// Оба процесса запускаем непосредственно, без оболочки. Временная папка
// содержит только неизменяемый код из выпуска, весь ввод идёт через stdin.
fn run(dir: &Path, program: PathBuf, args: &[&str], input: &[u8]) -> io::Result<Vec<u8>> {
    let mut command = Command::new(program);
    command
        .env_clear()
        .current_dir(dir)
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .env("TMP", dir)
        .env("TEMP", dir)
        .args(args)
        .stderr(Stdio::null())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
    }
    let mut child = command.spawn()?;
    let mut writer = child.stdin.take().expect("stdin");
    let reader = child.stdout.take().expect("stdout");
    let mut bytes = Vec::new();
    let start = Instant::now();
    thread::scope(|scope| -> io::Result<()> {
        let send = scope.spawn(move || writer.write_all(input));
        let receive = scope.spawn(|| reader.take(LIMIT + 1).read_to_end(&mut bytes));
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if start.elapsed() < Duration::from_secs(20) => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(io::ErrorKind::TimedOut.into());
                }
            }
        };
        send.join().map_err(|_| io::ErrorKind::BrokenPipe)??;
        let size = receive.join().map_err(|_| io::ErrorKind::BrokenPipe)??;
        if !status.success() || size as u64 > LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    })?;
    Ok(bytes)
}

pub struct Sections {
    pub header: Text,
    pub pages: Vec<(u32, String)>,
}

type Extracted = (Vec<String>, bool, Vec<(u32, String)>);

fn extract(data: &[u8], first: Option<&mut dyn FnMut(Sections)>) -> io::Result<Text> {
    let poppler = program("LEGALFLOW_PDFTOTEXT", "/usr/bin/pdftotext")?;
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let work = builder.prefix("legalflow-pdf-").tempdir()?;
    let dir = work.path();
    let args = ["-layout", "-enc", "UTF-8", "-", "-"];
    let raw = run(dir, poppler, &args, data)?;
    let pages = std::str::from_utf8(&raw).map_err(|_| io::ErrorKind::InvalidData)?;
    if pages
        .strip_suffix('\u{c}')
        .unwrap_or(pages)
        .split('\u{c}')
        .any(|p| p.trim().is_empty())
    {
        return Ok(Text {
            warning: Some("В PDF есть страница без текста. Откройте оригинал.".into()),
            ..Text::default()
        });
    }
    let python = program("LEGALFLOW_PYTHON", "/usr/bin/python3")?;
    for (file, source) in [
        ("__main__.py", include_str!("../reader/__main__.py")),
        ("boundaries.py", include_str!("../reader/boundaries.py")),
        ("recognition.py", include_str!("../reader/recognition.py")),
        ("language.py", include_str!("../reader/language.py")),
        ("orders.py", include_str!("../reader/orders.py")),
        ("instructions.py", include_str!("../reader/instructions.py")),
        ("timing.py", include_str!("../reader/timing.py")),
    ] {
        fs::write(dir.join(file), source)?;
    }
    if let Some(first) = first {
        let args = ["-I", "-B", "-S", "-X", "utf8", ".", "--sections"];
        if let Ok(json) = run(dir, python.clone(), &args, &raw)
            && let Ok((numbers, separate, pages)) = serde_json::from_slice::<Extracted>(&json)
        {
            first(Sections {
                header: Text {
                    numbers,
                    separate,
                    ..Text::default()
                },
                pages,
            });
        }
    }
    let json = run(dir, python, &["-I", "-B", "-S", "-X", "utf8", "."], &raw)?;
    Ok(serde_json::from_slice(&json)?)
}

pub fn read(data: &[u8]) -> Result<Text, &'static str> {
    read_with(data, None)
}

pub fn read_with(
    data: &[u8],
    first: Option<&mut dyn FnMut(Sections)>,
) -> Result<Text, &'static str> {
    extract(data, first).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied => UNAVAILABLE,
        io::ErrorKind::TimedOut => "Истекло время чтения PDF. Сверьте оригинал.",
        _ => FAILED,
    })
}
