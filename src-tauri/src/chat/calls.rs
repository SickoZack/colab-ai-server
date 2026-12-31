//! The tool calls of the model, understood before they run. Models carry over names and arguments from the harnesses
//! they were trained in ("bash", `file_path`, "20" for a number…): what is clear is put right, what is not goes back
//! to the model with the reason, so it can repair it. Ideas from pi and opencode (MIT).
use serde_json::{json, Map, Value};

/// Names other harnesses use → ours.
const NAMES: &[(&str, &[&str])] = &[
    ("run_shell", &["bash", "shell", "sh", "exec", "terminal", "command", "powershell", "executecommand", "runcommand", "runshellcommand", "runterminalcmd", "runterminalcommand", "executebash", "shellcommand", "execcommand", "runbash"]),
    ("use_window", &["computer", "computeruse", "windowaction", "usecomputer", "desktop", "clickwindow"]),
    ("shell_job", &["bashoutput", "killshell", "writestdin", "job", "jobs"]),
    ("read_file", &["read", "view", "cat", "openfile", "viewfile", "readfiles", "fileread", "getfile"]),
    ("write_file", &["write", "create", "createfile", "filewrite", "writetofile", "savefile", "newfile"]),
    ("edit_file", &["edit", "strreplace", "replace", "replaceinfile", "searchreplace", "strreplaceeditor", "strreplacebasededittool", "multiedit", "applydiff", "fileedit", "patch"]),
    ("grep_search", &["grep", "rg", "ripgrep", "search", "searchfiles", "searchfilecontent", "searchtext", "findinfiles", "codebasesearch", "searchcode"]),
    ("glob_files", &["glob", "find", "findfiles", "filesearch", "searchfilebyname", "globfilesearch"]),
    ("list_files", &["ls", "list", "dir", "listdir", "listdirectory", "readdirectory", "listfolder"]),
    ("extract_zip", &["unzip", "unpack", "extractarchive"]),
    ("todo_write", &["todo", "todos", "todowrite", "writetodos", "todolist", "updateplan", "updatetodos", "updatetodolist", "taskcreate", "taskupdate"]),
    ("web_search", &["search", "websearch", "searchweb", "google", "googlesearch", "googlewebsearch", "bravesearch", "internetsearch", "browsersearch"]),
    ("fetch_url", &["fetch", "webfetch", "fetchwebpage", "readurl", "openurl", "urlfetch", "getpage", "readwebpage", "visit", "browse", "webread", "geturl"]),
    ("ask_user", &["ask", "question", "askuserquestion", "askfollowupquestion", "askquestion", "askhuman", "requestuserinput", "clarify"]),
    ("run_subagents", &["task", "agent", "subagent", "runsubagent", "spawnagent", "dispatchagent", "delegate", "delegatetask", "launchagent"]),
    ("memory_save", &["memory", "remember", "savememory", "addmemory", "memoryadd", "storememory"]),
    ("memory_delete", &["forget", "deletememory", "removememory"]),
    ("skill_read", &["skill", "useskill", "loadskill", "readskill"]),
    ("browser_open", &["browsernavigate", "browsergoto", "navigate", "openbrowser", "browser"]),
    ("browser_read", &["browsersnapshot", "browserscreenshot", "browsertakescreenshot", "browserview", "screenshot"]),
    ("browser_key", &["browserpress", "browserpresskey", "presskey"]),
    ("browser_type", &["browserfill", "browserinput", "browserinputtext"]),
    ("browser_back", &["browsergoback", "browsernavigateback"]),
];

