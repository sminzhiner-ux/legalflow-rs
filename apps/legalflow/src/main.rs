mod cases;
mod notifications;
mod replay;
mod telegram;

use std::env;
use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    let option = first.as_deref().map(|s| s.to_str().unwrap_or_default());
    let rest: Vec<_> = args.collect();
    match (option, rest.as_slice()) {
        (Some("telegram-bind"), [db_flag, db, user_flag, user, chat_flag, chat])
            if db_flag == "--db" && user_flag == "--user" && chat_flag == "--chat" =>
        {
            let ids = user
                .to_str()
                .and_then(|s| s.parse::<i64>().ok())
                .zip(chat.to_str().and_then(|s| s.parse::<i64>().ok()));
            let Some((user, chat)) = ids else {
                return usage_error();
            };
            if telegram::bind(db.as_ref(), user, chat).is_err() {
                eprintln!("Не удалось подтвердить привязку.");
                return ExitCode::FAILURE;
            }
        }
        (Some("telegram-revoke"), [db_flag, db]) if db_flag == "--db" => {
            if telegram::revoke(db.as_ref()).is_err() {
                eprintln!("Не удалось отозвать привязку.");
                return ExitCode::FAILURE;
            }
        }
        (Some("telegram-access"), [db_flag, db, case_flag, card, decision])
            if db_flag == "--db" && case_flag == "--case" =>
        {
            let allowed = match decision.to_str() {
                Some("--allow") => true,
                Some("--revoke") => false,
                _ => return usage_error(),
            };
            let Some(card) = card.to_str() else {
                return usage_error();
            };
            if telegram::case_access(db.as_ref(), card, allowed).is_err() {
                eprintln!("Не удалось изменить доступ к делу.");
                return ExitCode::FAILURE;
            }
        }
        (Some("service"), [path, db_flag, db, mail_flag, mail, options @ ..])
            if db_flag == "--db" && mail_flag == "--mail-dir" =>
        {
            let controlled = match options {
                [] => false,
                [flag] if flag == "--clock-stdin" => true,
                _ => return usage_error(),
            };
            if cases::service::run(path.as_ref(), db.as_ref(), mail.as_ref(), controlled).is_err() {
                eprintln!("Не удалось запустить или продолжить учебную службу.");
                return ExitCode::FAILURE;
            }
        }
        (Some(command @ ("replay" | "calendar" | "deliver" | "case")), [path, options @ ..]) => {
            let (options, folder) = match options {
                [rest @ .., flag, dir] if command == "case" && flag == "--case-dir" => {
                    (rest, Some(std::path::Path::new(dir)))
                }
                _ => (options, None),
            };
            let (options, mail) = match options {
                [_, _, flag, dir] if command == "case" && flag == "--mail-dir" => {
                    (&options[..2], Some(std::path::Path::new(dir)))
                }
                _ => (options, None),
            };
            let (options, pages) = match options {
                [_, _, flag, dir] if command == "case" && flag == "--kad-pages" => {
                    (&options[..2], Some(cases::Pages::Local(dir.into())))
                }
                [_, _, flag] if command == "case" && flag == "--kad-live" => {
                    (&options[..2], Some(cases::Pages::Live))
                }
                _ => (options, None),
            };
            let db = match options {
                [] if matches!(command, "replay" | "calendar") => None,
                [flag, file] if flag == "--db" => Some(std::path::Path::new(file)),
                _ => return usage_error(),
            };
            let output = match (command, db) {
                ("case", Some(file)) => cases::run(path, file, pages, folder, mail),
                ("deliver", Some(file)) => telegram::run(path, file),
                _ => replay::run(path, command == "calendar", db),
            };
            let result = match output {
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
        (Some("--version" | "-V"), []) => {
            println!(
                "LegalFlow {} ({} / {})",
                env!("CARGO_PKG_VERSION"),
                env::consts::OS,
                env::consts::ARCH
            );
        }
        (None | Some("--help" | "-h"), []) => {
            println!("  service ФАЙЛ --db БАЗА --mail-dir ЯЩИК    Работать до команды stop");
            println!("  telegram-bind --db БАЗА --user ID --chat ID    Подтвердить личный чат");
            println!("  telegram-revoke --db БАЗА                       Отозвать привязку");
            println!(
                "  telegram-access --db БАЗА --case ССЫЛКА --allow|--revoke    Изменить доступ"
            );
            println!(
                "LegalFlow · локальная проверка заседания\n  replay ФАЙЛ [--db БАЗА]     Принять сведения и показать план\n  calendar ФАЙЛ [--db БАЗА]   Вывести .ics из базы или, без базы, из JSON\n  deliver ФАЙЛ --db БАЗА      Передать итог в имитацию Telegram\n  case ФАЙЛ --db БАЗА         Добавить дело или проверить учебный источник\n    --kad-pages ПАПКА         Читать учебные HTML-страницы через Chromium\n    --kad-live                Открыть публичную карточку КАД через Chromium\n    --mail-dir ПАПКА         Прочитать учебный ящик или повторить получение PDF\n    --case-dir ПАПКА          Связать папку дела для сохранения PDF\n  --version                   Показать версию и платформу"
            );
        }
        _ => return usage_error(),
    }
    ExitCode::SUCCESS
}

fn usage_error() -> ExitCode {
    eprintln!("Список команд доступен по --help.");
    ExitCode::from(2)
}
