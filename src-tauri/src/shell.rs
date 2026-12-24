//! Commands of the agent (`run_shell`, `shell_job`): bash on Linux, PowerShell on Windows.
//!
//! - The output is read while the command runs (shown live) and kept in full in a log file; the model gets the
//!   beginning and above all the END, where errors are (idea from Pi, MIT).
//! - A command that takes longer than its time is not killed: it goes on in the background as a numbered job the
//!   agent can wait for, read or stop (idea from jcode, MIT). Servers start in the background right away.
//! - Everything a command starts belongs to it (a session on Linux, a job object on Windows): stopping it closes
//!   the children too, not only the shell.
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
    /// The chat that started it
    pub chat: String,
    pub command: String,
    pub seconds: u64,
    pub running: bool,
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
        pub command: String,
        pub log: PathBuf,
        started: Instant,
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
    }

    static JOBS: Mutex<Vec<Arc<Job>>> = Mutex::new(Vec::new());
    static NEXT: AtomicU32 = AtomicU32::new(1);

    fn shell_command(command: &str) -> tokio::process::Command {
        #[cfg(target_os = "linux")]
        let mut c = {
            let mut c = tokio::process::Command::new("bash");
            c.args(["-lc", command]);
            // its own session: no terminal to ask a password on, and one group to stop
            unsafe {
                c.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
            c
        };
        #[cfg(windows)]
        let mut c = {
            let mut c = tokio::process::Command::new("powershell.exe");
            let script = format!(
                "[Console]::OutputEncoding=[Text.Encoding]::UTF8; $OutputEncoding=[Text.Encoding]::UTF8; $ProgressPreference='SilentlyContinue'\n{command}\n$__ok=$?; if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}; if (-not $__ok) {{ exit 1 }}"
            );
            c.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &script]);
            c.creation_flags(crate::CREATE_NO_WINDOW);
            c
        };
        // nobody answers questions or reads a pager here
        for (k, v) in [("NO_COLOR", "1"), ("TERM", "dumb"), ("PAGER", "cat"), ("GIT_PAGER", "cat"), ("GIT_TERMINAL_PROMPT", "0"), ("PYTHONUNBUFFERED", "1"), ("PYTHONIOENCODING", "utf-8")] {
            c.env(k, v);
        }
        c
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

    fn log_dir() -> PathBuf {
        std::env::temp_dir().join("daemon-comandi")
    }

    /// Starts a command for a chat. It belongs to the job list until it ends (or is stopped).
    pub async fn start(workspace: &Path, command: &str, chat: &str) -> Result<Arc<Job>, String> {
        if command.trim().is_empty() {
            return Err("Errore: il comando è vuoto.".into());
        }
        let watch = if only_reads(command) {
            None
        } else {
            let (ws, answer) = (workspace.to_path_buf(), crate::journal::answer());
            tokio::task::spawn_blocking(move || crate::journal::global().watch(&ws, answer)).await.ok().flatten()
        };
        let mut child = shell_command(command)
            .current_dir(workspace)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Errore avvio shell: {e}"))?;
        let group = Group::of(&child);
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = log_dir();
        let _ = std::fs::create_dir_all(&dir);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let log = dir.join(format!("{}-{id}.log", std::process::id()));
        let job = Arc::new(Job {
            id,
            chat: chat.to_string(),
            command: command.to_string(),
            out: Mutex::new(Out { log: std::fs::File::create(&log).ok(), ..Default::default() }),
            log,
            started: Instant::now(),
            group,
            code: Mutex::new(None),
            ended: AtomicBool::new(false),
            ended_after: Mutex::new(None),
            stopped: AtomicBool::new(false),
            wake: tokio::sync::Notify::new(),
            watch: Mutex::new(watch),
            changed: AtomicU32::new(0),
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
        let j = job.clone();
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
            JobInfo { id: self.id, chat: self.chat.clone(), command: self.command.clone(), seconds: self.started.elapsed().as_secs(), running: self.alive() }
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
            format!("{head}\n{out}")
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
        let mut own = l.iter().rev().filter(|j| j.chat == chat);
        match id {
            Some(n) => own.find(|j| j.id == n).cloned(),
            None => own.clone().find(|j| j.alive()).or_else(|| own.next()).cloned(),
        }
    }

    pub fn running() -> Vec<JobInfo> {
        JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|j| j.alive()).map(|j| j.info()).collect()
    }

    /// Closes everything a chat left running.
    pub async fn stop_of(chat: &str) {
        let l: Vec<Arc<Job>> = JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|j| j.chat == chat && j.alive()).cloned().collect();
        futures_util::future::join_all(l.iter().map(|j| j.stop())).await;
    }

    /// The app is closing: nothing it started stays behind.
    pub fn kill_all_now() {
        let l: Vec<Arc<Job>> = JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|j| j.alive()).cloned().collect();
        if l.is_empty() { return; }
        for j in &l { j.group.ask(); }
        std::thread::sleep(Duration::from_millis(400));
        for j in &l { j.group.kill(); }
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
    pub fn spawn_owned(command: &str, env: &[(String, String)]) -> Result<(tokio::process::Child, Owned), String> {
        #[cfg(target_os = "linux")]
        let mut c = shell_command(command);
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
        let group = Group::of(&child);
        Ok((child, Owned(group)))
    }

    // ---------------------------------------------------------------- the group of processes of a command

    #[cfg(target_os = "linux")]
    struct Group(i32);
    #[cfg(target_os = "linux")]
    impl Group {
        fn of(c: &tokio::process::Child) -> Self {
            Group(c.id().map(|p| p as i32).unwrap_or(0))
        }
        fn signal(&self, s: i32) -> bool {
            self.0 > 1 && unsafe { libc::kill(-self.0, s) } == 0
        }
        fn alive(&self) -> bool {
            self.signal(0)
        }
        fn ask(&self) {
            self.signal(libc::SIGTERM);
        }
        fn kill(&self) {
            self.signal(libc::SIGKILL);
        }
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

        fn sh(linux: &str, win: &str) -> String {
            if cfg!(windows) { win.to_string() } else { linux.to_string() }
        }
        fn ws() -> PathBuf {
            let d = std::env::temp_dir().join(format!("daemon-shell-{}", uuid::Uuid::new_v4().simple()));
            std::fs::create_dir_all(&d).unwrap();
            d
        }
        async fn run(cmd: &str) -> Arc<Job> {
            let j = start(&ws(), cmd, "c").await.unwrap();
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
            let j = start(&ws(), &sh("echo parto; sleep 3; echo finito", "'parto'; Start-Sleep 3; 'finito'"), "c").await.unwrap();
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
            let j = start(&d, &cmd, "c").await.unwrap();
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
            let j = start(&ws(), "sleep 300 & echo avviato", "c").await.unwrap();
            assert!(j.wait(Duration::from_secs(10)).await, "the shell itself ends");
            assert!(j.alive());
            assert!(j.report().contains("restano accesi"), "{}", j.report());
            assert!(running().iter().any(|x| x.id == j.id));
            j.stop().await;
            assert!(!j.alive());
        }

        /// The Stop of a chat closes only its own commands, and a chat does not reach those of another one.
        #[tokio::test]
        async fn each_chat_has_its_own_commands() {
            let long = sh("sleep 60", "Start-Sleep 60");
            let (a, b) = (start(&ws(), &long, "uno").await.unwrap(), start(&ws(), &long, "due").await.unwrap());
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
        ("shell::output", |s| { let c = clean_output(s); head_tail(&c, 20, 20, "log"); head_tail(&c.repeat(9), 90, 90, "log"); }),
    ]
}

#[cfg(test)]
mod text_tests {
    use super::*;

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