/// Arguments other harnesses use → ours, the best first. Only for a tool that has the one on the left, when it was not given.
const ARGS: &[(&str, &[&str])] = &[
    ("path", &["filepath", "file", "filename", "targetfile", "absolutepath", "relativepath", "directory", "dir", "dirpath", "folder", "targetdirectory", "name"]),
    ("command", &["cmd", "script", "shellcommand", "commands", "commandline", "input", "code"]),
    ("old_string", &["find", "oldstr", "oldtext", "search", "searchtext", "old", "original", "originaltext", "before"]),
    ("new_string", &["replace", "newstr", "newtext", "replacement", "replacewith", "new", "updated", "after"]),
    ("content", &["contents", "text", "filetext", "filecontent", "body", "data", "code", "newcontent"]),
    ("pattern", &["query", "regex", "search", "searchpattern", "globpattern", "glob", "q", "text", "searchterm"]),
    ("include", &["glob", "filepattern", "includepattern", "includes", "fileglob", "type"]),
    ("url", &["link", "uri", "href", "address", "website", "urls"]),
    ("queries", &["q", "searchquery", "searchqueries", "searchterm", "searchterms", "question", "prompt", "query"]),
    ("query", &["q", "id", "text", "search", "searchquery", "topic"]),
    ("items", &["todos", "todo", "plan", "steps", "tasks", "list", "todolist"]),
    ("tasks", &["agents", "subagents", "prompts", "prompt", "task", "instructions", "description"]),
    ("text", &["value", "content", "input", "note", "fact", "memory", "string"]),
    ("question", &["prompt", "message", "text", "query"]),
    ("options", &["choices", "answers", "suggestions", "followup"]),
    ("element", &["ref", "index", "id", "elementid", "target", "number"]),
    ("key", &["keys", "keycombination", "combo"]),
    ("start_line", &["offset", "start", "linestart", "fromline", "from", "line", "startlineoneindexed"]),
    ("end_line", &["end", "lineend", "toline", "to", "endlineoneindexed", "endlineoneindexedinclusive"]),
    ("timeout", &["timeoutsecs", "timeoutseconds", "timeoutsec", "waitseconds", "seconds"]),
    ("background", &["runinbackground", "isbackground", "detach", "async"]),
    ("zip_path", &["path", "file", "filepath", "archive"]),
    ("dest_dir", &["destination", "dest", "output", "outputdir", "to"]),
    ("id", &["jobid", "shellid", "bashid", "job", "processid"]),
    ("action", &["command", "operation", "op"]),
];

/// Letters and digits only, small: `file_path`, `filePath` and `File-Path` are the same.
fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

fn definition<'a>(defs: &'a [Value], name: &str) -> Option<&'a Value> {
    defs.iter().map(|d| &d["function"]).find(|f| f["name"] == name)
}

/// The tool the model meant, among the ones it has.
fn name_of(defs: &[Value], raw: &str) -> Option<String> {
    let raw = raw.split("<|").next().unwrap_or(raw).trim(); // gpt-oss: "read_file<|channel|>…"
    let has = |n: &str| definition(defs, n).is_some();
    if has(raw) {
        return Some(raw.to_string());
    }
    let find = |n: &str| {
        let p = plain(n);
        if p.is_empty() {
            return None;
        }
        let same = defs.iter().filter_map(|d| d["function"]["name"].as_str()).find(|t| plain(t) == p);
        same.map(String::from).or_else(|| NAMES.iter().find(|(our, theirs)| theirs.contains(&p.as_str()) && has(our)).map(|(our, _)| our.to_string()))
    };
    // "functions.read_file", "default_api:read_file"
    find(raw).or_else(|| find(raw.rsplit(['.', ':', '/']).next().unwrap_or("")))
}

/// The arguments as JSON. A finished call can be broken in a few ways that leave no doubt: line breaks not escaped,
/// `\d` for `\\d`, a comma too many, Python words. Anything else (cut in the middle above all) is an error.
pub(super) fn parse(raw: &str) -> Result<Value, String> {
    let t = raw.trim();
    if t.is_empty() || t == "null" {
        return Ok(json!({}));
    }
    let read = |t: &str| match serde_json::from_str::<Value>(t) {
        Ok(Value::String(inner)) => serde_json::from_str::<Value>(&inner), // written twice as JSON
        other => other,
    };
    let v = read(t).or_else(|e| read(&repair(t)).map_err(|_| e)).map_err(|e| e.to_string())?;
    if v.is_object() { Ok(v) } else { Err("not an object".into()) }
}

