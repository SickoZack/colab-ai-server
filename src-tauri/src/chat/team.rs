//! A model that leads and others that work: the «Squadra» of the chat. Who leads splits the job, gives the pieces out with
//! `run_subagents`, checks what comes back. Each one can be any model: the GPU, the second GPU, an API. From
//! oh-my-opencode-slim (MIT) the idea that every agent has its own model; from the measures of 2026 (arXiv 2610.00917) that
//! helpers pay only when their jobs do not depend on each other, so the leader is told to split like that or not at all.
use super::prompt::tool;
use serde_json::{json, Value};

/// A model that works for the leader.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Helper {
    /// What the leader and the user call it
    pub name: String,
    pub url: String,
    pub alias: String,
    /// For the leader: where it is, how much it can do
    pub about: String,
    /// Jobs it does at the same time
    pub places: usize,
}

/// A piece of work given out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Job {
    pub role: String,
    pub task: String,
    /// Which one of the team; None = the model of the answer
    pub by: Option<usize>,
}

/// What came back.
#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub role: String,
    pub by: String,
    pub secs: u64,
    pub steps: usize,
    pub files: Vec<String>,
    /// Files that did not come back from its copy of the folder, and why
    pub left: Vec<(String, String)>,
    pub report: String,
    pub error: Option<String>,
    /// It has begun
    pub on: bool,
    /// It has finished: the page says how it went
    pub over: bool,
}

/// Jobs given out together at most.
pub fn most(team: &[Helper]) -> usize {
    if team.is_empty() { 6 } else { 12 }
}

/// The arguments of the call. A helper written differently from its name is still found; without one the jobs go around.
pub fn jobs(args: &Value, team: &[Helper]) -> Vec<Job> {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let list = args.get("tasks").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    list.iter()
        .filter_map(|t| {
            let text = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let task = Some(text("task")).filter(|s| !s.is_empty()).unwrap_or_else(|| t.as_str().unwrap_or("").trim().to_string());
            (!task.is_empty()).then(|| (text("role"), task, plain(&text("helper"))))
        })
        .take(most(team))
        .enumerate()
        .map(|(k, (role, task, who))| {
            let named = (!who.is_empty()).then(|| {
                team.iter().position(|h| plain(&h.name) == who).or_else(|| team.iter().position(|h| plain(&h.name).contains(&who) || who.contains(&plain(&h.name))))
            }).flatten();
            Job { role, task, by: if team.is_empty() { None } else { Some(named.unwrap_or(k % team.len())) } }
        })
        .collect()
}

/// For the instructions of the leader.
pub fn line(team: &[Helper]) -> String {
    let who: Vec<String> = team.iter().map(|h| format!("`{}` ({})", h.name, h.about)).collect();
    format!("- YOU LEAD A TEAM: {}. You decide and check, they do the work, with the same tools: new files and whole pieces of work are theirs, that is why you have no `write_file`, and writing them from `run_shell` is refused. \
             Look at the job first (a call or two), then give it out with `run_subagents`: pieces that do not depend on each other go together in one call, also many, each helper in its own copy of the folder; what they change is put together in the real one when they have all finished, and where two wrote different things in the same place you are told and decide. So split by file where you can. A piece that needs the result of another goes in the next one. \
             A helper sees nothing of this chat: write the goal, the files and the names to use, what must not change, how to check it. When the reports come look at the result yourself (read what matters, run it, try it): \
             what is wrong goes back to a helper with the exact error, a detail you repair with `edit_file`. If the job cannot be split give it whole to the best one. A question that needs no work you answer by yourself.", who.join(", "))
}

/// How that refusal begins: it is a rule, not a mistake that repeats itself.
pub const NOT_YOURS: &str = "Error: not executed. You lead the team:";

