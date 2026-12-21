//! The words of the status line under an agent's composer, as the Swift client writes them
//! (`apple/WheelKit/Sources/WheelKit/ContextUse.swift`, `AgentFooter.swift`,
//! `AgentCatalog.swift`, `AgentChat.swift`): the context meter's figures, the footer's
//! directory and background tasks, the agent's login and what pays for it, and the order of its
//! config controls. The `chat.footer.items` setting names the items and their order.
use wheel_proto::{AgentFooter, ConfigOption, ContextUse, TaskKind};

use crate::terminal::{Look, RgbColor, TermModel, Width};

/// One run of a zone command's line (ADR-0035): its text and what its ANSI escapes made it. `fg`
/// none keeps the zone's own text colour; `bg` none its ground.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneRun {
    pub text: String,
    pub fg: Option<RgbColor>,
    pub bg: Option<RgbColor>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// The lines a `[chat.footer]` or `[chat.header]` command printed, as runs of one style each,
/// read through the terminal emulator the terminal panes use, so every SGR form it knows (16, 256
/// and true colour, bold, italic, underline) draws as a terminal would draw it with `look`.
pub fn zone_runs(lines: &[String], look: &Look, dark: bool) -> Vec<Vec<ZoneRun>> {
    // Wide enough for every line, since the emulator wraps at its width: two cells a character
    // covers a wide one and eight a tab; the blank columns past the text are trimmed below.
    let cells = |l: &String| l.chars().map(|c| if c == '\t' { 8 } else { 2 }).sum::<usize>();
    let cols = lines.iter().map(cells).max().unwrap_or(0).clamp(1, 4000) as u16 + 1;
    let Ok(mut model) = TermModel::new("zone", cols, lines.len().max(1) as u16, look, dark) else { return Vec::new() };
    model.feed(lines.join("\r\n").as_bytes());
    let Ok(frame) = model.frame() else { return Vec::new() };
    frame.rows.iter().take(lines.len()).map(|row| {
        let mut runs: Vec<ZoneRun> = Vec::new();
        for cell in row.iter().filter(|c| c.width != Width::Spacer) {
            let (fg, bg) = if cell.inverse { (cell.bg.or(Some(frame.background)), Some(cell.fg)) } else { (Some(cell.fg), cell.bg) };
            let fg = fg.filter(|c| *c != frame.foreground);
            let text = if cell.text.is_empty() { " " } else { cell.text.as_str() };
            match runs.last_mut() {
                Some(r) if r.fg == fg && r.bg == bg && r.bold == cell.bold && r.italic == cell.italic && r.underline == cell.underline => r.text.push_str(text),
                _ => runs.push(ZoneRun { text: text.to_owned(), fg, bg, bold: cell.bold, italic: cell.italic, underline: cell.underline }),
            }
        }
        // The emulator's row runs to its width; what the command did not print is not drawn.
        while let Some(last) = runs.last_mut() {
            let kept = last.text.trim_end_matches(' ').len();
            if last.bg.is_none() && kept < last.text.len() {
                last.text.truncate(kept);
                if last.text.is_empty() {
                    runs.pop();
                    continue;
                }
            }
            break;
        }
        runs
    }).collect()
}

/// The share of the window in use as a fraction for a bar, held between 0 and 1.
pub fn fraction(context: &ContextUse) -> f32 {
    if context.size == 0 {
        return 0.;
    }
    (context.used as f64 / context.size as f64).clamp(0., 1.) as f32
}

/// What the row shows beside the bar: "37%".
pub fn short_text(context: &ContextUse) -> String {
    format!("{}%", context.percent())
}

/// The raw figures in the short units a row has room for: "74K / 200K".
pub fn raw_text(context: &ContextUse) -> String {
    format!("{} / {}", short(context.used), short(context.size))
}

/// The context ring's tooltip.
pub fn context_help(context: Option<&ContextUse>) -> String {
    context.map(help_text).unwrap_or_else(|| "The agent has not reported its context use yet".into())
}

