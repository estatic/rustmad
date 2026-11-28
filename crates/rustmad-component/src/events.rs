//! События компонента: `rustmad/<id>/events/<name>`, JSON `{"ts": "<RFC 3339>", "data": …}`.

use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

/// Предел размера события (спека §9).
pub const MAX_EVENT_BYTES: usize = 65_536;

/// Текущее время UTC в RFC 3339 с точностью до секунды: `2026-11-26T10:00:00Z`.
pub fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    rfc3339(secs)
}

/// Секунды Unix → RFC 3339 UTC (алгоритм `civil_from_days`, H. Hinnant).
pub fn rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Тело события. Больше 64 КБ — ошибка (ядро такое отбросит).
pub fn payload(data: Value) -> Result<Vec<u8>, String> {
    let body = serde_json::to_vec(&json!({"ts": now_rfc3339(), "data": data}))
        .map_err(|e| e.to_string())?;
    if body.len() > MAX_EVENT_BYTES {
        return Err(format!(
            "event is {} bytes, limit {MAX_EVENT_BYTES}",
            body.len()
        ));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    #[test]
    fn rfc3339_known_dates() {
        assert_eq!(super::rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(super::rfc3339(1_795_684_200), "2026-11-26T09:10:00Z");
    }
}