/// The leader writes files from the terminal instead of giving them out: what it is told (None = the command only looks,
/// runs or tries something).
pub fn not_yours(cmd: &str, team: &[Helper]) -> Option<String> {
    static INTO: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r#"(?:^|[^0-9&>])>{1,2}\s*(?:"([^"]+)"|'([^']+)'|([^\s;|&<>]+))"#).unwrap());
    if team.is_empty() { return None; }
    let here = cmd.contains("<<") && cmd.len() > 160;
    let long = cmd.len() > 400 && INTO.captures_iter(cmd).any(|c| c.iter().skip(1).flatten().any(|m| !m.as_str().starts_with("/dev/") && !m.as_str().starts_with("/tmp/")));
    (here && INTO.is_match(cmd) || long || cmd.len() > 400 && ["write_text(", "writeFileSync(", "open(", "Set-Content", "Out-File"].iter().any(|w| cmd.contains(w)))
        .then(|| format!("{NOT_YOURS} the files are written by the helpers. Give this piece of work with `run_subagents` ({}), with everything they need to know; then check it.", team.iter().map(|h| h.name.as_str()).collect::<Vec<_>>().join(", ")))
}

pub fn definition(team: &[Helper]) -> Value {
    let text = |d: &str| json!({ "type": "string", "description": d });
    let mut one = json!({ "role": text("What it is here, e.g. `page`, `tests`, `researcher`"), "task": text("Complete instructions: a helper does not see this chat") });
    if team.len() > 1 {
        one["helper"] = json!({ "type": "string", "enum": team.iter().map(|h| h.name.clone()).collect::<Vec<_>>() });
    }
    let n = most(team);
    tool("run_subagents", &if team.is_empty() { format!("Give 1-{n} independent jobs to helpers that work at the same time, with the same tools, each in its own copy of the folder. What they change comes into the folder at the end; you get their reports.") } else { format!("Give 1-{n} jobs to your team. They work at the same time; you get their reports.") },
        json!({ "tasks": { "type": "array", "maxItems": n, "items": { "type": "object", "properties": one, "required": ["task"] } } }), &["tasks"])
}

/// What the page draws: who does what, then how it went.
pub fn card(jobs: &[(String, String, String)], done: &[Outcome]) -> String {
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    json!({ "team": jobs.iter().enumerate().map(|(k, (role, by, task))| {
        let mut v = json!({ "role": cut(role, 60), "by": by, "task": cut(task, 700) });
        if done.get(k).is_some_and(|o| o.on && !o.over) { v["on"] = json!(true); }
        if let Some(o) = done.get(k).filter(|o| o.over) {
            v["by"] = json!(o.by);
            v["secs"] = json!(o.secs);
            v["steps"] = json!(o.steps);
            v["files"] = json!(o.files.iter().take(12).map(|f| f.rsplit(['/', '\\']).next().unwrap_or(f)).collect::<Vec<_>>());
            if !o.left.is_empty() { v["left"] = json!(o.left.iter().take(8).map(|l| &l.0).collect::<Vec<_>>()); }
            v["ok"] = json!(o.error.is_none());
            v["report"] = json!(cut(o.error.as_deref().filter(|_| o.report.is_empty()).unwrap_or(&o.report), 1400));
        }
        v
    }).collect::<Vec<_>>() }).to_string()
}

