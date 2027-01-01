//! Commands of the agent (`run_shell`, `shell_job`): bash on Linux, PowerShell on Windows.
//!
//! - The output is read while the command runs (shown live) and kept in full in a log file; the model gets the
//!   beginning and above all the END, where errors are (idea from Pi, MIT).
//! - A command that takes longer than its time is not killed: it goes on in the background as a numbered job the
//!   agent can wait for, read or stop (idea from jcode, MIT). Servers start in the background right away.
//! - Everything a command starts belongs to it (a session and a group of the system on Linux, a job object on Windows):
//!   stopping it closes the children too, not only the shell, and it cannot take all the memory of the computer.
use serde::Serialize;

pub const DEFAULT_WAIT: u64 = 120;
pub const MAX_WAIT: u64 = 600;
/// What the model reads of an output: the first lines and the end.
#[cfg(not(target_os = "android"))]
const HEAD_CHARS: usize = 1500;
#[cfg(not(target_os = "android"))]
const TAIL_CHARS: usize = 6500;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobInfo {
    pub id: u32,
    /// The chat that started it, and the answer
    pub chat: String,
    pub answer: String,
    pub command: String,
    pub seconds: u64,
    pub running: bool,
    /// The page it serves, when its output says one: the user can try it
    pub url: Option<String>,
}

/// "Local: http://localhost:5173/", "Serving HTTP on 0.0.0.0 port 8000", "listening on port 3000" → the address of the page.
pub fn local_address(output: &str) -> Option<String> {
    static URL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r#"(?i)\bhttps?://(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\])(?::\d{2,5})?(?:/[^\s"'<>()\[\]]*)?"#).unwrap());
    static PORT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)\b(?:on|at|listening|running|started|serving|server|porta?|in ascolto)\b[^\n]{0,40}?\bporta?[ :=]+(\d{2,5})\b").unwrap());
    // it is said at the start; later lines may name other addresses
    let text = output.char_indices().nth(20_000).map_or(output, |(i, _)| &output[..i]);
    if let Some(m) = URL.find(text) {
        let u = m.as_str().trim_end_matches(['.', ',', ';', ':']);
        return Some(u.replace("://0.0.0.0", "://127.0.0.1").replace("://[::]", "://localhost").replace("://[::1]", "://localhost"));
    }
    let port: u32 = PORT.captures(text)?[1].parse().ok()?;
    (1..65536).contains(&port).then(|| format!("http://localhost:{port}/"))
}

/// Removes terminal colours and keeps only the last state of progress bars (`\r`).
pub fn clean_output(raw: &str) -> String {
    static ANSI: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\x1b(\[[0-9;?]*[ -/]*[@-~]|\][^\x07\x1b]*(\x07|\x1b\\)|[@-Z\\-_])").unwrap());
    let t = ANSI.replace_all(raw, "");
    let mut out = String::with_capacity(t.len());
    for l in t.split_inclusive('\n') {
        let (body, nl) = match l.strip_suffix('\n') { Some(b) => (b.strip_suffix('\r').unwrap_or(b), "\n"), None => (l, "") };
        out.push_str(body.trim_end_matches('\r').rsplit('\r').next().unwrap_or(""));
        out.push_str(nl);
    }
    out
}

/// Beginning and end of a long output, cut at whole lines, with a note about what is missing.
pub fn head_tail(text: &str, head: usize, tail: usize, log: &str) -> String {
    let n = text.chars().count();
    if n <= head + tail + 200 {
        return text.to_string();
    }
    let h: String = text.chars().take(head).collect();
    let h = match h.rfind('\n') { Some(i) if i > 0 => &h[..=i], _ => h.as_str() };
    let t: String = text.chars().skip(n - tail).collect();
    let t = match t.find('\n') { Some(i) if i + 1 < t.len() => &t[i + 1..], _ => t.as_str() };
    let cut = n - h.chars().count() - t.chars().count();
    let nl = if h.ends_with('\n') { "" } else { "\n" };
    format!("{h}{nl}[… {cut} caratteri tolti dal mezzo. Output completo: {log}]\n{t}")
}

/// Commands that only read: no need to look for changed files afterwards.
pub fn only_reads(cmd: &str) -> bool {
    if cmd.contains('>') || cmd.contains('`') || cmd.contains("$(") {
        return false;
    }
    const READ: &[&str] = &[
        "ls", "cat", "head", "tail", "grep", "rg", "wc", "pwd", "echo", "which", "file", "stat", "du", "df", "date", "uname", "whoami",
        "env", "ps", "free", "cd", "true", "test", "diff", "cmp", "sort", "uniq", "cut", "tr", "nproc", "id", "printf",
        "get-childitem", "get-content", "select-string", "get-item", "test-path", "dir", "type", "write-output", "get-location", "get-date", "get-process",
    ];
    cmd.split(['|', ';', '&', '\n']).map(str::trim).filter(|s| !s.is_empty()).all(|s| {
        let mut w = s.split_whitespace();
        let p = w.next().unwrap_or("").to_lowercase();
        READ.contains(&p.as_str()) || p == "git" && matches!(w.next(), Some("status" | "log" | "diff" | "show" | "branch"))
    })
}

#[cfg(any(target_os = "linux", windows))]
pub use desktop::*;

#[cfg(any(target_os = "linux", windows))]
mod desktop {
    use super::*;
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tokio::io::{AsyncRead, AsyncReadExt};

    const KEEP_HEAD: usize = 16 << 10;
    const KEEP_TAIL: usize = 96 << 10;
    const MAX_LOG: u64 = 50 << 20;

    #[derive(Default)]
    struct Out {
        head: Vec<u8>,
        tail: VecDeque<u8>,
        total: u64,
        log: Option<std::fs::File>,
        logged: u64,
    }

