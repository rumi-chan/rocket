use locket_api::{Client, Error};
use serde_json::Value;
fn summary<T>(label: &str, result: locket_api::Result<T>) -> Option<T> {
    match result {
        Ok(v) => {
            println!("{label}: OK");
            Some(v)
        }
        Err(e) => {
            match e {
                Error::Server { status, .. } => println!("{label}: HTTP {status}"),
                Error::Network(_) => println!("{label}: network"),
                _ => println!("{label}: unavailable"),
            };
            None
        }
    }
}
fn fields(rows: &[Value]) {
    println!("rows={}", rows.len());
    if let Some(v) = rows.first() {
        for field in [
            "string",
            "user",
            "viewed_at",
            "reaction",
            "emoji",
            "timestamp",
            "date",
            "created_at",
            "reactions",
            "intensity",
            "user_uid",
            "uid",
        ] {
            if let Some(x) = v.get(field) {
                println!(
                    "{}: {}",
                    field,
                    match x {
                        Value::String(_) => "string",
                        Value::Number(_) => "number",
                        Value::Object(_) => "object",
                        Value::Array(_) => "array",
                        _ => "other",
                    }
                );
            }
        }
    }
}
pub async fn run(c: &Client, uid: &str) {
    if let Some(us) = summary("profile", c.fetch_users(&[uid.to_owned()]).await) {
        println!(
            "self={} username={}",
            us.iter().any(|u| u.uid == uid),
            us.iter().any(|u| u.username.is_some())
        );
    }
    let Some((page, cursor)) = summary("history", c.history_page(None, Some(uid)).await) else {
        return;
    };
    println!("count={} more={}", page.len(), cursor.is_some());
    if let Some(cursor) = cursor
        && let Some((next, _)) = summary(
            "history page 2",
            c.history_page(Some(&cursor), Some(uid)).await,
        )
    {
        println!(
            "second page={} own={} overlap={}",
            next.len(),
            next.iter().all(|m| m.user == uid),
            next.iter().any(|m| page.iter().any(|p| p.uid == m.uid))
        );
    }
    let Some(m) = page.iter().find(|m| m.user == uid) else {
        println!("no own moment");
        return;
    };
    if let Some(v) = summary("views", c.moment_views(&m.uid, None).await) {
        if let Some(rows) = v.pointer("/data/moment_views").and_then(Value::as_array) {
            fields(rows);
            println!(
                "valid timestamps={}",
                rows.iter()
                    .filter(|row| locket_api::timestamp_ms(&row["viewed_at"]).is_some())
                    .count()
            );
        } else {
            println!("unexpected views envelope");
        }
    }
    if let Some(rows) = summary("reactions", c.moment_reactions(&m.uid).await) {
        fields(&rows)
    }
}