/// The reports, for the model that leads.
pub fn reports(done: &[Outcome]) -> String {
    const EACH: usize = 7000;
    done.iter().map(|o| {
        let who = if o.by.is_empty() { String::new() } else { format!(" ({}, {} s)", o.by, o.secs) };
        let files = if o.files.is_empty() { String::new() } else { format!("Files made or changed: {}\n", o.files.join(", ")) };
        let files = if o.left.is_empty() { files } else { format!("{files}NOT brought into the folder, it is up to you:\n{}\n", o.left.iter().map(|(f, why)| format!("- `{f}`: {why}")).collect::<Vec<_>>().join("\n")) };
        let n = o.report.chars().count();
        let text = match (&o.error, n) {
            (Some(e), 0) => format!("FAILED, nothing was reported: {e}"),
            (None, 0) => "(no report: check by yourself what it did)".to_string(),
            (_, n) if n > EACH => format!("{}\n[… {} characters left out]", o.report.chars().take(EACH).collect::<String>(), n - EACH),
            _ => o.report.clone(),
        };
        format!("## Report of «{}»{who}\n{files}{text}\n\n", o.role)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team() -> Vec<Helper> {
        ["Qwen4-35B-A3B", "gemini-3-flash"].map(|n| Helper { name: n.into(), about: "x".into(), places: 2, ..Default::default() }).to_vec()
    }

    #[test]
    fn who_gets_which_job() {
        let by = |v: Value| jobs(&v, &team()).iter().map(|j| j.by.unwrap()).collect::<Vec<_>>();
        assert_eq!(by(json!({ "tasks": [{ "task": "a", "helper": "gemini-3-flash" }, { "task": "b", "helper": "qwen4 35b a3b" }, { "task": "c", "helper": "Gemini" }, { "task": "" }, "d"] })), [1, 0, 1, 1]);
        assert_eq!(by(json!({ "tasks": [{ "task": "a" }, { "task": "b" }, { "task": "c", "helper": "nobody" }] })), [0, 1, 0], "without a name they go around");
        assert_eq!(jobs(&json!({ "tasks": vec![json!({ "task": "x" }); 9] }), &team()).len(), 9);
        assert_eq!(jobs(&json!({ "tasks": vec![json!({ "task": "x" }); 9] }), &[]).iter().map(|j| j.by).collect::<Vec<_>>(), [None; 6]);
        assert!(jobs(&json!({ "tasks": "x" }), &team()).is_empty());
    }

    #[test]
    fn the_leader_is_told_who_it_has() {
        let (d, one) = (definition(&team()).to_string(), definition(&team()[..1]).to_string());
        assert!(d.contains("gemini-3-flash") && d.contains("\"enum\"") && !one.contains("\"helper\""));
        assert!(line(&team()).contains("`Qwen4-35B-A3B` (x), `gemini-3-flash` (x)"));
        let has = |t: &[Helper]| super::super::prompt::tools(false, true, true, false, t).iter().any(|d| d["function"]["name"] == "write_file");
        assert!(!has(&team()) && has(&[]), "who leads gives the files to write to the others");
        assert!(definition(&[]).to_string().contains("1-6 independent jobs"));
    }

    #[test]
    fn the_leader_does_not_write_from_the_terminal() {
        let long = "x".repeat(500);
        for c in [format!("cat > index.html << 'EOF'\n{long}\nEOF"), format!("cat <<EOF >> a.css\n{long}\nEOF"), format!("echo '{long}' > a.js"), format!("python3 - <<'P'\nopen('a.txt','w').write('{long}')\nP\n"), format!("node -e \"fs.writeFileSync('a','{long}')\"")] {
            assert!(not_yours(&c, &team()).is_some(), "{}", &c[..40]);
            assert!(not_yours(&c, &[]).is_none(), "without a team it is its work");
        }
        for c in ["node test.mjs 2>&1 | tail -5".to_string(), "npm run build > /tmp/log.txt 2>&1".into(), "ls -la && cat a.txt".into(), format!("grep -rn '{long}' ."), "sed -i 's/a/b/' x.css".into(), "echo hi > a.txt".into()] {
            assert!(not_yours(&c, &team()).is_none(), "{c}");
        }
    }

    #[test]
    fn what_comes_back() {
        let done = [
            Outcome { role: "page".into(), by: "Qwen".into(), secs: 38, steps: 7, files: vec!["/w/a.html".into()], report: "è fatta ".repeat(1200), left: vec![("b.css".into(), "another one has changed it too".into())], error: None, on: true, over: true },
            Outcome { role: "tests".into(), by: "Gemini".into(), error: Some("HTTP 429".into()), over: true, ..Default::default() },
        ];
        let r = reports(&done);
        assert!(r.contains("## Report of «page» (Qwen, 38 s)\nFiles made or changed: /w/a.html\nNOT brought into the folder, it is up to you:\n- `b.css`: another one") && r.contains("characters left out") && r.contains("FAILED, nothing was reported: HTTP 429"), "{r}");
        let jobs: Vec<_> = done.iter().map(|o| (o.role.clone(), o.by.clone(), "do it".to_string())).collect();
        let v: Value = serde_json::from_str(&card(&jobs, &done)).unwrap();
        assert_eq!((v["team"][0]["files"][0].clone(), v["team"][0]["ok"].clone(), v["team"][1]["report"].clone(), v["team"][1]["ok"].clone()), (json!("a.html"), json!(true), json!("HTTP 429"), json!(false)));
        assert!(v["team"][0]["report"].as_str().unwrap().chars().count() == 1400);
        assert!(serde_json::from_str::<Value>(&card(&jobs, &[])).unwrap()["team"][0].get("secs").is_none());
    }
}