fn repair(t: &str) -> String {
    let c: Vec<char> = t.chars().collect();
    let mut out = String::with_capacity(t.len() + 16);
    let (mut i, mut inside) = (0, false);
    while i < c.len() {
        let ch = c[i];
        if inside {
            match ch {
                '"' => inside = false,
                '\\' => {
                    let hex = c.get(i + 1) == Some(&'u') && c.get(i + 2..i + 6).is_some_and(|h| h.iter().all(char::is_ascii_hexdigit));
                    if hex || c.get(i + 1).is_some_and(|n| "\"\\/bfnrt".contains(*n)) {
                        out.push('\\');
                        i += 1;
                        out.push(c[i]);
                    } else {
                        out.push_str("\\\\");
                    }
                    i += 1;
                    continue;
                }
                c if (c as u32) < 0x20 => {
                    out.push_str(&match c { '\n' => "\\n".to_string(), '\r' => "\\r".into(), '\t' => "\\t".into(), c => format!("\\u{:04x}", c as u32) });
                    i += 1;
                    continue;
                }
                _ => {}
            }
        } else if ch == '"' {
            inside = true;
        } else if ch == ',' && matches!(c[i + 1..].iter().find(|x| !x.is_whitespace()), Some('}' | ']')) {
            i += 1;
            continue;
        } else if ch.is_ascii_alphabetic() {
            let end = c[i..].iter().position(|x| !x.is_ascii_alphanumeric()).map(|n| i + n).unwrap_or(c.len());
            let word: String = c[i..end].iter().collect();
            out.push_str(match word.as_str() { "True" => "true", "False" => "false", "None" => "null", w => w });
            i = end;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// A value of the type the tool wants, when it is clear which one. None = leave it as it is.
fn as_type(v: &Value, schema: &Value) -> Option<Value> {
    let from_text = |t: &str| serde_json::from_str::<Value>(t.trim()).or_else(|_| serde_json::from_str(&repair(t.trim()))).ok();
    match (schema["type"].as_str()?, v) {
        ("integer" | "number", Value::String(t)) => {
            let t = t.trim().trim_start_matches(['#', 'L']);
            t.parse::<i64>().map(|n| json!(n)).ok().or_else(|| t.parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| json!(n)))
        }
        ("integer", Value::Number(n)) if n.as_i64().is_none() => n.as_f64().map(|f| json!(f.round() as i64)),
        ("boolean", Value::String(t)) => match t.trim().to_ascii_lowercase().as_str() { "true" | "yes" | "1" => Some(json!(true)), "false" | "no" | "0" | "" => Some(json!(false)), _ => None },
        ("boolean", Value::Number(n)) => Some(json!(n.as_f64() != Some(0.0))),
        ("string", Value::Number(_) | Value::Bool(_)) => Some(json!(v.to_string())),
        // the lines of a file, or a command in pieces
        ("string", Value::Array(a)) if a.iter().all(Value::is_string) => Some(json!(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"))),
        // the content of a .json file, not written as text
        ("string", Value::Array(_) | Value::Object(_)) => serde_json::to_string_pretty(v).ok().map(Value::String),
        ("array", Value::String(t)) => match from_text(t) {
            Some(Value::Array(a)) => Some(Value::Array(a)),
            Some(o @ Value::Object(_)) => Some(json!([o])),
            _ if t.trim().is_empty() => Some(json!([])),
            _ => Some(json!([t])),
        },
        ("array", Value::Object(_) | Value::Number(_)) => Some(json!([v])),
        ("object", Value::String(t)) => from_text(t).filter(Value::is_object),
        _ => None,
    }
    .map(|n| each(&n, schema).unwrap_or(n))
    .or_else(|| each(v, schema))
}

/// The same inside a list and an object.
fn each(v: &Value, schema: &Value) -> Option<Value> {
    let mut out = v.clone();
    let mut changed = false;
    match &mut out {
        Value::Array(a) => for x in a.iter_mut() {
            // a list of texts for a list of objects with one text needed stays as it is: the tools read both
            if let Some(n) = as_type(x, &schema["items"]) { *x = n; changed = true; }
        },
        Value::Object(o) => for (k, x) in o.iter_mut() {
            if let Some(n) = as_type(x, &schema["properties"][k.as_str()]) { *x = n; changed = true; }
        },
        _ => {}
    }
    changed.then_some(out)
}

/// The arguments under the names of the tool, with the types it wants.
fn arguments(def: &Value, args: Value) -> Map<String, Value> {
    let schema = &def["parameters"];
    let Some(props) = schema["properties"].as_object() else { return args.as_object().cloned().unwrap_or_default() };
    let required: Vec<&str> = schema["required"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let mut given = args.as_object().cloned().unwrap_or_default();
    // {"arguments": {…}} or {"input": {…}}: one box too many
    if given.len() == 1 {
        let (k, v) = given.iter().next().map(|(k, v)| (k.clone(), v.clone())).unwrap_or_default();
        if !props.contains_key(&k) && matches!(k.as_str(), "arguments" | "args" | "input" | "parameters" | "params") {
            if let Some(o) = v.as_object() { given = o.clone(); }
        }
    }
    let mut out = Map::new();
    let mut others = Vec::new();
    for (k, v) in given {
        if props.contains_key(&k) { out.insert(k, v); } else { others.push((k, v)); }
    }
    // `prompt` says more than `description`: when a tool gets both, the best takes the place
    others.sort_by_key(|(k, _)| { let p = plain(k); ARGS.iter().filter(|x| props.contains_key(x.0)).filter_map(|x| x.1.iter().position(|t| *t == p)).min().unwrap_or(99) });
    for (k, v) in others {
        let p = plain(&k);
        let free = |n: &str| props.contains_key(n) && !out.contains_key(n);
        let ours = props.keys().find(|n| plain(n) == p && free(n)).cloned()
            // the ones the tool cannot do without come first
            .or_else(|| {
                let fits: Vec<&str> = ARGS.iter().filter(|(our, theirs)| theirs.contains(&p.as_str()) && free(our)).map(|x| x.0).collect();
                fits.iter().find(|n| required.contains(n)).or(fits.first()).map(|n| n.to_string())
            });
        match ours {
            Some(n) => { out.insert(n, v); }
            // from the first line, how many
            None if p == "limit" && props.contains_key("end_line") => { out.insert("limit".into(), v); }
            None if p == "timeoutms" && free("timeout") => { out.insert("timeout".into(), json!(v.as_f64().map(|n| (n / 1000.0).ceil()).unwrap_or(120.0))); }
            None => { out.insert(k, v); }
        }
    }
    if let Some(n) = out.remove("limit").filter(|_| !out.contains_key("end_line")).and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())).filter(|n| *n > 0) {
        let from = out.get("start_line").and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())).unwrap_or(1).max(1);
        out.insert("start_line".into(), json!(from));
        out.insert("end_line".into(), json!(from.saturating_add(n - 1)));
    }
    // null, or {} for a text: not given
    out.retain(|k, v| required.contains(&k.as_str()) || !(v.is_null() || v.as_object().is_some_and(Map::is_empty) && props.get(k).is_some_and(|p| p["type"] != "object")));
    for (k, v) in out.iter_mut() {
        // ["bash", "-lc", "ls"]
        if k == "command" {
            if let Some(a) = v.as_array().filter(|a| a.len() > 1 && a[0].as_str().is_some_and(|s| !s.contains(' '))) {
                let words: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                *v = json!(if matches!(words.get(1), Some(&("-lc" | "-c" | "-Command"))) { words[2..].join(" ") } else { words.join(" ") });
            }
        }
        if let Some(n) = props.get(k).and_then(|p| as_type(v, p)) { *v = n; }
    }
    out
}

/// "path (string), start_line (integer, optional)"
fn signature(def: &Value) -> String {
    let required = def["parameters"]["required"].as_array().cloned().unwrap_or_default();
    let Some(props) = def["parameters"]["properties"].as_object() else { return "no arguments".into() };
    let mut l: Vec<(bool, String)> = props.iter().map(|(k, p)| {
        let need = required.iter().any(|r| r == k);
        (!need, format!("`{k}` ({}{})", p["type"].as_str().unwrap_or("any"), if need { "" } else { ", optional" }))
    }).collect();
    l.sort_by_key(|x| x.0);
    if l.is_empty() { "no arguments".into() } else { l.into_iter().map(|x| x.1).collect::<Vec<_>>().join(", ") }
}

/// A call ready to run, or why it cannot.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Call {
    pub name: String,
    pub args: Value,
    /// What was put right, for the model
    pub note: Option<String>,
    /// It does not run: the model gets this
    pub problem: Option<String>,
}

