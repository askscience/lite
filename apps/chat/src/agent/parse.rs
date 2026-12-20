//! Tool calls a model writes in its text instead of as native function calls
//! (LiteAura's protocol, `agent_tools.rs`): `{"action": name, "params": {...}}`
//! (or `"tool"`), Hermes/Qwen `{"name", "arguments"}`, DeepSeek's DSML markup,
//! `<invoke name=...><parameter name=...>`, `<tool_call>...</tool_call>` and
//! Qwen's `<function=x><parameter=k>v</parameter></function>`.

use serde_json::{json, Value};

/// One call read from text, and the byte range of a JSON call in the text
/// (`None` for markup), so it can be cut out of the visible reply.
#[derive(Clone, Debug, PartialEq)]
pub struct TextCall {
    pub name: String,
    pub args: Value,
    pub span: Option<(usize, usize)>,
}

/// Every call in `text`, in order: JSON objects first, then markup.
pub fn parse_calls(text: &str) -> Vec<TextCall> {
    let mut calls = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find('{') {
        let start = from + i;
        let Some(end) = find_json_end(&text[start..]) else { break };
        let slice = &text[start..start + end + 1];
        let parsed = serde_json::from_str::<Value>(slice).or_else(|_| serde_json::from_str::<Value>(&repair_json(slice)));
        let mut matched = false;
        if let Ok(v) = parsed {
            if let Some(name) = v.get("action").or_else(|| v.get("tool")).and_then(Value::as_str) {
                let args = v.get("params").or_else(|| v.get("arguments")).cloned().unwrap_or_else(|| json!({}));
                calls.push(TextCall { name: name.to_string(), args: object(args), span: Some((start, start + end + 1)) });
                matched = true;
            } else if let (Some(name), Some(args)) = (v.get("name").and_then(Value::as_str), v.get("arguments")) {
                calls.push(TextCall { name: name.to_string(), args: object(args.clone()), span: Some((start, start + end + 1)) });
                matched = true;
            }
        }
        // A call's own braces are skipped; other JSON may hold calls inside.
        from = if matched { start + end + 1 } else { start + 1 };
    }
    calls.extend(parse_markup(text).into_iter().map(|(name, args)| TextCall { name, args, span: None }));
    calls
}

/// Arguments as an object: a JSON string is parsed, anything else becomes {}.
fn object(v: Value) -> Value {
    match v {
        Value::Object(_) => v,
        Value::String(s) => serde_json::from_str::<Value>(&s).ok().filter(Value::is_object).unwrap_or_else(|| json!({})),
        _ => json!({}),
    }
}

/// The visible reply: the text with its calls (JSON spans and markup blocks)
/// and stray fences removed.
pub fn strip_calls(text: &str, calls: &[TextCall]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut spans: Vec<(usize, usize)> = calls.iter().filter_map(|c| c.span).collect();
    spans.sort_unstable();
    for (a, b) in spans {
        if a >= at {
            out.push_str(&text[at..a]);
            at = b;
        }
    }
    out.push_str(&text[at..]);
    let out = strip_markup(&out);
    drop_empty_fences(&out).trim().to_string()
}

/// Code fences left with nothing but blank lines in them (a removed call).
fn drop_empty_fences(s: &str) -> String {
    let lines: Vec<&str> = s.split('\n').collect();
    let mut keep = vec![true; lines.len()];
    let mut open: Option<usize> = None;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim();
        if !t.starts_with("```") {
            continue;
        }
        match open {
            None => open = Some(i),
            Some(o) if t == "```" => {
                if lines[o + 1..i].iter().all(|x| x.trim().is_empty()) {
                    keep[o..=i].iter_mut().for_each(|k| *k = false);
                }
                open = None;
            }
            Some(_) => open = Some(i),
        }
    }
    let kept: Vec<&str> = lines.iter().zip(&keep).filter(|(_, k)| **k).map(|(l, _)| *l).collect();
    kept.join("\n").replace("```json```", "")
}

/// Whether the text holds something shaped like a call that was not read.
pub fn has_call_shape(text: &str) -> bool {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains("{\"action\":\"") || compact.contains("{\"tool\":\"") || compact.contains("<tool_call>") || compact.to_ascii_lowercase().contains("<invoke")
}

/// Whether a reply that is still streaming may be a call written as text: it
/// is held back from the screen until it is clearly prose.
pub fn may_be_call(start: &str) -> bool {
    let t = start.trim_start();
    t.starts_with('{') || t.starts_with("```json") || t.starts_with('<') || t.starts_with("```\n{")
}