/// The exact numbers, for the hover.
pub fn help_text(context: &ContextUse) -> String {
    format!("Context window: {} of {} tokens used ({}%)", grouped(context.used), grouped(context.size), context.percent())
}

/// The meter's tint: the accent until 75%, orange until 90%, red from there.
pub fn tint(context: &ContextUse) -> u32 {
    match context.percent() {
        0..=74 => 0x7fb89a,
        75..=89 => 0xff9f0a,
        _ => 0xff453a,
    }
}

fn short(n: u64) -> String {
    if n >= 1_000_000 {
        let s = format!("{:.1}", n as f64 / 1_000_000.);
        format!("{}M", s.strip_suffix(".0").unwrap_or(&s))
    } else if n >= 1_000 {
        format!("{}K", (n as f64 / 1_000.).round() as u64)
    } else {
        n.to_string()
    }
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `path` with the person's home folder written `~`.
pub fn with_tilde(path: &str, home: &str) -> String {
    if !home.is_empty() && (path == home || path.strip_prefix(home).is_some_and(|rest| rest.starts_with('/'))) {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_owned()
    }
}

/// The directory as the status line shows it.
pub fn shown_directory(footer: &AgentFooter) -> String {
    with_tilde(&footer.directory, &std::env::var("HOME").unwrap_or_default())
}

/// The running background tasks as the status line reads them, `1 shell · 2 agents`; none when
/// none run, so the line draws nothing at zero.
pub fn background_text(footer: &AgentFooter) -> Option<String> {
    let count = |kind: TaskKind| footer.tasks.iter().filter(|t| t.kind == kind).count();
    let (shells, agents) = (count(TaskKind::Shell), count(TaskKind::Agent));
    let mut parts = vec![];
    if shells > 0 {
        parts.push(if shells == 1 { "1 shell".to_owned() } else { format!("{shells} shells") });
    }
    if agents > 0 {
        parts.push(if agents == 1 { "1 agent".to_owned() } else { format!("{agents} agents") });
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The agent's own categories say what an option is for, so the row can order them without this
/// wheel knowing any option's name: what answers, then how hard it thinks, then what it may do
/// without asking. Anything uncategorised sorts last, in the order the agent sent it.
pub fn sorted_config(options: &[ConfigOption]) -> Vec<ConfigOption> {
    let rank = |category: Option<&str>| match category {
        Some("model") => 0,
        Some("thought_level") => 1,
        Some("mode") => 2,
        Some("model_config") => 3,
        _ => 4,
    };
    let mut indexed: Vec<(usize, &ConfigOption)> = options.iter().enumerate().collect();
    indexed.sort_by_key(|(i, o)| (rank(o.category.as_deref()), *i));
    indexed.into_iter().map(|(_, o)| o.clone()).collect()
}

/// What a control reads: the current choice's name, `On`/`Off` for a boolean, the option's name
/// for a kind this client cannot draw.
pub fn control_text(option: &ConfigOption) -> String {
    match &option.kind {
        wheel_proto::ConfigKind::Select { current, choices } => choices.iter().find(|c| &c.value == current).map(|c| c.name.clone()).unwrap_or_else(|| current.clone()),
        wheel_proto::ConfigKind::Boolean { current } => if *current { "On".into() } else { "Off".into() },
        wheel_proto::ConfigKind::Unknown => option.name.clone(),
    }
}

/// The label of the choice the option in `category` has now.
pub fn current_of(category: &str, options: &[ConfigOption]) -> Option<String> {
    let option = options.iter().find(|o| o.category.as_deref() == Some(category))?;
    match &option.kind {
        wheel_proto::ConfigKind::Select { current, choices } => Some(choices.iter().find(|c| &c.value == current).map_or_else(|| current.clone(), |c| c.name.clone())),
        _ => None,
    }
}

/// The phone's model pill (`ModelMenu.swift`): the model's name up to any parenthesis ("Sonnet 5.5
/// (1M context)" is "Sonnet 5.5"), and the effort it runs at.
pub fn model_pill(options: &[ConfigOption]) -> (Option<String>, Option<String>) {
    let name = options.iter().find(|o| is_model(o)).map(|o| model_name(o).split(" (").next().unwrap_or_default().to_owned());
    (name, current_of("thought_level", options))
}

/// A control's tooltip (`ChatView.swift`'s `ConfigControl`): the option's name and description,
/// or why it cannot be set.
pub fn control_help(option: &ConfigOption) -> String {
    match &option.kind {
        wheel_proto::ConfigKind::Select { choices, .. } if choices.is_empty() => format!("The agent offers no values for \u{201c}{}\u{201d}.", option.name),
        wheel_proto::ConfigKind::Unknown => format!("This version of Wheel can't show a \u{201c}{}\u{201d} control.", option.name),
        _ => option.description.as_ref().map(|d| format!("{}: {d}", option.name)).unwrap_or_else(|| option.name.clone()),
    }
}

/// The value a control's option has in force, as its menu names values.
pub fn control_current(option: &ConfigOption) -> String {
    match &option.kind {
        wheel_proto::ConfigKind::Select { current, .. } => current.clone(),
        wheel_proto::ConfigKind::Boolean { current } => current.to_string(),
        wheel_proto::ConfigKind::Unknown => String::new(),
    }
}

/// A control the agent takes only at a turn's start, while a turn runs: shown, not settable.
pub fn locked(option: &ConfigOption, busy: bool) -> bool {
    option.next_turn && busy
}

/// What a locked control says when the pointer rests on it.
pub fn locked_help(option: &ConfigOption) -> String {
    format!("{} can be changed when the turn ends. The agent takes it only at the start of a turn.", option.name)
}

/// Whether `option` is the model the agent runs: the one control the composer row keeps in view.
pub fn is_model(option: &ConfigOption) -> bool {
    option.category.as_deref() == Some("model")
}

/// The model chip's text: the current model's name, with a "Default (Opus 5.5)" choice read as the
/// model it resolves to, "Opus 5.5".
pub fn model_name(option: &ConfigOption) -> String {
    let text = control_text(option);
    text.strip_prefix("Default (").and_then(|rest| rest.strip_suffix(')')).map(str::to_owned).unwrap_or(text)
}

/// How the settings popover draws one control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Widget {
    /// Ordered levels (a thinking or effort level) on a track with a stop per level.
    Slider,
    /// A few choices side by side, the current one filled.
    Segments,
    /// A control the client cannot change: its value as text with a lock.
    Locked,
}

/// The widget for `option`: levels of a thought-level control are a slider, any other control
/// with choices is segments, and one with no choices to offer is read-only.
pub fn widget(option: &ConfigOption) -> Widget {
    let choices = control_choices(option).len();
    match (&option.kind, option.category.as_deref()) {
        (_, _) if choices == 0 => Widget::Locked,
        (wheel_proto::ConfigKind::Select { .. }, Some("thought_level")) if choices >= 3 => Widget::Slider,
        _ => Widget::Segments,
    }
}

/// The values a control's menu offers, (value, name); empty for one that cannot be set.
pub fn control_choices(option: &ConfigOption) -> Vec<(String, String)> {
    match &option.kind {
        wheel_proto::ConfigKind::Select { choices, .. } => choices.iter().map(|c| (c.value.clone(), c.name.clone())).collect(),
        wheel_proto::ConfigKind::Boolean { .. } => vec![("true".into(), "On".into()), ("false".into(), "Off".into())],
        wheel_proto::ConfigKind::Unknown => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wheel_proto::{ConfigChoice, ConfigKind};

    #[test]
    fn the_model_chip_reads_a_default_choice_as_the_model_it_resolves_to() {
        let select = |category: Option<&str>, current: &str, choices: &[(&str, &str)]| ConfigOption {
            id: "x".into(), name: "x".into(), description: None, category: category.map(str::to_owned), next_turn: false,
            kind: ConfigKind::Select { current: current.into(), choices: choices.iter().map(|(v, n)| ConfigChoice { value: (*v).into(), name: (*n).into(), description: None }).collect() },
        };
        let model = select(Some("model"), "default", &[("default", "Default (Opus 5.5)"), ("opus", "Opus 5.5")]);
        assert!(is_model(&model));
        assert_eq!(model_name(&model), "Opus 5.5");
        assert_eq!(model_name(&select(Some("model"), "opus", &[("default", "Default (Opus 5.5)"), ("opus", "Opus 5.5")])), "Opus 5.5");
        assert_eq!(model_pill(&[model.clone()]).0.as_deref(), Some("Opus 5.5"));
        let levels = ["low", "medium", "high"].map(|l| (l, l));
        assert_eq!(widget(&select(Some("thought_level"), "low", &levels)), Widget::Slider);
        assert_eq!(widget(&select(Some("thought_level"), "low", &levels[..2])), Widget::Segments);
        assert_eq!(widget(&select(Some("mode"), "a", &[("a", "a"), ("b", "b")])), Widget::Segments);
        assert_eq!(widget(&select(None, "workspace", &[])), Widget::Locked);
        assert!(!is_model(&select(Some("mode"), "a", &[])));
    }

    #[test]
    fn a_next_turn_control_locks_only_while_a_turn_runs() {
        let option = |next_turn| ConfigOption { id: "mode".into(), name: "Approvals".into(), description: None, category: Some("mode".into()), next_turn, kind: ConfigKind::Boolean { current: true } };
        assert!(locked(&option(true), true));
        assert!(!locked(&option(true), false));
        assert!(!locked(&option(false), true));
        assert_eq!(locked_help(&option(true)), "Approvals can be changed when the turn ends. The agent takes it only at the start of a turn.");
    }

    #[test]
    fn a_zone_line_keeps_its_colours_and_drops_the_rest_of_the_row() {
        let look = crate::terminal::Look::default();
        let lines = vec!["plain \x1b[31mred\x1b[0m \x1b[1;38;2;10;20;30mtrue\x1b[0m".to_string(), "two".to_string()];
        let runs = zone_runs(&lines, &look, true);
        assert_eq!(runs.len(), 2);
        let texts: Vec<&str> = runs[0].iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, vec!["plain ", "red", " ", "true"]);
        assert_eq!(runs[0][0].fg, None, "the default colour is the zone's own");
        assert_eq!(runs[0][1].fg, Some(look.palette(true).ansi[1]));
        assert_eq!(runs[0][3].fg, Some(RgbColor { r: 10, g: 20, b: 30 }));
        assert!(runs[0][3].bold);
        assert_eq!(runs[1].iter().map(|r| r.text.as_str()).collect::<String>(), "two");
        assert!(zone_runs(&[], &look, true).is_empty());
        // Wide characters and tabs never wrap a line into the next one.
        let wide = zone_runs(&["日本語日本語日本語日本語\tx".to_string(), "second".to_string()], &look, true);
        assert_eq!(wide[1].iter().map(|r| r.text.as_str()).collect::<String>(), "second");
        assert!(wide[0].iter().map(|r| r.text.as_str()).collect::<String>().starts_with("日本語日本語日本語日本語"));
    }

    #[test]
    fn the_context_meter_reads_as_the_swift_client_writes_it() {
        let c = ContextUse { used: 74_000, size: 200_000 };
        assert_eq!(short_text(&c), "37%");
        assert_eq!(raw_text(&c), "74K / 200K");
        assert_eq!(help_text(&c), "Context window: 74,000 of 200,000 tokens used (37%)");
        assert_eq!(raw_text(&ContextUse { used: 1_260_000, size: 1_000_000 }), "1.3M / 1M");
        assert_eq!(fraction(&ContextUse { used: 300, size: 200 }), 1.);
        assert_eq!(fraction(&ContextUse { used: 1, size: 0 }), 0.);
        assert_eq!(tint(&ContextUse { used: 74, size: 100 }), 0x7fb89a);
        assert_eq!(tint(&ContextUse { used: 75, size: 100 }), 0xff9f0a);
        assert_eq!(tint(&ContextUse { used: 90, size: 100 }), 0xff453a);
    }

    #[test]
    fn the_footer_words_follow_the_swift_client() {
        let f = AgentFooter { directory: "/Users/me/Projects/x".into(), branch: Some("main".into()), added: 12, removed: 3, home: None,
            tasks: [TaskKind::Shell, TaskKind::Agent, TaskKind::Agent].into_iter().enumerate().map(|(i, kind)| wheel_proto::BackgroundTask { id: i.to_string(), kind, ..Default::default() }).collect(), ..AgentFooter::default() };
        assert_eq!(with_tilde(&f.directory, "/Users/me"), "~/Projects/x");
        assert_eq!(with_tilde("/Users/meow/x", "/Users/me"), "/Users/meow/x");
        assert_eq!(background_text(&f).as_deref(), Some("1 shell · 2 agents"));
        assert_eq!(background_text(&AgentFooter::default()), None);
    }

    #[test]
    fn tooltips_read_as_the_swift_client_writes_them() {
        assert_eq!(context_help(None), "The agent has not reported its context use yet");
        let option = |kind| ConfigOption { id: "model".into(), name: "Model".into(), description: Some("Which model answers".into()), category: None, next_turn: false, kind };
        assert_eq!(control_help(&option(ConfigKind::Boolean { current: true })), "Model: Which model answers");
        assert_eq!(control_help(&option(ConfigKind::Select { current: "a".into(), choices: vec![] })), "The agent offers no values for \u{201c}Model\u{201d}.");
        assert_eq!(control_help(&option(ConfigKind::Unknown)), "This version of Wheel can't show a \u{201c}Model\u{201d} control.");
    }

    #[test]
    fn the_model_pill_reads_the_model_short_and_its_effort() {
        let select = |category: &str, name: &str| ConfigOption {
            id: category.into(), name: category.into(), description: None, category: Some(category.into()), next_turn: false,
            kind: ConfigKind::Select { current: "x".into(), choices: vec![ConfigChoice { value: "x".into(), name: name.into(), description: None }] },
        };
        assert_eq!(model_pill(&[select("model", "Sonnet 5.5 (1M context)"), select("thought_level", "High")]), (Some("Sonnet 5.5".into()), Some("High".into())));
        assert_eq!(model_pill(&[]), (None, None));
    }

    #[test]
    fn config_controls_sort_by_category_and_read_their_current_choice() {
        let select = |id: &str, category: Option<&str>, current: &str| ConfigOption {
            id: id.into(), name: id.into(), description: None, category: category.map(str::to_owned), next_turn: false,
            kind: ConfigKind::Select { current: current.into(), choices: vec![ConfigChoice { value: "a".into(), name: "Alpha".into(), description: None }, ConfigChoice { value: "b".into(), name: "Beta".into(), description: None }] },
        };
        let options = vec![select("extra", None, "a"), select("mode", Some("mode"), "b"), select("model", Some("model"), "a")];
        let sorted: Vec<String> = sorted_config(&options).iter().map(|o| o.id.clone()).collect();
        assert_eq!(sorted, vec!["model", "mode", "extra"]);
        assert_eq!(control_text(&options[1]), "Beta");
        assert_eq!(control_text(&ConfigOption { id: "x".into(), name: "x".into(), description: None, category: None, next_turn: false, kind: ConfigKind::Boolean { current: true } }), "On");
        assert_eq!(control_choices(&options[0]).len(), 2);
    }
}
