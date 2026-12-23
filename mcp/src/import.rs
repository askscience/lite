//! Servers from pasted text: the JSON of a server's README and of other
//! clients' files, an address, or a command line. Nothing is run or saved
//! here; the caller shows what was read and adds it with
//! [`crate::servers::Choices::put`].

use serde_json::{Map, Value};

use crate::servers::{words, How, UserServer};

/// A server as read, and the names of the values the text leaves open.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub server: UserServer,
    pub missing: Vec<String>,
}

/// The names other clients keep their list under.
const LISTS: [&str; 5] = ["mcpServers", "servers", "context_servers", "mcp_servers", "mcp"];
/// More servers than this in one paste are not a person's list.
const MAX: usize = 50;

/// Every server in `text`; empty when there is none.
pub fn parse(text: &str) -> Vec<Found> {
    let text = fenced(text.trim());
    let lone = !text.contains('\n') || text.lines().rev().skip(1).all(|l| l.trim_end().ends_with('\\'));
    if lone && (text.starts_with("https://") || text.starts_with("http://")) {
        let how = remote(text, Vec::new());
        return crate::url::Url::parse(text).map(|u| vec![Found { server: UserServer::new(&u.host, how), missing: Vec::new() }]).unwrap_or_default();
    }
    if !text.contains(['{', '}']) {
        return if lone { command_line(text) } else { Vec::new() };
    }
    let clean = tolerant(text);
    // A README often shows the inside of the file only: `"mcpServers": {...}`.
    let v = serde_json::from_str::<Value>(&clean).or_else(|_| serde_json::from_str(&format!("{{{}}}", clean.trim().trim_end_matches(','))));
    let Ok(Value::Object(v)) = v else { return Vec::new() };
    let mut out = Vec::new();
    collect(&v, &mut out);
    out.truncate(MAX);
    out
}

fn collect(v: &Map<String, Value>, out: &mut Vec<Found>) {
    if let Some(f) = server("", v) {
        out.push(f);
        return;
    }
    let lists: Vec<&Map<String, Value>> = LISTS.iter().filter_map(|k| v.get(*k)).filter_map(Value::as_object).collect();
    if lists.is_empty() {
        // A bare list: every value is a server.
        out.extend(v.iter().filter_map(|(name, s)| server(name, s.as_object()?)));
        return;
    }
    for l in lists {
        if l.contains_key("servers") {
            collect(l, out); // VS Code's settings: {"mcp": {"servers": {...}}}
        } else {
            out.extend(l.iter().filter_map(|(name, s)| server(name, s.as_object()?)));
        }
    }
}

fn server(name: &str, v: &Map<String, Value>) -> Option<Found> {
    let s = |k: &str| v.get(k).and_then(Value::as_str);
    let mut missing = Vec::new();
    let pairs = |k: &str, missing: &mut Vec<String>| -> Vec<(String, String)> {
        let Some(o) = v.get(k).and_then(Value::as_object) else { return Vec::new() };
        o.iter()
            .filter_map(|(k, v)| {
                let text = match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    Value::Number(_) | Value::Bool(_) => v.to_string(),
                    _ => return None,
                };
                let filled = open_values(&text);
                if filled.is_none() || text.is_empty() {
                    missing.push(k.clone());
                }
                Some((k.clone(), filled.unwrap_or_default()))
            })
            .collect()
    };
    let how = if let Some(cmd) = v.get("command") {
        // Zed's: {"command": {"path": ..., "args": [...], "env": {...}}}
        if let Some(inner) = cmd.as_object() {
            let mut flat = inner.clone();
            flat.insert("command".into(), inner.get("path")?.clone());
            return server(name, &flat);
        }
        let mut line: Vec<String> = cmd.as_str().map(|c| vec![c.to_string()]).or_else(|| cmd.as_array().map(|a| strings(a)))?;
        let args = v.get("args").and_then(Value::as_array).map(|a| strings(a)).unwrap_or_default();
        // "command": "npx -y x" without args is a whole line.
        if args.is_empty() && line.len() == 1 && line[0].contains(' ') && !line[0].starts_with(['/', '~']) {
            line = words(&line[0]);
        }
        line.extend(args);
        if line.is_empty() || line[0].trim().is_empty() {
            return None;
        }
        for a in &mut line {
            if open_values(a).is_none() {
                missing.push(a.clone());
            }
        }
        How::Command {
            command: line.remove(0),
            args: line,
            env: pairs("env", &mut missing),
            dir: s("cwd").filter(|d| open_values(d).is_some()).unwrap_or("").to_string(),
            isolated: false,
        }
    } else {
        let url = ["url", "serverUrl", "httpUrl"].iter().find_map(|k| s(k))?;
        crate::url::Url::parse(url).ok()?;
        let mut headers = pairs("headers", &mut missing);
        headers.extend(pairs("http_headers", &mut missing));
        remote(url, headers)
    };
    let mut server = UserServer::new(s("name").filter(|_| name.is_empty()).unwrap_or(name), how);
    server.on = v.get("disabled") != Some(&Value::Bool(true)) && v.get("enabled") != Some(&Value::Bool(false));
    Some(Found { server, missing })
}

