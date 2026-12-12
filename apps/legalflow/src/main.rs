use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    let option = first.as_deref().map(|s| s.to_str().unwrap_or_default());
    match (option, args.next()) {
        (Some("--version" | "-V"), None) => {
            println!(
                "LegalFlow {} ({} / {})",
                env!("CARGO_PKG_VERSION"),
                env::consts::OS,
                env::consts::ARCH
            );
        }
        (None | Some("--help" | "-h"), None) => {
            println!("LegalFlow · начальная сборка\n  --version   Показать версию и платформу");
        }
        _ => {
            eprintln!("Допустимые параметры — --help и --version");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
