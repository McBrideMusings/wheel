//! `chat-lines <rows.json> [--settings <settings.json>] [--busy] [--now <seconds>]`: prints the
//! lines a chat lays its rows out into, one per line: what the line is, the rows it draws, and its
//! words. Rows are the shape `clients/shared/chat-layout.json` uses; settings are an object of
//! `chat.*` keys to values, or a list of `{"key", "value"}` as wheeld lists them.

use std::collections::HashMap;
use std::process::ExitCode;

use wheel_chat::{ChatRow, chat_lines, layout::layout_from_settings};

fn settings(text: &str) -> Result<HashMap<String, String>, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let pairs: Vec<(String, String)> = match value {
        serde_json::Value::Object(map) => {
            map.into_iter().map(|(k, v)| (k, v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string()))).collect()
        }
        serde_json::Value::Array(list) => list
            .into_iter()
            .filter_map(|e| Some((e["key"].as_str()?.to_owned(), e["value"].as_str()?.to_owned())))
            .collect(),
        _ => return Err("settings are an object or a list of {key, value}".into()),
    };
    Ok(pairs.into_iter().collect())
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (mut rows_path, mut settings_path, mut busy, mut now) = (None, None, false, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--settings" => settings_path = Some(args.next().ok_or("--settings needs a file")?),
            "--busy" => busy = true,
            "--now" => now = Some(args.next().ok_or("--now needs seconds")?.parse::<f64>().map_err(|e| e.to_string())?),
            "-h" | "--help" => return Err(String::new()),
            _ if rows_path.is_none() => rows_path = Some(arg),
            _ => return Err(format!("unexpected argument {arg}")),
        }
    }
    let rows_path = rows_path.ok_or("name a rows file")?;
    let read = |path: &str| std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"));
    let rows: Vec<ChatRow> = serde_json::from_str(&read(&rows_path)?).map_err(|e| format!("{rows_path}: {e}"))?;
    let layout = layout_from_settings(match settings_path {
        Some(path) => settings(&read(&path)?).map_err(|e| format!("{path}: {e}"))?,
        None => HashMap::new(),
    });
    let now = now.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()));
    for line in chat_lines(rows, layout, busy, now) {
        let rows: Vec<String> = line.rows.iter().map(u32::to_string).collect();
        let item = serde_json::to_value(line.item).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
        println!("{item:<5} [{}] {}", rows.join(","), line.words);
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            if !message.is_empty() {
                eprintln!("chat-lines: {message}");
            }
            eprintln!("usage: chat-lines <rows.json> [--settings <settings.json>] [--busy] [--now <seconds>]");
            ExitCode::from(2)
        }
    }
}
