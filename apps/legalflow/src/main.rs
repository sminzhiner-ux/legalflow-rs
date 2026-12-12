mod replay;

use std::env;
use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    let option = first.as_deref().map(|s| s.to_str().unwrap_or_default());
    match (option, args.next(), args.next()) {
        (Some(command @ ("replay" | "calendar")), Some(path), None) => {
            let result = match replay::run(&path, command == "calendar") {
                Ok(output) => output,
                Err(message) => {
                    eprintln!("{message}");
                    return ExitCode::FAILURE;
                }
            };
            if io::stdout().lock().write_all(result.as_bytes()).is_err() {
                eprintln!("Не удалось записать результат.");
                return ExitCode::FAILURE;
            }
        }
        (Some("--version" | "-V"), None, None) => {
            println!(
                "LegalFlow {} ({} / {})",
                env!("CARGO_PKG_VERSION"),
                env::consts::OS,
                env::consts::ARCH
            );
        }
        (None | Some("--help" | "-h"), None, None) => {
            println!(
                "LegalFlow · локальная проверка заседания\n  replay ФАЙЛ     Показать изменения и план по JSON\n  calendar ФАЙЛ   Вывести актуальный .ics по JSON\n  --version       Показать версию и платформу"
            );
        }
        _ => {
            eprintln!("Список команд доступен по --help.");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
