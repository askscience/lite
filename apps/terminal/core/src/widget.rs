//! The Command widget's data (LiteAura's `web/widget.js`): the commands kept
//! in the widget's `config.commands` (`[{ label, command, enter }]`), and the
//! last run the window writes for it.

use serde_json::{json, Value};

/// Commands per widget.
pub const MAX_COMMANDS: usize = 12;

/// One command button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    /// The name on the button; empty shows the command itself.
    pub label: String,
    pub command: String,
    /// Press Enter after typing it (else it is only typed, for review).
    pub enter: bool,
}

impl Command {
    /// What the button shows.
    pub fn shown(&self) -> &str {
        if self.label.is_empty() {
            &self.command
        } else {
            &self.label
        }
    }
}

/// The stored commands, cleaned: a command, a label, Enter or not; at most
/// [`MAX_COMMANDS`].
pub fn commands_of(config: &Value) -> Vec<Command> {
    let Some(list) = config.get("commands").and_then(Value::as_array) else { return Vec::new() };
    list.iter()
        .filter_map(|c| {
            let command = c.get("command")?.as_str()?.trim();
            if command.is_empty() {
                return None;
            }
            let label = c.get("label").and_then(Value::as_str).unwrap_or("").trim();
            Some(Command { label: label.to_string(), command: command.to_string(), enter: c.get("enter").and_then(Value::as_bool) != Some(false) })
        })
        .take(MAX_COMMANDS)
        .collect()
}

/// `config` with its commands replaced by `list`.
pub fn with_commands(config: &Value, list: &[Command]) -> Value {
    let mut out = if config.is_object() { config.clone() } else { json!({}) };
    let cmds: Vec<Value> = list.iter().take(MAX_COMMANDS).map(|c| json!({ "label": c.label, "command": c.command, "enter": c.enter })).collect();
    out["commands"] = Value::Array(cmds);
    out
}

/// Applies an edit from the window's form: a new command (`index` `None`),
/// a changed one, or a removed one (an empty command). A label equal to the
/// command is dropped, as in LiteAura.
pub fn edit(list: &mut Vec<Command>, index: Option<usize>, command: &str, label: &str, enter: bool) {
    let command = command.trim();
    let label = label.trim();
    let label = if label == command { "" } else { label };
    match index {
        Some(i) if i < list.len() => {
            if command.is_empty() {
                list.remove(i);
            } else {
                list[i] = Command { label: label.to_string(), command: command.to_string(), enter };
            }
        }
        _ => {
            if !command.is_empty() && list.len() < MAX_COMMANDS {
                list.push(Command { label: label.to_string(), command: command.to_string(), enter });
            }
        }
    }
}

/// Moves command `i` one place up.
pub fn move_up(list: &mut [Command], i: usize) {
    if i > 0 && i < list.len() {
        list.swap(i - 1, i);
    }
}

/// The last run shown by the widget.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LastRun {
    pub command: String,
    pub output: String,
    pub running: bool,
    /// Unix seconds.
    pub at: u64,
}

impl LastRun {
    pub fn parse(text: &str) -> Option<LastRun> {
        let v: Value = serde_json::from_str(text).ok()?;
        Some(LastRun {
            command: v.get("command")?.as_str()?.to_string(),
            output: v.get("output").and_then(Value::as_str).unwrap_or("").to_string(),
            running: v.get("running").and_then(Value::as_bool).unwrap_or(false),
            at: v.get("at").and_then(Value::as_u64).unwrap_or(0),
        })
    }

    pub fn to_json(&self) -> String {
        json!({ "command": self.command, "output": self.output, "running": self.running, "at": self.at }).to_string()
    }

    /// The last line with text (the 4x2 widget's one line).
    pub fn tail(&self) -> &str {
        self.output.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("")
    }
}

/// `HH:MM` in local time for Unix seconds (empty for 0).
pub fn local_hhmm(secs: u64) -> String {
    if secs == 0 {
        return String::new();
    }
    let t = secs as libc::time_t;
    // SAFETY: localtime_r fills the zeroed struct it is given.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return String::new();
    }
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_cleaned() {
        let cfg = json!({ "commands": [
            { "command": " ls -l ", "label": "List" },
            { "command": "  " },
            { "label": "no command" },
            { "command": "top", "enter": false },
            42
        ] });
        let l = commands_of(&cfg);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0], Command { label: "List".into(), command: "ls -l".into(), enter: true });
        assert_eq!(l[1].shown(), "top");
        assert!(!l[1].enter);
        assert!(commands_of(&json!({})).is_empty());
        let many = json!({ "commands": (0..20).map(|i| json!({ "command": format!("echo {i}") })).collect::<Vec<_>>() });
        assert_eq!(commands_of(&many).len(), MAX_COMMANDS);
    }

    #[test]
    fn edits_add_change_and_remove() {
        let mut l = Vec::new();
        edit(&mut l, None, "df -h", "df -h", true);
        assert_eq!(l[0].label, "");
        edit(&mut l, None, "uptime", "Up", false);
        edit(&mut l, Some(0), "df -h /", "Disk", true);
        assert_eq!(l[0].shown(), "Disk");
        move_up(&mut l, 1);
        assert_eq!(l[0].command, "uptime");
        edit(&mut l, Some(0), "", "", true);
        assert_eq!(l.len(), 1);
        let cfg = with_commands(&json!({ "other": 1 }), &l);
        assert_eq!(cfg["other"], 1);
        assert_eq!(commands_of(&cfg), l);
    }

    #[test]
    fn last_run_round_trips() {
        let r = LastRun { command: "ls".into(), output: "a\nb\n\n".into(), running: false, at: 7 };
        assert_eq!(LastRun::parse(&r.to_json()), Some(r.clone()));
        assert_eq!(r.tail(), "b");
        assert!(LastRun::parse("{}").is_none());
        assert_eq!(local_hhmm(0), "");
        assert_eq!(local_hhmm(1_700_000_000).len(), 5);
    }
}
