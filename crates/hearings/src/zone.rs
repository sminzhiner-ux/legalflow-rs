//! Пояс суда подтверждён источником. Название города в адресе, время
//! публикации и часовой пояс компьютера не служат основанием для пересчёта.
use chrono::{NaiveDateTime, Offset, TimeZone};
use chrono_tz::Tz;

fn offset(zone: &str, local: NaiveDateTime) -> Option<i32> {
    let zone = zone.parse::<Tz>().ok()?;
    let time = zone.from_local_datetime(&local).single()?;
    Some(time.offset().fix().local_minus_utc())
}

/// Для записи «МСК+1» проверяем смещение на дату заседания. Не приписываем
/// суду конкретный город по одному смещению.
pub fn act_zone(local: NaiveDateTime, text: Option<&str>, court: Option<&str>) -> Option<String> {
    let explicit = match text {
        None | Some("Местное без уточнения пояса") => {
            let name = court?;
            offset(name, local)?;
            return Some(name.to_owned());
        }
        Some("Москва") => "Europe/Moscow".to_owned(),
        Some("Самара") => "Europe/Samara".to_owned(),
        Some("Тюмень") => "Asia/Yekaterinburg".to_owned(),
        Some("Иркутск") => "Asia/Irkutsk".to_owned(),
        Some(zone) => {
            let delta: i32 = zone.strip_prefix("МСК")?.parse().ok()?;
            if !(-9..=9).contains(&delta) {
                return None;
            }
            let seconds = offset("Europe/Moscow", local)? + delta * 3600;
            if seconds % 3600 != 0 {
                return None;
            }
            // В обозначениях Etc/GMT знак обратный смещению от UTC.
            format!("Etc/GMT{:+}", -seconds / 3600)
        }
    };
    let expected = offset(&explicit, local)?;
    match court {
        Some(name) if offset(name, local)? != expected => None,
        Some(name) => Some(name.to_owned()),
        None => Some(explicit),
    }
}
