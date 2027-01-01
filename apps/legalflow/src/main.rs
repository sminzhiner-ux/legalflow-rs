mod ai;
mod archive;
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
        (Some("archive"), args) => {
            let (output, complete) = match archive::run(args) {
                Ok(value) => value,
                Err(message) => {
                    eprintln!("{message}");
                    return ExitCode::FAILURE;
                }
            };
            if io::stdout().lock().write_all(&output).is_err() {
                eprintln!("Не удалось записать опись.");
                return ExitCode::FAILURE;
            }
            if !complete {
                if matches!(args.first(), Some(a) if a == "inbox") {
                    eprintln!("Входящие проверены не полностью. Сверьте предупреждения в отчёте.");
                } else {
                    eprintln!("Проверка оригиналов выявила расхождения. Сверьте отчёт.");
                }
                return ExitCode::FAILURE;
            }
        }
        (Some("trial-originals"), [flag, db, folder, root])
            if flag == "--db" && folder == "--case-dir" =>
        {
            let Ok(count) = cases::trial_originals(db.as_ref(), root.as_ref()) else {
                eprintln!("Сверьте копию базы и все оригиналы учебного дела.");
                return ExitCode::FAILURE;
            };
            println!("{}", serde_json::json!(count));
        }
        (Some("service-info"), [flag, db]) if flag == "--db" => {
            let Ok(info) = cases::service::information(db.as_ref()) else {
                eprintln!("Не удалось проверить состояние службы.");
                return ExitCode::FAILURE;
            };
            println!("{info}");
        }
        (Some("ai-report"), [flag, db]) if flag == "--db" => {
            let Some(output) = ai::registry::report(db.as_ref()) else {
                eprintln!("Проверьте базу и журнал заданий ИИ.");
                return ExitCode::FAILURE;
            };
            println!("{output}");
        }
        (Some("ai-access"), [key, items @ ..]) => {
            let documents: Vec<_> = items
                .iter()
                .map(|value| value.to_string_lossy().into_owned())
                .collect();
            let Some(output) = key
                .to_str()
                .and_then(|s| ai::access::preview(s, &documents))
            else {
                eprintln!("Проверьте настройки, разрешения ИИ и обозначение производства.");
                return ExitCode::FAILURE;
            };
            println!("{output}");
        }
        (Some("ai-info"), [file]) | (Some("ai-test"), [file, _]) => {
            let code = rest.get(1).map(|s| s.to_str().unwrap_or_default());
            let Some(output) = ai::inspect(file.as_ref(), code) else {
                eprintln!("Проверьте настройки ИИ и код выбранного подключения.");
                return ExitCode::FAILURE;
            };
            println!("{output}");
        }
        #[cfg(unix)]
        (Some("kad-render"), []) => {
            let socket = std::path::Path::new("/run/kad/render.sock");
            if legalflow_kad::isolated::serve(socket).is_err() {
                eprintln!("Проверьте отдельный том браузера.");
                return ExitCode::FAILURE;
            }
        }
        (Some("service"), [path, db_flag, db, mail_flag, mail, options @ ..])
            if db_flag == "--db" && mail_flag == "--mail-dir" =>
        {
            let controlled = matches!(options, [clock, ..] if clock == "--clock-stdin");
            let options = if controlled { &options[1..] } else { options };
            let bot = match options {
                [] => None,
                [flag, policy] if !controlled && flag == "--telegram" => {
                    Some((policy.as_ref(), None))
                }
                [flag, policy, port] if flag == "--telegram-mock" => {
                    let Some(port) = port.to_str().and_then(|s| s.parse::<u16>().ok()) else {
                        return usage_error();
                    };
                    Some((policy.as_ref(), Some(port)))
                }
                _ => return usage_error(),
            };
            let paths = (path.as_ref(), db.as_ref(), mail.as_ref());
            if cases::service::run(paths, controlled, bot).is_err() {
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
            println!("  archive scan КОРЕНЬ ОБЛАСТЬ.json [--find СЛОВА]  Прочитать архив дел");
            println!("  archive plan КОРЕНЬ ДЕЛА.json --db ИНДЕКС   Проверить будущие пути");
            println!("  archive create КОРЕНЬ ДЕЛА.json --db ИНДЕКС --approve КОД   Создать");
            println!("  archive open КОРЕНЬ ДЕЛА.json --db ИНДЕКС ПОРУЧЕНИЕ.json [--approve КОД]");
            println!(
                "  archive inbox КОРЕНЬ ДЕЛА.json --db ИНДЕКС [--client ИМЯ | --case ID] [--find СЛОВА]"
            );
            println!("  archive receive КОРЕНЬ ДЕЛА.json --db ИНДЕКС --originals ПАПКА БЛАНК.json");
            println!("  archive links КОРЕНЬ ДЕЛА.json --db ИНДЕКС [--apply СВЯЗЬ.json]");
            println!("  archive attach КОРЕНЬ ОБЛАСТЬ.json --db ИНДЕКС  Сохранить первую опись");
            println!("  archive sync КОРЕНЬ ОБЛАСТЬ.json --db ИНДЕКС    Сверить изменения");
            println!("  archive status --db ИНДЕКС   Узнать время последней успешной сверки");
            println!("  archive overview КОРЕНЬ ОБЛАСТЬ.json --db ИНДЕКС --out Обзор.html");
            println!(
                "  archive card КОРЕНЬ ДЕЛА.json --db ИНДЕКС (--case ЗАПИСЬ | --client ИМЯ) [--publish]"
            );
            println!("  archive verify --db ИНДЕКС --originals ПАПКА");
            println!(
                "  archive recover --db ИНДЕКС --originals ПАПКА --receipt НОМЕР --into КОПИЯ (--file ИМЯ | --all)"
            );
            println!("  trial-originals --db БАЗА --case-dir ПАПКА  Проверить копию актов");
            println!(
                "  service-info --db БАЗА  Пауза КАД, позиция чата, очередь и спорные передачи"
            );
            println!("  ai-info ФАЙЛ      Показать маршрут и код проверки без обращения к модели");
            println!("  ai-report --db БАЗА  Сведения о заданиях и расходе без текстов");
            println!("  ai-access ПРОИЗВОДСТВО [SHA256 ...]  Проверить разрешения на ИИ");
            println!("    Обозначение производства возьмите из поля link после Card/");
            println!("  ai-test ФАЙЛ КОД  Запросить .ics на встроенном учебном примере");
            println!("  service ФАЙЛ --db БАЗА --mail-dir ЯЩИК    Работать до команды stop");
            println!("    --telegram ПРАВА    Только после передачи бота владельцем");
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
