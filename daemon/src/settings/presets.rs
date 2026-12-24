//! Presets: a named copy of one area's settings, kept as `[presets.<area>.<name>]` in the
//! machine-wide `wheel.toml` and written the way the settings themselves are. Using one writes its
//! values into the machine file, so nothing records which is in use: a preset is current when the
//! values in force there match it.

use wheel_proto::{PresetAction, PresetArea, PresetInfo};

use super::*;

/// The chat's text and look keys; `code.*` goes with them.
const CHAT: [&str; 14] = [
    "chat.font.family",
    "chat.font.size",
    "chat.line_height",
    "chat.paragraph_spacing",
    "chat.bold.weight",
    "chat.bold.color",
    "chat.text.color",
    "chat.limit_width",
    "chat.message.style",
    "chat.message.align",
    "chat.density",
    "chat.quote.style",
    "chat.list.spacing",
    "chat.list.bullet",
];

const AREAS: [PresetArea; 3] = [PresetArea::Terminal, PresetArea::Chat, PresetArea::Interface];

fn area_name(area: PresetArea) -> &'static str {
    match area {
        PresetArea::Terminal => "terminal",
        PresetArea::Chat => "chat",
        PresetArea::Interface => "interface",
    }
}

fn keys(area: PresetArea) -> impl Iterator<Item = &'static Key> {
    KEYS.iter().filter(move |k| match area {
        PresetArea::Terminal => k.id.starts_with("terminal.") && k.id != SHELL,
        PresetArea::Chat => k.id.starts_with("code.") || CHAT.contains(&k.id),
        PresetArea::Interface => k.id.starts_with("interface."),
    })
}

/// The values `sets` puts in force for `area`, a key it leaves out at its default.
fn values<'a>(area: PresetArea, sets: &'a BTreeMap<&'static str, String>) -> impl Iterator<Item = (&'static Key, &'a str)> {
    keys(area).map(move |k| (k, sets.get(k.id).map_or(k.default, String::as_str)))
}

/// The machine file's `[presets]` as tables, empty when the file has none.
fn saved(path: &Path) -> Result<toml::Table, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(toml::Table::new()),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    let mut table: toml::Table = toml::from_str(&text).map_err(|e| format!("{} is not valid TOML: {e}", path.display()))?;
    Ok(match table.remove("presets") {
        Some(toml::Value::Table(presets)) => presets,
        _ => toml::Table::new(),
    })
}

fn presets_in(path: &Path) -> Result<Vec<PresetInfo>, String> {
    let saved = saved(path)?;
    let machine = file(path);
    let mut out = Vec::new();
    for area in AREAS {
        let Some(named) = saved.get(area_name(area)).and_then(toml::Value::as_table) else {
            continue;
        };
        for (name, preset) in named.iter().filter_map(|(n, v)| Some((n, v.as_table()?))) {
            let preset = read(preset, path);
            let current = values(area, &preset.sets).map(|(_, v)| v).eq(values(area, &machine.sets).map(|(_, v)| v));
            out.push(PresetInfo { area, name: name.clone(), current });
        }
    }
    Ok(out)
}

impl AppState {
    /// List, save, use or remove a preset, and give back every preset there then is.
    pub(crate) fn preset(&self, action: PresetAction, area: Option<PresetArea>, name: &str) -> Result<Vec<PresetInfo>, String> {
        let path = self.machine_file();
        if action == PresetAction::Ls {
            return presets_in(&path);
        }
        let area = area.ok_or("name the preset's area: terminal, chat or interface")?;
        let name = Accepts::Name.take(name)?;
        if name.is_empty() {
            return Err("name the preset".into());
        }
        let missing = || format!("no {} preset named {name}", area_name(area));
        {
            let _one = self.settings_write.lock().unwrap();
            match action {
                PresetAction::Ls => {}
                PresetAction::Save => {
                    let machine = file(&path);
                    let mut preset = toml_edit::Table::new();
                    for (k, value) in values(area, &machine.sets) {
                        put(&mut preset, k.id, k.accepts.toml(value))?;
                    }
                    rewrite(&path, None, "presets", |doc| {
                        let mut table: &mut dyn toml_edit::TableLike = doc.as_table_mut();
                        for part in ["presets", area_name(area)] {
                            if table.get(part).is_none() {
                                let mut new = toml_edit::Table::new();
                                new.set_implicit(true);
                                table.insert(part, toml_edit::Item::Table(new));
                            }
                            table = table.get_mut(part).and_then(|i| i.as_table_like_mut()).ok_or_else(|| format!("{part} in this wheel.toml is not a table"))?;
                        }
                        table.insert(&name, toml_edit::Item::Table(preset));
                        Ok(true)
                    })?;
                }
                PresetAction::Use => {
                    let saved = saved(&path)?;
                    let preset = saved.get(area_name(area)).and_then(|a| a.get(&name)).and_then(toml::Value::as_table).ok_or_else(missing)?;
                    let preset = read(preset, &path);
                    rewrite(&path, None, "presets", |doc| {
                        for k in keys(area) {
                            match preset.sets.get(k.id) {
                                Some(value) => put(doc.as_table_mut(), k.id, k.accepts.toml(value))?,
                                None => {
                                    unput(doc.as_table_mut(), k.id);
                                }
                            }
                        }
                        Ok(true)
                    })?;
                }
                PresetAction::Rm => {
                    let removed = path.exists()
                        && rewrite(&path, None, "presets", |doc| Ok(unput_path(doc.as_table_mut(), &["presets", area_name(area), &name])))?;
                    if !removed {
                        return Err(missing());
                    }
                }
            }
        }
        tracing::info!(?action, area = area_name(area), %name, path = %path.display(), "preset");
        presets_in(&path)
    }
}