/// A remote server; a bearer token among the headers goes where tokens go.
fn remote(url: &str, mut headers: Vec<(String, String)>) -> How {
    let mut token = String::new();
    headers.retain(|(k, v)| {
        if k.eq_ignore_ascii_case("authorization") {
            if let Some((scheme, t)) = v.split_once(' ').filter(|(s, _)| s.eq_ignore_ascii_case("bearer")) {
                let _ = scheme;
                token = t.trim().to_string();
                return false;
            }
        }
        true
    });
    How::Remote { url: url.to_string(), headers, token, client_id: String::new(), client_secret: String::new() }
}

fn command_line(text: &str) -> Vec<Found> {
    let mut w = words(text.trim_start_matches("$ "));
    // NAME=value in front of a command are its variables.
    let mut env = Vec::new();
    while w.first().is_some_and(|f| f.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))) {
        let first = w.remove(0);
        let (k, v) = first.split_once('=').unwrap_or((&first, ""));
        env.push((k.to_string(), v.to_string()));
    }
    // One word is as likely a stray copy as a program.
    if w.is_empty() || w.len() == 1 && !w[0].contains('/') || w.len() > 200 {
        return Vec::new();
    }
    let command = w.remove(0);
    let name = guess_name(&command, &w);
    vec![Found { server: UserServer::new(&name, How::Command { command, args: w, env, dir: String::new(), isolated: false }), missing: Vec::new() }]
}

/// `npx -y @scope/server-files@1.2` is "server-files".
fn guess_name(command: &str, args: &[String]) -> String {
    let base = |s: &str| s.rsplit('/').next().unwrap_or(s).split('@').next().unwrap_or(s).to_string();
    let runner = ["npx", "uvx", "bunx", "pnpm", "pipx", "uv", "node", "python", "python3", "docker", "podman", "deno", "bun"].contains(&base(command).as_str());
    let skip = ["run", "exec", "dlx", "x", "tool"];
    args.iter().filter(|_| runner).find(|a| !a.starts_with('-') && !skip.contains(&a.as_str())).map(|a| base(a)).filter(|s| !s.is_empty()).unwrap_or_else(|| base(command))
}

fn strings(a: &[Value]) -> Vec<String> {
    a.iter().filter_map(|v| v.as_str().map(str::to_string).or_else(|| v.is_number().then(|| v.to_string()))).collect()
}

/// `None` when the text waits for a value (`${input:key}`, `${env:KEY}`,
/// `<your-key>`): another client would fill it, the user does it here.
fn open_values(s: &str) -> Option<String> {
    let open = s.contains("${") || s.starts_with('<') && s.ends_with('>');
    (!open).then(|| s.to_string())
}

/// The inside of a Markdown code block, when the whole text is one.
fn fenced(t: &str) -> &str {
    let Some(rest) = t.strip_prefix("```") else { return t };
    let body = rest.split_once('\n').map_or("", |x| x.1);
    body.trim_end().trim_end_matches("```").trim()
}