    pub struct Job {
        pub id: u32,
        /// The chat that started it: the others do not see it, and its Stop does not touch theirs
        chat: String,
        answer: String,
        pub command: String,
        pub log: PathBuf,
        started: Instant,
        /// It runs inside the fence, around this folder
        fenced: Option<PathBuf>,
        /// Where it runs
        folder: PathBuf,
        /// Its connections
        #[cfg(target_os = "linux")]
        net: Option<Arc<crate::fence::net::Net>>,
        group: Group,
        out: Mutex<Out>,
        code: Mutex<Option<i32>>,
        /// the shell ended (its children may still run)
        ended: AtomicBool,
        ended_after: Mutex<Option<Duration>>,
        stopped: AtomicBool,
        wake: tokio::sync::Notify,
        watch: Mutex<Option<crate::journal::Watch>>,
        /// files changed, once known
        pub changed: AtomicU32,
        /// what it had put where git would have run it, taken away
        undone: Mutex<Vec<String>>,
        hidden: bool,
        /// The model knows that it has ended
        pub told: AtomicBool,
    }

    static JOBS: Mutex<Vec<Arc<Job>>> = Mutex::new(Vec::new());
    static NEXT: AtomicU32 = AtomicU32::new(1);

    /// A command ready to start, and what holds it.
    struct Ready {
        c: tokio::process::Command,
        #[cfg(target_os = "linux")]
        held: Option<crate::fence::Held>,
        #[cfg(target_os = "linux")]
        cage: Option<Cage>,
        #[cfg(target_os = "linux")]
        made: Option<crate::fence::Made>,
    }