/// `args`: the text of the arguments as the model wrote it. `cut`: the answer ended at the limit of length.
pub(super) fn understand(defs: &[Value], raw_name: &str, args: &str, cut: bool) -> Call {
    let name = name_of(defs, raw_name);
    let shown = name.clone().unwrap_or_else(|| raw_name.trim().chars().take(80).collect());
    let failed = |problem: String, args: Value| Call { name: shown.clone(), args, note: None, problem: Some(problem) };
    let split = "If the content is long, write it in more than one call: `write_file` for the first part, then `edit_file` to go on.";
    if cut {
        return failed(format!("Error: `{shown}` was NOT executed: your message reached the length limit, so its arguments may be incomplete. Call it again, complete. {split}"), json!({}));
    }
    let parsed = match parse(args) {
        Ok(v) => v,
        Err(e) => {
            let start: String = args.chars().take(200).collect();
            return failed(format!("Error: `{shown}` was NOT executed: its arguments are not valid JSON ({e}). They start with: {start}\nCall it again with complete arguments. {split}"), json!({}));
        }
    };
    let Some(name) = name else {
        let list: Vec<&str> = defs.iter().filter_map(|d| d["function"]["name"].as_str()).collect();
        return failed(format!("Error: there is no tool `{shown}`. The tools you have: {}.", list.join(", ")), parsed);
    };
    let def = definition(defs, &name).cloned().unwrap_or_default();
    let args = arguments(&def, parsed);
    let missing: Vec<&str> = def["parameters"]["required"].as_array().map(|a| a.iter().filter_map(Value::as_str).filter(|k| args.get(*k).is_none_or(Value::is_null)).collect()).unwrap_or_default();
    if !missing.is_empty() {
        let got: Vec<&str> = args.keys().map(String::as_str).collect();
        return failed(format!("Error: `{name}` was NOT executed: {} missing. It takes: {}. You gave: {}.",
            missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ") + if missing.len() > 1 { " are" } else { " is" },
            signature(&def), if got.is_empty() { "nothing".into() } else { got.join(", ") }), Value::Object(args));
    }
    let note = (name != raw_name.trim()).then(|| format!("(There is no `{}` here: this ran as `{name}`.)", raw_name.split("<|").next().unwrap_or("").trim().chars().take(60).collect::<String>()));
    Call { name, args: Value::Object(args), note, problem: None }
}