pub fn find_json_end(s: &str) -> Option<usize> {
    // Braces inside strings do not count.
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Mends raw newlines and tabs in strings and backslashes JSON does not know.
pub fn repair_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut in_str = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if !in_str {
            if c == '"' {
                in_str = true;
            }
            out.push(c);
            continue;
        }
        match c {
            '"' => {
                in_str = false;
                out.push(c);
            }
            '\\' => match chars.peek().copied() {
                Some(n) if matches!(n, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u') => {
                    out.push(c);
                    out.push(n);
                    chars.next();
                }
                _ => out.push_str("\\\\"),
            },
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// DSML tags (`<｜DSML｜invoke`) become plain `<invoke`, Qwen's XML form
/// becomes `<invoke name=...>`.
fn canonical_markup(text: &str) -> String {
    let is_sep = |c: char| matches!(c, '｜' | '|' | '▁') || c.is_whitespace();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        out.push('<');
        let mut after = &rest[lt + 1..];
        if let Some(r) = after.strip_prefix('/') {
            out.push('/');
            after = r;
        }
        let trimmed = after.trim_start_matches(is_sep);
        let is_dsml = trimmed.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("dsml"));
        rest = if is_dsml { trimmed[4..].trim_start_matches(is_sep) } else { after };
    }
    out.push_str(rest);
    qwen_xml_to_invoke(&out)
}

fn qwen_xml_to_invoke(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if !lower.contains("<function=") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 32);
    let mut i = 0;
    while let Some(lt) = lower[i..].find('<').map(|l| i + l) {
        out.push_str(&text[i..lt]);
        let after = &lower[lt + 1..];
        let opener = ["function=", "parameter="].into_iter().find(|p| after.starts_with(p));
        if let Some(prefix) = opener {
            let start = lt + 1 + prefix.len();
            if let Some(gt) = lower[start..].find(['>', '\n']).map(|g| start + g) {
                if lower.as_bytes()[gt] == b'>' {
                    let name = text[start..gt].trim().trim_matches(|c| c == '"' || c == '\'');
                    let tag = if prefix == "function=" { "invoke" } else { "parameter" };
                    out.push_str(&format!("<{tag} name=\"{name}\">"));
                    i = gt + 1;
                    continue;
                }
            }
        } else if after.starts_with("/function>") {
            out.push_str("</invoke>");
            i = lt + "</function>".len();
            continue;
        }
        out.push('<');
        i = lt + 1;
    }
    out.push_str(&text[i..]);
    out
}

fn tag_attr(tag: &str, key: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(key) {
        let at = from + i;
        from = at + key.len();
        let boundary = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric();
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        if !boundary {
            continue;
        }
        let rest = rest.trim_start();
        let quote = rest.chars().next()?;
        if quote == '"' || quote == '\'' {
            let body = &rest[1..];
            return Some(body[..body.find(quote).unwrap_or(body.len())].to_string());
        }
        let end = rest.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(rest.len());
        return Some(rest[..end].to_string());
    }
    None
}

fn parse_markup(text: &str) -> Vec<(String, Value)> {
    let canon = canonical_markup(text);
    let lower = canon.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<invoke") {
        let open = from + i;
        let Some(gt) = lower[open..].find('>').map(|g| open + g) else { break };
        let mut name = tag_attr(&canon[open..gt], "name").unwrap_or_default().trim().to_string();
        let body_start = gt + 1;
        let body_end = [lower[body_start..].find("</invoke"), lower[body_start..].find("<invoke")]
            .into_iter()
            .flatten()
            .min()
            .map(|e| body_start + e)
            .unwrap_or(lower.len());
        from = body_end.max(body_start);
        let body = &canon[body_start..body_end];
        let body_lower = &lower[body_start..body_end];
        if matches!(name.as_str(), "action" | "tool") {
            let lead = body[..body_lower.find('<').unwrap_or(body.len())].trim();
            if !lead.is_empty() && lead.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                name = lead.to_string();
            }
        }
        if name.is_empty() {
            continue;
        }
        let mut params = serde_json::Map::new();
        let mut whole: Option<Value> = None;
        let mut p = 0;
        while let Some(j) = body_lower[p..].find("<parameter") {
            let popen = p + j;
            let Some(pgt) = body_lower[popen..].find('>').map(|g| popen + g) else { break };
            let tag = &body[popen..pgt];
            let vstart = pgt + 1;
            let vend = body_lower[vstart..].find("</parameter").map(|e| vstart + e).unwrap_or(body.len());
            p = vend.max(vstart);
            let Some(key) = tag_attr(tag, "name") else { continue };
            let raw = body[vstart..vend].trim();
            let value = if tag_attr(tag, "string").is_some_and(|s| s.eq_ignore_ascii_case("true")) {
                Value::String(raw.to_string())
            } else {
                serde_json::from_str::<Value>(raw)
                    .or_else(|_| serde_json::from_str::<Value>(&repair_json(raw)))
                    .unwrap_or_else(|_| Value::String(raw.to_string()))
            };
            if key == "params" || key == "arguments" {
                whole = Some(value);
            } else {
                params.insert(key, value);
            }
        }
        let args = match whole {
            Some(Value::Object(mut obj)) => {
                obj.extend(params);
                Value::Object(obj)
            }
            _ => Value::Object(params),
        };
        out.push((name, args));
    }
    // `<tool_call>{json}</tool_call>` is caught by the JSON scan.
    out
}