    fn shell_command(workspace: &Path, command: &str, chat: &str, reach: &crate::fence::Reach) -> Result<Ready, String> {
        #[cfg(target_os = "linux")]
        let mut r = {
            let mut c = tokio::process::Command::new("bash");
            let cage = Cage::new();
            let door = cage.as_ref().and_then(|c| c.door());
            // its own session: no terminal to ask a password on, and one group to stop
            unsafe {
                c.pre_exec(move || {
                    use std::os::fd::AsRawFd;
                    libc::setsid();
                    if let Some(d) = &door { libc::write(d.as_raw_fd(), c"0".as_ptr() as *const _, 1); }
                    calm();
                    Ok(())
                });
            }
            let (mut held, mut made) = (None, None);
            let mut text = command.to_string();
            if let crate::fence::Reach::Fence { write } = reach {
                let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
                let no = |e: std::io::Error| format!("Error: not executed, the fence around the commands could not be made ({e}).");
                made = Some(crate::fence::Made::new(write, workspace, &home));
                let fence = crate::fence::Fence::new(&home, workspace, &crate::fence::named_places(command, workspace), write).map_err(no)?;
                text = fence.text(command);
                held = Some(fence.hold(c.as_std_mut(), chat, crate::fence::sites::named_in(command)).map_err(no)?);
            }
            c.args(["-lc", &text]);
            Ready { c, held, cage, made }
        };
        #[cfg(windows)]
        let mut r = {
            let mut c = tokio::process::Command::new("powershell.exe");
            let script = format!(
                "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $OutputEncoding=[Text.Encoding]::UTF8; $ProgressPreference='SilentlyContinue'\n{command}\n$__ok=$?; if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}; if (-not $__ok) {{ exit 1 }}"
            );
            c.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &script]);
            c.creation_flags(crate::CREATE_NO_WINDOW);
            let _ = (workspace, chat, reach);
            Ready { c }
        };
        // nobody answers questions or reads a pager here
        for (k, v) in [("NO_COLOR", "1"), ("TERM", "dumb"), ("PAGER", "cat"), ("GIT_PAGER", "cat"), ("GIT_TERMINAL_PROMPT", "0"), ("PYTHONUNBUFFERED", "1"), ("PYTHONIOENCODING", "utf-8")] {
            r.c.env(k, v);
        }
        Ok(r)
    }

    /// The programs of the user come first: these wait when the processor is busy, and are the first to be closed when the
    /// memory ends. Between fork and exec: only system calls.
    #[cfg(target_os = "linux")]
    unsafe fn calm() {
        libc::setpriority(libc::PRIO_PROCESS, 0, 5);
        libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
        let fd = libc::open(c"/proc/self/oom_score_adj".as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
        if fd >= 0 {
            libc::write(fd, c"800".as_ptr() as *const _, 3);
            libc::close(fd);
        }
    }

    impl Out {
        fn add(&mut self, b: &[u8]) {
            self.total += b.len() as u64;
            let room = KEEP_HEAD.saturating_sub(self.head.len()).min(b.len());
            self.head.extend_from_slice(&b[..room]);
            self.tail.extend(&b[room..]);
            let extra = self.tail.len().saturating_sub(KEEP_TAIL);
            self.tail.drain(..extra);
            if self.logged < MAX_LOG {
                if let Some(f) = &mut self.log {
                    let _ = std::io::Write::write_all(f, b);
                }
                self.logged += b.len() as u64;
            }
        }

        fn text(&self) -> String {
            let kept = (self.head.len() + self.tail.len()) as u64;
            let mut v = self.head.clone();
            if self.total > kept {
                v.extend_from_slice(format!("\n[… {} byte tolti dal mezzo]\n", self.total - kept).as_bytes());
            }
            v.extend(self.tail.iter());
            clean_output(&String::from_utf8_lossy(&v))
        }
    }

    async fn pump(job: Arc<Job>, mut r: impl AsyncRead + Unpin) {
        let mut buf = vec![0u8; 16 << 10];
        while let Ok(n) = r.read(&mut buf).await {
            if n == 0 { break; }
            job.out.lock().unwrap_or_else(|e| e.into_inner()).add(&buf[..n]);
        }
    }

    /// Where the whole outputs are. The old ones go away.
    fn log_dir() -> PathBuf {
        static TIDY: std::sync::Once = std::sync::Once::new();
        let d = crate::fence::for_agent("comandi");
        let _ = std::fs::create_dir_all(&d);
        TIDY.call_once(|| {
            let old = |e: &std::fs::DirEntry| e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a > Duration::from_secs(2 * 86_400)));
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten().filter(old) { let _ = std::fs::remove_file(e.path()); }
        });
        d
    }

    /// What else a command is started with.
    #[derive(Default)]
    pub struct Extra {
        /// An empty value takes the variable away
        pub env: Vec<(String, String)>,
        /// An open socket of the app that goes to it
        #[cfg(target_os = "linux")]
        pub door: Option<std::os::fd::RawFd>,
        /// It serves the app (the screen of the agent): it is not among the commands, and changes no file of the user
        pub hidden: bool,
    }

    /// Starts a command for a chat, as far as it may go. It belongs to the job list until it ends (or is stopped).
    pub async fn start(workspace: &Path, command: &str, chat: &str, reach: &crate::fence::Reach) -> Result<Arc<Job>, String> {
        start_with(workspace, command, chat, reach, Extra::default()).await
    }

    pub async fn start_with(workspace: &Path, command: &str, chat: &str, reach: &crate::fence::Reach, extra: Extra) -> Result<Arc<Job>, String> {
        if command.trim().is_empty() {
            return Err("Errore: il comando è vuoto.".into());
        }
        let free = *reach == crate::fence::Reach::Free;
        let (watch, git) = if extra.hidden || only_reads(command) {
            (None, None)
        } else {
            let (ws, answer) = (workspace.to_path_buf(), crate::journal::answer());
            // with full access, or a yes to go out, what it does to git is what the user wants
            tokio::task::spawn_blocking(move || (Some(crate::journal::global().watch(&ws, answer)), (!free).then(|| crate::gitguard::before(&ws)))).await.unwrap_or_default()
        };
        let mut ready = shell_command(workspace, command, chat, reach)?;
        for (k, v) in &extra.env { if v.is_empty() { ready.c.env_remove(k); } else { ready.c.env(k, v); } }
        #[cfg(target_os = "linux")]
        if let Some(d) = extra.door { unsafe { ready.c.pre_exec(move || if libc::fcntl(d, libc::F_SETFD, 0) == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }); } }
        let mut child = ready.c
            .current_dir(workspace)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Errore avvio shell: {e}"))?;
        #[cfg(target_os = "linux")]
        let (net, group, made) = (ready.held.as_ref().map(|h| h.follow()), Group::of(&child, ready.cage.take()), ready.made.take());
        #[cfg(windows)]
        let group = Group::of(&child);
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = log_dir();
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let log = dir.join(format!("{}-{id}.log", std::process::id()));
        let job = Arc::new(Job {
            id,
            chat: chat.to_string(),
            answer: crate::journal::answer(),
            command: command.to_string(),
            out: Mutex::new(Out { log: std::fs::File::create(&log).ok(), ..Default::default() }),
            log,
            fenced: matches!(reach, crate::fence::Reach::Fence { .. }).then(|| workspace.to_path_buf()),
            folder: workspace.to_path_buf(),
            #[cfg(target_os = "linux")]
            net,
            started: Instant::now(),
            group,
            code: Mutex::new(None),
            ended: AtomicBool::new(false),
            ended_after: Mutex::new(None),
            stopped: AtomicBool::new(false),
            wake: tokio::sync::Notify::new(),
            watch: Mutex::new(watch),
            changed: AtomicU32::new(0),
            undone: Mutex::default(),
            hidden: extra.hidden,
            told: AtomicBool::new(false),
        });
        {
            let mut l = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            // finished jobs stay readable for a while (the last 20)
            let done: Vec<u32> = l.iter().filter(|j| !j.alive()).map(|j| j.id).collect();
            if done.len() > 20 {
                let drop = &done[..done.len() - 20];
                l.retain(|j| !drop.contains(&j.id));
            }
            l.push(job.clone());
        }
        let (o, e) = (child.stdout.take(), child.stderr.take());
        let (j, ws) = (job.clone(), workspace.to_path_buf());
        tokio::spawn(async move {
            let ro = tokio::spawn(pump(j.clone(), o.unwrap()));
            let re = tokio::spawn(pump(j.clone(), e.unwrap()));
            let code = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(-1);
            // the last lines are still in the pipes; a server left in the background keeps them open
            let _ = tokio::time::timeout(Duration::from_millis(1500), async { let _ = ro.await; let _ = re.await; }).await;
            *j.code.lock().unwrap_or_else(|e| e.into_inner()) = Some(code);
            *j.ended_after.lock().unwrap_or_else(|e| e.into_inner()) = Some(j.started.elapsed());
            let w = j.watch.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(w) = w {
                let cmd = j.command.clone();
                let n = tokio::task::spawn_blocking(move || crate::journal::global().changed_since(w, &cmd)).await.unwrap_or(0);
                j.changed.store(n as u32, Ordering::SeqCst);
            }
            #[cfg(target_os = "linux")]
            drop(made);
            if let Some(g) = git {
                let (w, first) = (ws.clone(), g.clone());
                *j.undone.lock().unwrap_or_else(|e| e.into_inner()) = tokio::task::spawn_blocking(move || crate::gitguard::put_back(&w, &first)).await.unwrap_or_default();
                // who stays on in the background could try again when nobody looks
                if j.group.alive() {
                    let k = j.clone();
                    tokio::spawn(async move {
                        while k.group.alive() { tokio::time::sleep(Duration::from_secs(2)).await; let (w, g) = (ws.clone(), g.clone()); let _ = tokio::task::spawn_blocking(move || crate::gitguard::put_back(&w, &g)).await; }
                    });
                }
            }
            if !j.group.alive() { j.group.tidy(); }
            j.ended.store(true, Ordering::SeqCst);
            j.wake.notify_waiters();
        });
        Ok(job)
    }

    impl Job {
        pub fn ended(&self) -> bool {
            self.ended.load(Ordering::SeqCst)
        }
        /// Still running, or something it started is (a server left in the background).
        pub fn alive(&self) -> bool {
            !self.ended() || self.group.alive()
        }
        pub fn output(&self) -> String {
            self.out.lock().unwrap_or_else(|e| e.into_inner()).text()
        }
        fn seconds(&self) -> u64 {
            self.ended_after.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(|| self.started.elapsed()).as_secs()
        }
        pub fn info(&self) -> JobInfo {
            JobInfo { id: self.id, chat: self.chat.clone(), answer: self.answer.clone(), command: self.command.clone(), seconds: self.started.elapsed().as_secs(), running: self.alive(), url: local_address(&self.output()) }
        }

        /// Ends when the command does, or after `max`.
        pub async fn wait(&self, max: Duration) -> bool {
            let end = Instant::now() + max;
            loop {
                let woken = self.wake.notified();
                tokio::pin!(woken);
                woken.as_mut().enable();
                if self.ended() {
                    return true;
                }
                if tokio::time::timeout_at(end.into(), woken).await.is_err() {
                    return self.ended();
                }
            }
        }

        /// Closes the command and everything it started: kindly first, then for real.
        pub async fn stop(&self) {
            self.stopped.store(true, Ordering::SeqCst);
            self.group.ask();
            for _ in 0..15 {
                if !self.group.alive() { break; }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            self.group.kill();
            self.wait(Duration::from_secs(4)).await;
            self.group.tidy();
        }

        /// It goes on while the agent does something else: what it has changed until now goes in the journal, and from here on
        /// it is another count (`go_on`), or none: what the user does later with their files is not of the agent.
        pub async fn note_files(&self, go_on: bool) {
            let Some(w) = self.watch.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
            let (ws, cmd, answer) = (self.folder.clone(), self.command.clone(), crate::journal::answer());
            let next = tokio::task::spawn_blocking(move || {
                crate::journal::global().changed_since(w, &cmd);
                go_on.then(|| crate::journal::global().watch(&ws, answer))
            }).await.ok().flatten();
            *self.watch.lock().unwrap_or_else(|e| e.into_inner()) = next;
            // it has ended meanwhile: nobody else would look at the new count
            if self.ended() {
                let last = self.watch.lock().unwrap_or_else(|e| e.into_inner()).take();
                let cmd = self.command.clone();
                if let Some(w) = last { let _ = tokio::task::spawn_blocking(move || crate::journal::global().changed_since(w, &cmd)).await; }
            }
        }

        /// Where it could not connect.
        pub fn refused(&self) -> Vec<String> {
            #[cfg(target_os = "linux")]
            return self.net.as_ref().map(|n| n.refused()).unwrap_or_default();
            #[cfg(windows)]
            vec![]
        }

        /// What the model reads: how it went, then the output (beginning and end).
        pub fn report(&self) -> String {
            let raw = self.output();
            let out = head_tail(raw.trim_end(), HEAD_CHARS, TAIL_CHARS, &self.log.to_string_lossy());
            let out = if out.trim().is_empty() { "(nessun output)".to_string() } else { out };
            let secs = self.seconds();
            let head = if self.stopped.load(Ordering::SeqCst) {
                format!("Comando #{} fermato dopo {secs} s.", self.id)
            } else if !self.ended() {
                format!("Il comando #{0} è ancora in esecuzione da {secs} s e continua in background. Usa shell_job con id {0}: action \"wait\" per aspettarlo, \"status\" per leggere l'output, \"stop\" per fermarlo.", self.id)
            } else {
                let mut h = format!("Exit code: {}", self.code.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or(-1));
                if secs >= 5 { h.push_str(&format!(" · {secs} s")); }
                if self.group.alive() {
                    h.push_str(&format!("\nAlcuni programmi avviati restano accesi in background (comando #{0}): per chiuderli usa shell_job con id {0} e action \"stop\".", self.id));
                }
                h
            };
            let failed = self.ended() && *self.code.lock().unwrap_or_else(|e| e.into_inner()) != Some(0);
            let note = self.fenced.as_ref().and_then(|ws| crate::fence::note(&raw, ws, &self.refused(), failed || !self.ended())).map(|n| format!("\n{n}")).unwrap_or_default();
            let undone = self.undone.lock().unwrap_or_else(|e| e.into_inner());
            let git = if undone.is_empty() { String::new() } else { format!("\n(Taken away because git would run it later, outside of the fence: {}. If the user wants it, tell them how to put it there themselves.)", undone.join(", ")) };
            format!("{head}\n{out}{note}{git}")
        }

        pub fn succeeded(&self) -> bool {
            self.ended() && *self.code.lock().unwrap_or_else(|e| e.into_inner()) == Some(0)
        }
    }

    pub fn job(id: u32) -> Option<Arc<Job>> {
        JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|j| j.id == id).cloned()
    }

    /// A job of this chat; without a number (the agent forgot it) the newest one, better if still running.
    pub fn job_of(chat: &str, id: Option<u32>) -> Option<Arc<Job>> {
        let l = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        let mut own = l.iter().rev().filter(|j| j.chat == chat && !j.hidden);
        match id {
            Some(n) => own.find(|j| j.id == n).cloned(),
            None => own.clone().find(|j| j.alive()).or_else(|| own.next()).cloned(),
        }
    }

    pub fn running() -> Vec<JobInfo> {
        JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|j| j.alive() && !j.hidden).map(|j| j.info()).collect()
    }

    /// The answer ends: the commands it leaves running are not followed any more.
    pub async fn answer_ends(chat: &str) {
        let l: Vec<Arc<Job>> = JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|j| j.chat == chat && !j.ended()).cloned().collect();
        for j in l { j.note_files(false).await; }
    }

    /// Closes everything a chat left running.
    pub async fn stop_of(chat: &str) {
        let l: Vec<Arc<Job>> = JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|j| j.chat == chat && j.alive()).cloned().collect();
        futures_util::future::join_all(l.iter().map(|j| j.stop())).await;
    }

    /// What was started in a folder that is about to go away.
    pub async fn stop_in(dir: &Path) {
        let l: Vec<Arc<Job>> = JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|j| j.folder.starts_with(dir) && j.alive()).cloned().collect();
        futures_util::future::join_all(l.iter().map(|j| j.stop())).await;
    }

    /// The app is closing: nothing it started stays behind.
    pub fn kill_all_now() {
        let l: Vec<Arc<Job>> = JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|j| j.alive()).cloned().collect();
        if l.is_empty() { return; }
        for j in &l { j.group.ask(); }
        std::thread::sleep(Duration::from_millis(400));
        for j in &l { j.group.kill(); }
        for j in &l { j.group.tidy(); }
    }

    /// Who listens on a port of this computer: only programs the agent has started (`true`), others too (`false`), nobody
    /// (`None`, also where it cannot be known). `ip`: who would answer there; none = on any address. `by`: a process of the
    /// agent that asks: what is in its session is its own.
    pub fn own_port(ip: Option<std::net::IpAddr>, port: u16, by: Option<i32>) -> Option<bool> {
        #[cfg(target_os = "linux")]
        {
            let l = listeners(port);
            let mut l = l.iter().filter(|(at, _)| ip.is_none_or(|ip| ip.is_unspecified() || at.is_unspecified() || *at == ip)).map(|x| &x.1).peekable();
            l.peek()?;
            if crate::preview::serves(port) { return Some(true); }
            let own: std::collections::HashSet<String> = {
                let mut pids: Vec<i32> = JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|j| j.alive()).flat_map(|j| j.group.pids()).collect();
                let session = by.map(|p| unsafe { libc::getsid(p) }).filter(|s| *s > 1 && *s != unsafe { libc::getsid(0) });
                pids.extend(everybody().filter(|p| session.is_some_and(|s| unsafe { libc::getsid(*p) } == s)));
                pids.iter().flat_map(|p| std::fs::read_dir(format!("/proc/{p}/fd")).into_iter().flatten().flatten()).filter_map(|e| Some(std::fs::read_link(e.path()).ok()?.to_string_lossy().to_string())).collect()
            };
            Some(l.all(|s| own.contains(s)))
        }
        #[cfg(windows)]
        {
            let _ = (ip, port, by);
            None
        }
    }

    #[cfg(target_os = "linux")]
    fn everybody() -> impl Iterator<Item = i32> {
        std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok())
    }

    /// The programs that listen on a port: the address, and the name their socket has among the open files.
    #[cfg(target_os = "linux")]
    fn listeners(port: u16) -> Vec<(std::net::IpAddr, String)> {
        let ip = |h: &str| -> Option<std::net::IpAddr> {
            let b: Vec<u8> = (0..h.len() / 8).filter_map(|i| u32::from_str_radix(h.get(i * 8..i * 8 + 8)?, 16).ok()).flat_map(|w| w.to_ne_bytes()).collect();
            match b.len() {
                4 => Some(<[u8; 4]>::try_from(b).ok()?.into()),
                16 => Some(std::net::IpAddr::from(<[u8; 16]>::try_from(b).ok()?).to_canonical()),
                _ => None,
            }
        };
        ["/proc/net/tcp", "/proc/net/tcp6"].iter().flat_map(|f| {
            std::fs::read_to_string(f).unwrap_or_default().lines().skip(1).filter_map(|l| {
                let w: Vec<&str> = l.split_whitespace().collect();
                let (at, p) = w.get(1)?.split_once(':')?;
                (*w.get(3)? == "0A" && u16::from_str_radix(p, 16).ok()? == port).then_some((ip(at)?, format!("socket:[{}]", w.get(9)?)))
            }).collect::<Vec<_>>()
        }).collect()
    }

    /// A program that stays open and talks through its pipes (a plugin): it closes with everything it started.
    pub struct Owned(Group);
    impl Owned {
        pub fn stop(&self) {
            self.0.kill();
        }
    }
    impl Drop for Owned {
        fn drop(&mut self) {
            self.0.kill();
        }
    }
    /// `inside`: it writes only in a folder of its own with this name and in the ones its command names (the user has written
    /// it), and has the keys they gave it, not the others. On the net it goes where it wants: that is its work.
    pub fn spawn_owned(command: &str, env: &[(String, String)], inside: Option<&str>) -> Result<(tokio::process::Child, Owned), String> {
        #[cfg(target_os = "linux")]
        let Ready { mut c, cage, held, made } = match inside.filter(|_| crate::fence::available()) {
            None => shell_command(Path::new("/"), command, "", &crate::fence::Reach::Free)?,
            Some(name) => {
                let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
                let home = PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache/daemon-agent/plugin").join(name);
                std::fs::create_dir_all(&home).map_err(|e| format!("Il programma del plugin non parte: {e}"))?;
                let mut r = shell_command(&home, command, "", &crate::fence::Reach::Fence { write: crate::fence::named_places(command, &home) })?;
                if let Some(h) = &mut r.held { h.everywhere(command); }
                r.c.current_dir(&home);
                r
            }
        };
        #[cfg(windows)]
        let _ = inside;
        // npx, uvx and the like are .cmd files: cmd.exe finds them, and leaves the pipes alone
        #[cfg(windows)]
        let mut c = {
            let mut c = tokio::process::Command::new("cmd.exe");
            c.raw_arg(format!("/D /S /C \"{command}\""));
            c.creation_flags(crate::CREATE_NO_WINDOW);
            c
        };
        let child = c
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Il programma del plugin non parte: {e}"))?;
        #[cfg(target_os = "linux")]
        drop(made);
        #[cfg(target_os = "linux")]
        if let Some(h) = &held { h.follow(); }
        #[cfg(target_os = "linux")]
        let group = Group::of(&child, cage);
        #[cfg(windows)]
        let group = Group::of(&child);
        Ok((child, Owned(group)))
    }

    // ---------------------------------------------------------------- the group of processes of a command

    #[cfg(target_os = "linux")]
    struct Group(i32, Option<Cage>);
    #[cfg(target_os = "linux")]
    impl Group {
        fn of(c: &tokio::process::Child, cage: Option<Cage>) -> Self {
            Group(c.id().map(|p| p as i32).unwrap_or(0), cage)
        }
        fn signal(&self, s: i32) -> bool {
            self.0 > 1 && unsafe { libc::kill(-self.0, s) } == 0
        }
        fn caged(&self) -> Vec<i32> {
            self.1.as_ref().map(|c| c.pids()).unwrap_or_default()
        }
        fn pids(&self) -> Vec<i32> {
            let l = self.caged();
            if !l.is_empty() { return l; }
            everybody().filter(|p| self.0 > 1 && unsafe { libc::getpgid(*p) } == self.0).collect()
        }
        fn alive(&self) -> bool {
            self.signal(0) || !self.caged().is_empty()
        }
        fn ask(&self) {
            self.signal(libc::SIGTERM);
            // the ones that have left the session
            for p in self.caged() {
                if unsafe { libc::getpgid(p) } != self.0 { unsafe { libc::kill(p, libc::SIGTERM); } }
            }
        }
        fn kill(&self) {
            if let Some(c) = &self.1 { c.kill(); }
            self.signal(libc::SIGKILL);
        }
        /// Nothing is left of it: neither is its place.
        fn tidy(&self) {
            if let Some(c) = &self.1 { c.remove(); }
        }
    }

    /// A place among the groups of the system (cgroup) for what a command starts: also who leaves its session stays in it,
    /// it closes all together, and has a limit of memory and of programs.
    #[cfg(target_os = "linux")]
    struct Cage(PathBuf);
    #[cfg(target_os = "linux")]
    impl Cage {
        fn new() -> Option<Cage> {
            static NEXT: AtomicU32 = AtomicU32::new(1);
            let mine = std::fs::read_to_string("/proc/self/cgroup").ok()?;
            let own = Path::new("/sys/fs/cgroup").join(mine.lines().find_map(|l| l.strip_prefix("0::/"))?);
            let name = format!("daemon-agent-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst));
            // next to the one of the app the limits work; inside it, where the system wants it there, only the rest
            [own.parent()?.to_path_buf(), own.clone()].into_iter().find_map(|d| {
                let d = d.join(&name);
                std::fs::create_dir(&d).ok()?;
                let c = Cage(d);
                if c.door().is_none() || !c.0.join("cgroup.kill").exists() {
                    c.remove();
                    return None;
                }
                let ram = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) as i64 * libc::sysconf(libc::_SC_PAGESIZE) as i64 };
                for (k, v) in [("memory.max", ram / 4 * 3), ("memory.oom.group", 1), ("pids.max", 4096)] { let _ = std::fs::write(c.0.join(k), v.to_string()); }
                Some(c)
            })
        }
        fn door(&self) -> Option<std::fs::File> {
            std::fs::OpenOptions::new().write(true).open(self.0.join("cgroup.procs")).ok()
        }
        fn pids(&self) -> Vec<i32> {
            std::fs::read_to_string(self.0.join("cgroup.procs")).unwrap_or_default().lines().filter_map(|l| l.parse().ok()).collect()
        }
        fn kill(&self) {
            let _ = std::fs::write(self.0.join("cgroup.kill"), "1");
        }
        fn remove(&self) {
            if std::fs::remove_dir(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            let dir = self.0.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    for _ in 0..40 {
                        if std::fs::remove_dir(&dir).is_ok() || !dir.exists() { return; }
                        std::thread::sleep(Duration::from_millis(3));
                    }
                });
            } else {
                // who has just been closed needs a moment to go
                for _ in 0..40 {
                    if std::fs::remove_dir(&dir).is_ok() || !dir.exists() { return; }
                    std::thread::sleep(Duration::from_millis(3));
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    impl Drop for Cage {
        fn drop(&mut self) { self.remove(); }
    }

    #[cfg(windows)]
    struct Group(windows::Win32::Foundation::HANDLE);
    #[cfg(windows)]
    unsafe impl Send for Group {}
    #[cfg(windows)]
    unsafe impl Sync for Group {}
    #[cfg(windows)]
    impl Group {
        fn of(c: &tokio::process::Child) -> Self {
            use windows::Win32::Foundation::HANDLE;
            use windows::Win32::System::JobObjects::*;
            unsafe {
                let Ok(job) = CreateJobObjectW(None, None) else { return Group(HANDLE::default()) };
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let _ = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of_val(&info) as u32);
                if let Some(h) = c.raw_handle() {
                    let _ = AssignProcessToJobObject(job, HANDLE(h as _));
                }
                Group(job)
            }
        }
        fn alive(&self) -> bool {
            use windows::Win32::System::JobObjects::*;
            if self.0.is_invalid() { return false; }
            let mut i = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            unsafe {
                QueryInformationJobObject(Some(self.0), JobObjectBasicAccountingInformation, &mut i as *mut _ as *mut _, std::mem::size_of_val(&i) as u32, None).is_ok() && i.ActiveProcesses > 0
            }
        }
        /// Console programs without a window cannot be asked: `kill` closes them.
        fn ask(&self) {
            self.kill();
        }
        fn tidy(&self) {}
        fn kill(&self) {
            if !self.0.is_invalid() {
                let _ = unsafe { windows::Win32::System::JobObjects::TerminateJobObject(self.0, 1) };
            }
        }
    }
    #[cfg(windows)]
    impl Drop for Group {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::fence::Reach;

        fn sh(linux: &str, win: &str) -> String {
            if cfg!(windows) { win.to_string() } else { linux.to_string() }
        }
        fn ws() -> PathBuf {
            let d = std::env::temp_dir().join(format!("daemon-shell-{}", uuid::Uuid::new_v4().simple()));
            std::fs::create_dir_all(&d).unwrap();
            d
        }
        async fn run(cmd: &str) -> Arc<Job> {
            let j = start(&ws(), cmd, "c", &Reach::Free).await.unwrap();
            assert!(j.wait(Duration::from_secs(40)).await, "{cmd}");
            j
        }

        #[tokio::test]
        async fn output_and_exit_code() {
            let j = run(&sh("echo 'perché \"no\" €'; echo male >&2; exit 3", "Write-Output 'perché \"no\" €'; [Console]::Error.WriteLine('male'); cmd /c exit 3")).await;
            let r = j.report();
            assert!(r.starts_with("Exit code: 3") && r.contains("perché \"no\" €") && r.contains("male"), "{r}");
            assert!(!j.succeeded());
        }

        #[tokio::test]
        async fn the_end_of_a_long_output_is_what_the_model_reads() {
            let j = run(&sh("echo INIZIO; seq 1 30000; echo 'error: ecco il motivo'", "'INIZIO'; 1..30000; 'error: ecco il motivo'")).await;
            let r = j.report();
            assert!(r.contains("INIZIO") && r.trim_end().ends_with("error: ecco il motivo") && r.contains("caratteri tolti"), "{}", &r[..300]);
            assert!(r.chars().count() < HEAD_CHARS + TAIL_CHARS + 500);
            let full = std::fs::read_to_string(&j.log).unwrap();
            assert!(full.lines().filter(|l| l.trim() == "15000").count() == 1, "the log has everything");
        }

        #[tokio::test]
        async fn a_long_command_goes_on_and_can_be_waited_for() {
            let j = start(&ws(), &sh("echo parto; sleep 3; echo finito", "'parto'; Start-Sleep 3; 'finito'"), "c", &Reach::Free).await.unwrap();
            assert!(!j.wait(Duration::from_millis(1200)).await);
            assert!(j.report().contains("ancora in esecuzione"));
            assert!(j.wait(Duration::from_secs(40)).await);
            let r = j.report();
            assert!(r.starts_with("Exit code: 0") && r.contains("finito"), "{r}");
        }

        #[tokio::test]
        async fn stop_closes_the_children_too() {
            // the grandchild writes a file after 4 s: it must never do it
            let d = ws();
            let cmd = sh("(sleep 4; echo x > tardi.txt) & sleep 60", "Start-Process -NoNewWindow powershell -ArgumentList '-NoProfile','-Command','Start-Sleep 6; Set-Content tardi.txt x'; Start-Sleep 60");
            let j = start(&d, &cmd, "c", &Reach::Free).await.unwrap();
            assert!(!j.wait(Duration::from_millis(1500)).await);
            let t = Instant::now();
            j.stop().await;
            assert!(t.elapsed() < Duration::from_secs(6) && !j.alive());
            assert!(j.report().contains("fermato"));
            tokio::time::sleep(Duration::from_secs(5)).await;
            assert!(!d.join("tardi.txt").exists());
        }

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn a_server_left_in_the_background_is_known_and_stoppable() {
            let j = start(&ws(), "sleep 300 & echo avviato", "c", &Reach::Free).await.unwrap();
            assert!(j.wait(Duration::from_secs(10)).await, "the shell itself ends");
            assert!(j.alive());
            assert!(j.report().contains("restano accesi"), "{}", j.report());
            assert!(running().iter().any(|x| x.id == j.id));
            j.stop().await;
            assert!(!j.alive());
        }

        /// Everything there is in a folder: the files with their text and permissions, the folders.
        #[cfg(target_os = "linux")]
        fn tree(d: &Path) -> std::collections::BTreeMap<String, String> {
            use std::os::unix::fs::PermissionsExt;
            let (mut out, mut next) = (std::collections::BTreeMap::new(), vec![d.to_path_buf()]);
            while let Some(x) = next.pop() {
                for e in std::fs::read_dir(x).unwrap().flatten() {
                    let (p, t) = (e.path(), e.file_type().unwrap());
                    let what = if t.is_dir() { next.push(p.clone()); "folder".into() } else if t.is_symlink() { format!("link {:?}", std::fs::read_link(&p)) } else {
                        let b = std::fs::read(&p).unwrap();
                        format!("{:o} {} {}", p.metadata().unwrap().permissions().mode() & 0o777, b.len(), String::from_utf8_lossy(&b[..b.len().min(60)]))
                    };
                    out.insert(p.strip_prefix(d).unwrap().display().to_string(), what);
                }
            }
            out
        }

        /// «Riavvolgi» with real files: what the tools and the commands of the agent have done goes away, answer by answer.
        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn going_back_puts_the_real_files_back() {
            use crate::{harness, journal};
            use std::os::unix::fs::PermissionsExt;
            let d = ws().canonicalize().unwrap();
            for (f, t) in [("a.txt", "A"), ("via.txt", "V"), ("sub/x.md", "X"), ("sub2/deep/z.txt", "Z"), ("script.sh", "#!/bin/sh\n"), ("con spazio/è.txt", "è")] {
                std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
                std::fs::write(d.join(f), t).unwrap();
            }
            std::fs::set_permissions(d.join("script.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(d.join("foto.bin"), vec![7u8; 3 << 20]).unwrap();
            let id = |n: u32| format!("back-{}-{n}", d.file_name().unwrap().to_string_lossy());
            let (m1, m2, m3) = (id(1), id(2), id(3));
            let sh = |c: &'static str| { let d = d.clone(); async move { let j = start(&d, c, "back", &Reach::inside()).await.unwrap(); assert!(j.wait(Duration::from_secs(20)).await); assert!(j.succeeded(), "{}", j.report()); } };
            let start_tree = tree(&d);
            // the tools
            journal::for_answer(&m1, async {
                harness::tool_write_file(&d, "nuovo.txt", "n").unwrap();
                harness::tool_write_file(&d, "molto/dentro/n.txt", "n").unwrap();
                harness::tool_edit_file_multi(&d, "a.txt", &[("A".into(), "B".into())], false).unwrap();
                harness::tool_edit_file_multi(&d, "sub/../a.txt", &[("B".into(), "C".into())], false).unwrap();
            }).await;
            let after_1 = tree(&d);
            assert_eq!(after_1["a.txt"], "644 1 C");
            // a command: changes, deletes, renames, makes, replaces
            journal::for_answer(&m2, async {
                sh("echo due >> a.txt; /usr/bin/rm via.txt script.sh; mv sub/x.md sub/y.md; mkdir -p creata/dentro solo; echo k > creata/dentro/k; head -c 100 foto.bin > t && mv t foto.bin; /usr/bin/rm -r sub2; echo f > 'con spazio/è.txt'").await;
                harness::tool_write_file(&d, "creata/dopo.txt", "x").unwrap();
            }).await;
            let after_2 = tree(&d);
            assert!(after_2 != after_1 && after_2.contains_key("solo") && !after_2.contains_key("via.txt"));
            journal::for_answer(&m3, sh("echo tre > a.txt; ln -s a.txt link; echo x > nuovo.txt")).await;
            // one answer at a time, from the last
            let back = |l: &[&String]| journal::global().rewind(&l.iter().map(|x| x.to_string()).collect::<Vec<_>>());
            assert_eq!(back(&[&m3]).1, Vec::<String>::new());
            std::fs::remove_file(d.join("link")).unwrap(); // a link has no text to keep: it stays
            assert_eq!(tree(&d), after_2);
            assert_eq!(back(&[&m2]).1, Vec::<String>::new());
            assert_eq!(tree(&d), after_1);
            assert_eq!(back(&[&m1]).1, Vec::<String>::new());
            assert_eq!(tree(&d), start_tree);
            assert_eq!(back(&[&m1, &m2, &m3]), (0, vec![]), "nothing left");
            // and all together, from the end to the beginning
            let (m4, m5) = (id(4), id(5));
            journal::for_answer(&m4, sh("echo 4 > a.txt; echo 4 > quattro.txt; /usr/bin/rm sub/x.md")).await;
            journal::for_answer(&m5, sh("echo 5 > a.txt; /usr/bin/rm quattro.txt; echo 5 > sub/x.md; mkdir -p p/q; echo 5 > p/q/r")).await;
            assert_eq!(back(&[&m4, &m5]).1, Vec::<String>::new());
            assert_eq!(tree(&d), start_tree);
            std::fs::remove_dir_all(d).unwrap();
        }

        /// A server left on: what it has done until the end of the answer is of the agent, what the user does later is not.
        #[tokio::test]
        async fn what_the_user_does_next_to_a_server_is_theirs() {
            let d = ws();
            std::fs::write(d.join("mio.txt"), "prima").unwrap();
            let id = format!("server-{}", d.file_name().unwrap().to_string_lossy());
            let j = crate::journal::for_answer(&id, async {
                let j = start(&d, &sh("echo x > del-server.txt; sleep 30", "Set-Content del-server.txt x; Start-Sleep 30"), "server", &Reach::Free).await.unwrap();
                for _ in 0..80 { if d.join("del-server.txt").metadata().is_ok_and(|m| m.len() > 0) { break; } tokio::time::sleep(Duration::from_millis(100)).await; }
                j.note_files(true).await; // the agent goes on
                answer_ends("server").await;
                j
            }).await;
            std::fs::write(d.join("mio.txt"), "scritto dall'utente").unwrap();
            j.stop().await;
            assert_eq!(crate::journal::global().rewind(&[id]), (1, vec![]));
            assert!(!d.join("del-server.txt").exists());
            assert_eq!(std::fs::read_to_string(d.join("mio.txt")).unwrap(), "scritto dall'utente");
            std::fs::remove_dir_all(d).unwrap();
        }

        /// The Stop of a chat closes only its own commands, and a chat does not reach those of another one.
        #[tokio::test]
        async fn each_chat_has_its_own_commands() {
            let long = sh("sleep 60", "Start-Sleep 60");
            let (a, b) = (start(&ws(), &long, "uno", &Reach::Free).await.unwrap(), start(&ws(), &long, "due", &Reach::Free).await.unwrap());
            assert_eq!(job_of("uno", None).map(|j| j.id), Some(a.id), "the newest of its own");
            assert!(job_of("uno", Some(b.id)).is_none() && job_of("tre", None).is_none());
            assert_eq!(job_of("due", Some(b.id)).map(|j| j.id), Some(b.id));
            stop_of("uno").await;
            assert!(!a.alive() && b.alive());
            assert_eq!(running().iter().find(|j| j.id == b.id).map(|j| j.chat.as_str()), Some("due"));
            stop_of("due").await;
            assert!(!b.alive());
        }
    }
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("shell::local_address", |s| { local_address(s); }),
        ("shell::output", |s| { let c = clean_output(s); head_tail(&c, 20, 20, "log"); head_tail(&c.repeat(9), 90, 90, "log"); }),
    ]
}

#[cfg(test)]
mod text_tests {
    use super::*;

    #[test]
    fn the_page_a_server_serves() {
        let of = |s: &str| local_address(&clean_output(s)).unwrap_or_default();
        assert_eq!(of("Serving HTTP on 0.0.0.0 port 8000 (http://0.0.0.0:8000/) ..."), "http://127.0.0.1:8000/");
        assert_eq!(of("  \x1b[32m➜\x1b[39m  \x1b[1mLocal\x1b[22m:   \x1b[36mhttp://localhost:\x1b[1m5173\x1b[22m/\x1b[39m\n  ➜  Network: use --host"), "http://localhost:5173/");
        assert_eq!(of(" * Running on http://127.0.0.1:5000\nPress CTRL+C to quit"), "http://127.0.0.1:5000");
        assert_eq!(of("Server listening on port 3000"), "http://localhost:3000/");
        assert_eq!(of("Server in ascolto sulla porta 4321."), "http://localhost:4321/");
        assert_eq!(of("Serving HTTP on :: port 8000 (http://[::]:8000/) ..."), "http://localhost:8000/");
        for no in ["compiled 12 files in 300 ms", "see https://example.com/docs", "port of the library to Rust 2021", "listening on port 99999", ""] {
            assert_eq!(of(no), "", "{no}");
        }
    }

    #[test]
    fn progress_bars_and_colours() {
        assert_eq!(clean_output("\x1b[31mrosso\x1b[0m\r\n 10%\r 50%\r100%\nfine"), "rosso\n100%\nfine");
        assert_eq!(clean_output("a\r"), "a");
    }

    #[test]
    fn reading_commands() {
        for c in ["ls -la | grep x", "git status", "cat a && head b", "Get-ChildItem"] { assert!(only_reads(c), "{c}"); }
        for c in ["echo x > a", "git checkout .", "make", "cat a | tee b", "echo $(rm x)"] { assert!(!only_reads(c), "{c}"); }
    }

    #[test]
    fn short_outputs_are_whole() {
        assert_eq!(head_tail("ciao\n", 10, 10, "l"), "ciao\n");
        let t: String = (0..1000).map(|i| format!("riga {i}\n")).collect();
        let r = head_tail(&t, 100, 200, "file.log");
        assert!(r.starts_with("riga 0\n") && r.ends_with("riga 999\n") && r.contains("file.log"));
    }
}