#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("calls::parse", |s| { let _ = parse(s); repair(s); }),
        ("calls::understand", |s| {
            let defs = tests::defs();
            understand(&defs, s, "{}", false);
            for n in ["read_file", "bash", "Edit", "todo"] { understand(&defs, n, s, false); understand(&defs, n, &json!({ s: s, "file_path": s, "limit": s, "items": s }).to_string(), false); }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn defs() -> Vec<Value> {
        let t = |n: &str, p: Value, r: &[&str]| json!({ "type": "function", "function": { "name": n, "parameters": { "type": "object", "properties": p, "required": r } } });
        let s = || json!({ "type": "string" });
        vec![
            t("read_file", json!({ "path": s(), "start_line": { "type": "integer" }, "end_line": { "type": "integer" } }), &["path"]),
            t("write_file", json!({ "path": s(), "content": s() }), &["path", "content"]),
            t("edit_file", json!({ "path": s(), "old_string": s(), "new_string": s(), "replace_all": { "type": "boolean" } }), &["path", "old_string", "new_string"]),
            t("grep_search", json!({ "pattern": s(), "path": s(), "include": s() }), &["pattern"]),
            t("run_shell", json!({ "command": s(), "timeout": { "type": "integer" }, "background": { "type": "boolean" } }), &["command"]),
            t("todo_write", json!({ "items": { "type": "array", "items": { "type": "object", "properties": { "content": s(), "status": s() } } } }), &["items"]),
            t("web_search", json!({ "queries": { "type": "array", "items": s() } }), &["queries"]),
            t("browser_back", json!({}), &[]),
        ]
    }
    fn ok(name: &str, args: Value) -> (String, Value) {
        let c = understand(&defs(), name, &args.to_string(), false);
        assert_eq!(c.problem, None, "{name} {args}");
        (c.name, c.args)
    }
    fn no(name: &str, args: &str) -> String {
        understand(&defs(), name, args, false).problem.unwrap()
    }

    #[test]
    fn names_and_arguments_of_other_harnesses() {
        assert_eq!(ok("read_file", json!({ "path": "a" })), ("read_file".into(), json!({ "path": "a" })));
        assert_eq!(understand(&defs(), "read_file", r#"{"path":"a"}"#, false).note, None);
        assert_eq!(ok("Read", json!({ "file_path": "a", "offset": "10", "limit": 5 })), ("read_file".into(), json!({ "path": "a", "start_line": 10, "end_line": 14 })));
        assert_eq!(ok("functions.bash", json!({ "cmd": "ls", "run_in_background": "true", "timeout_ms": 90500 })), ("run_shell".into(), json!({ "command": "ls", "background": true, "timeout": 91 })));
        assert_eq!(ok("shell", json!({ "command": ["bash", "-lc", "ls -a"] })).1, json!({ "command": "ls -a" }));
        assert_eq!(ok("str_replace_editor", json!({ "path": "a", "old_str": "x", "new_str": "" })).1, json!({ "path": "a", "old_string": "x", "new_string": "" }));
        // the names this app had before
        assert_eq!(ok("edit_file", json!({ "path": "a", "find": "x", "replace": "y", "replace_all": "False" })).1, json!({ "path": "a", "old_string": "x", "new_string": "y", "replace_all": false }));
        // "search" is here the one for files, `query` is its pattern
        assert_eq!(ok("search", json!({ "query": "x", "glob": "*.rs" })), ("grep_search".into(), json!({ "pattern": "x", "include": "*.rs" })));
        assert_eq!(ok("WebSearch", json!({ "query": "meteo" })), ("web_search".into(), json!({ "queries": ["meteo"] })));
        assert_eq!(ok("read_file<|channel|>commentary", json!({ "path": "a", "start_line": null })).1, json!({ "path": "a" }));
        assert_eq!(ok("write", json!({ "arguments": { "file": "a.json", "content": { "a": 1 } } })).1["content"], "{\n  \"a\": 1\n}");
        assert_eq!(ok("TodoWrite", json!({ "todos": "[{\"content\": \"uno\", \"status\": \"pending\"}]" })).1, json!({ "items": [{ "content": "uno", "status": "pending" }] }));
        assert_eq!(ok("browser_go_back", json!({})).0, "browser_back");
        assert!(understand(&defs(), "bash", r#"{"command":"ls"}"#, false).note.unwrap().contains("`run_shell`"));
    }

    #[test]
    fn broken_json_with_no_doubt_is_repaired() {
        let c = |t: &str| parse(t).unwrap();
        assert_eq!(c("{\"content\": \"uno\ndue\ttre\"}"), json!({ "content": "uno\ndue\ttre" }));
        assert_eq!(c(r#"{"pattern": "\d+\s\"x\" \u00e8 \\n"}"#), json!({ "pattern": "\\d+\\s\"x\" è \\n" }));
        assert_eq!(c(r#"{"a": [1, 2,], "b": True, "c": None,}"#), json!({ "a": [1, 2], "b": true, "c": null }));
        assert_eq!(c(r#""{\"path\": \"a, True}\"}""#), json!({ "path": "a, True}" }));
        assert_eq!(c("  "), json!({}));
        for cut in [r#"{"path": "a", "content": "mezzo"#, r#"{"path": "a""#, "[1]", "ciao", r#"{"a": }"#] {
            assert!(parse(cut).is_err(), "{cut}");
        }
    }

    #[test]
    fn what_is_not_clear_goes_back_with_the_reason() {
        let e = no("write_file", r#"{"path": "a"}"#);
        assert!(e.contains("`content` is missing") && e.contains("`path` (string), `content` (string)") && e.contains("You gave: path"), "{e}");
        assert!(no("edit", "{}").contains("`path`, `old_string`, `new_string` are missing"));
        let e = no("fly", "{}");
        assert!(e.contains("no tool `fly`") && e.contains("run_shell"), "{e}");
        assert!(no("write_file", r#"{"path":"b","content":"tagl"#).contains("not valid JSON"));
        // valid, but the answer was cut: it may be only a part
        let c = understand(&defs(), "write_file", r#"{"path":"b","content":"x"}"#, true);
        assert!(c.problem.unwrap().contains("length limit") && c.args == json!({}));
        // nothing that means something else
        assert_eq!(ok("run_shell", json!({ "command": "x", "timeout": "presto" })).1["timeout"], "presto");
    }
}