/// JSON as people write it: comments and trailing commas taken out.
fn tolerant(s: &str) -> String {
    let b: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            '"' => {
                out.push('"');
                i += 1;
                while i < b.len() {
                    out.push(b[i]);
                    if b[i] == '\\' {
                        i += 1;
                        if i < b.len() {
                            out.push(b[i]);
                        }
                    } else if b[i] == '"' {
                        break;
                    }
                    i += 1;
                }
                i += 1;
            }
            '/' if b.get(i + 1) == Some(&'/') => {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            }
            '/' if b.get(i + 1) == Some(&'*') => {
                i += 2;
                while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                    i += 1;
                }
                i += 2;
            }
            c @ ('}' | ']') => {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.truncate(end - 1);
                }
                out.push(c);
                i += 1;
            }
            c => {
                out.push(if c == '\u{a0}' { ' ' } else { c });
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(f: &Found) -> (String, Vec<(String, String)>) {
        match &f.server.how {
            How::Command { env, .. } => (f.server.command_line(), env.clone()),
            _ => panic!("not a command"),
        }
    }

    #[test]
    fn the_usual_file_with_several() {
        let f = parse(r#"{"mcpServers": {
            "files": {"command": "npx", "args": ["-y", "@x/server-files", "/data/my files"], "env": {"KEY": "abc"}, "cwd": "/srv"},
            "tracker": {"type": "http", "url": "https://example.org/mcp", "headers": {"Authorization": "Bearer t0ken", "X-Team": "a"}},
            "old": {"command": "uvx", "args": ["thing"], "disabled": true},
            "broken": {"args": []}
        }}"#);
        assert_eq!(f.len(), 3);
        assert_eq!(cmd(&f[0]), ("npx -y @x/server-files '/data/my files'".into(), vec![("KEY".into(), "abc".into())]));
        assert!(matches!(&f[0].server.how, How::Command { dir, .. } if dir == "/srv"));
        assert!(!f[1].server.on && f[1].server.name == "old");
        match &f[2].server.how {
            How::Remote { url, headers, token, .. } => {
                assert_eq!((url.as_str(), token.as_str()), ("https://example.org/mcp", "t0ken"));
                assert_eq!(headers, &[("X-Team".to_string(), "a".to_string())]);
            }
            _ => panic!(),
        }
        // Nothing read is agreed to.
        assert!(f[0].server.needs_ok());
    }

    #[test]
    fn vs_code_and_its_inputs() {
        let f = parse(r#"{
            // comment
            "inputs": [{"id": "key", "type": "promptString"}],
            "servers": {"gh": {"type": "stdio", "command": "docker", "args": ["run", "-i"], "env": {"TOKEN": "${input:key}"},},},
        }"#);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].missing, ["TOKEN"]);
        assert_eq!(cmd(&f[0]).1, [("TOKEN".to_string(), String::new())]);
        assert_eq!(parse(r#"{"mcp": {"servers": {"a": {"command": "x"}}}}"#).len(), 1);
    }

    #[test]
    fn pieces_of_a_readme() {
        assert_eq!(parse("\"mcpServers\": {\"a\": {\"command\": \"x\"}},").len(), 1);
        assert_eq!(parse("\"a\": {\"command\": \"npx -y pkg\"}").iter().map(|f| cmd(f).0).collect::<Vec<_>>(), ["npx -y pkg"]);
        assert_eq!(parse("```json\n{\"command\": \"x\", \"name\": \"One\"}\n```")[0].server.name, "One");
        assert_eq!(parse(r#"{"a": {"serverUrl": "https://h/x"}, "b": {"httpUrl": "http://h/x"}, "c": {"url": "ftp://h"}}"#).len(), 2);
        assert_eq!(parse(r#"{"context_servers": {"z": {"command": {"path": "/bin/z", "args": ["1"]}}}}"#).iter().map(|f| cmd(f).0).collect::<Vec<_>>(), ["/bin/z 1"]);
        for none in ["", "hello", "some words\nand more", "{", "[1]", "{\"a\": 1}", "{\"mcpServers\": {}}"] {
            assert_eq!(parse(none).len(), 0, "{none}");
        }
    }

    #[test]
    fn an_address_or_a_command() {
        let f = parse(" https://example.org/mcp \n");
        assert!(f[0].server.remote() && f[0].server.name == "example.org");
        let f = parse("$ API_KEY=k1 npx -y @scope/server-files@1.2 \\\n  '/a b'");
        assert_eq!(f[0].server.name, "server-files");
        assert_eq!(cmd(&f[0]), ("npx -y @scope/server-files@1.2 '/a b'".into(), vec![("API_KEY".into(), "k1".into())]));
    }
}