fn strip_markup(text: &str) -> String {
    const TAGS: [&str; 6] = ["function_calls", "tool_calls", "tool_call", "calls", "invoke", "parameter"];
    let canon = canonical_markup(text);
    let lower = canon.to_ascii_lowercase();
    let mut out = String::with_capacity(canon.len());
    let mut i = 0;
    while i < canon.len() {
        let Some(lt) = lower[i..].find('<').map(|l| i + l) else {
            out.push_str(&canon[i..]);
            break;
        };
        out.push_str(&canon[i..lt]);
        let after = lower[lt + 1..].trim_start_matches('/');
        let tag = TAGS.iter().find(|t| after.starts_with(*t) && !after[t.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
        match tag {
            Some(&"invoke") if !lower[lt + 1..].starts_with('/') => {
                i = match lower[lt..].find("</invoke") {
                    Some(c) => lower[lt + c..].find('>').map(|g| lt + c + g + 1).unwrap_or(lower.len()),
                    None => lower.len(),
                };
            }
            Some(_) => {
                i = lower[lt..].find('>').map(|g| lt + g + 1).unwrap_or(lower.len());
            }
            None => {
                out.push('<');
                i = lt + 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_json_calls_and_strips_them() {
        let t = "Sure.\n```json\n{\"action\": \"notes_create\", \"params\": {\"body\": \"milk\"}}\n```";
        let c = parse_calls(t);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].name, "notes_create");
        assert_eq!(c[0].args["body"], "milk");
        assert_eq!(strip_calls(t, &c), "Sure.");
    }

    #[test]
    fn reads_hermes_and_string_arguments() {
        let c = parse_calls("<tool_call>{\"name\": \"clock_time_in\", \"arguments\": \"{\\\"city\\\": \\\"Rome\\\"}\"}</tool_call>");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].args["city"], "Rome");
        assert_eq!(strip_calls("<tool_call>{\"name\": \"x\", \"arguments\": {}}</tool_call>", &parse_calls("<tool_call>{\"name\": \"x\", \"arguments\": {}}</tool_call>")), "");
    }

    #[test]
    fn reads_dsml_and_qwen_markup() {
        let dsml = "<｜DSML｜function_calls><｜DSML｜invoke name=\"notes_list\"><｜DSML｜parameter name=\"limit\">5</｜DSML｜parameter></｜DSML｜invoke></｜DSML｜function_calls>";
        let c = parse_calls(dsml);
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].name.as_str(), &c[0].args["limit"]), ("notes_list", &json!(5)));
        assert_eq!(strip_calls(dsml, &c), "");
        let qwen = "<function=notes_search><parameter=query>milk</parameter></function>";
        let c = parse_calls(qwen);
        assert_eq!(c[0].name, "notes_search");
        assert_eq!(c[0].args["query"], "milk");
    }

    #[test]
    fn repairs_raw_newlines_and_flags_broken_calls() {
        let c = parse_calls("{\"action\":\"notes_create\",\"params\":{\"body\":\"a\nb\"}}");
        assert_eq!(c[0].args["body"], "a\nb");
        assert!(has_call_shape("{\"action\": \"notes_create\", \"params\": {"));
        assert!(!has_call_shape("Plain words."));
        assert!(parse_calls("An answer with {braces} only.").is_empty());
        assert!(may_be_call("  {\"action\"") && !may_be_call("Hello"));
    }
}
