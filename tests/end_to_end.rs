//! Runs the binary against made-up transcripts in a fake home directory, with a fake LLM.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn copy_dir(from: &Path, to: &Path, rewrite: &[(&str, &str)]) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target, rewrite);
        } else {
            let mut text = fs::read_to_string(e.path()).unwrap();
            for (a, b) in rewrite {
                text = text.replace(a, b);
            }
            fs::write(target, text).unwrap();
        }
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    config: PathBuf,
}

/// A home directory with a Claude Code account (one session, started in `src`, working in
/// `src/acme-app`) and a Codex account (one session in the home directory plus an auto-review
/// subagent). `src` is marked for the dream `work`, the home directory for `private`.
fn setup() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let r = root.display().to_string();
    // The fixtures use /src and /home/user; move both into the temp dir.
    let rewrite = [
        ("\"/src\"", format!("\"{r}/src\"")),
        ("/src/acme-app", format!("{r}/src/acme-app")),
        ("/home/user", format!("{r}/home")),
    ];
    let rewrite: Vec<(&str, &str)> = rewrite.iter().map(|(a, b)| (*a, b.as_str())).collect();
    copy_dir(&repo.join("tests/fixtures/home"), &root.join("home"), &rewrite);
    fs::create_dir_all(root.join("src/acme-app")).unwrap();
    fs::write(root.join("src/.dreamer.toml"), "dream = \"work\"\n").unwrap();
    fs::write(root.join("home/.dreamer.toml"), "dream = \"private\"\n").unwrap();
    let config = root.join("config.toml");
    let fake = repo.join("tests/fake-llm.sh");
    fs::write(&config, format!("llm = [\"sh\", \"{}\"]\nsettle_minutes = 0\n", fake.display())).unwrap();
    Env { _tmp: tmp, root, config }
}

fn dreamer(env: &Env, args: &[&str]) -> (bool, String, String) {
    dreamer_in(env, args, "")
}

/// Run dreamer with `input` on stdin (the answers to `dreamer init`).
fn dreamer_in(env: &Env, args: &[&str], input: &str) -> (bool, String, String) {
    dreamer_at(env, args, input, &env.root, None)
}

/// The PATH with `bin` first.
fn path_with(bin: &Path) -> String {
    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default())
}

/// The same in the folder `cwd`, with `path` as the PATH (default: this process's).
fn dreamer_at(env: &Env, args: &[&str], input: &str, cwd: &Path, path: Option<&str>) -> (bool, String, String) {
    use std::io::Write;
    let path = path.map(String::from).unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
    let mut child = Command::new(env!("CARGO_BIN_EXE_dreamer"))
        .current_dir(cwd)
        .env("PATH", path)
        .env("HOME", env.root.join("home"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .env_remove("DREAMER_CONFIG")
        .arg("--config")
        .arg(&env.config)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into(), String::from_utf8_lossy(&out.stderr).into())
}

fn read(p: PathBuf) -> String {
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

const CLAUDE_SESSION: &str = ".claude/projects/-src/aaaa1111-0000-0000-0000-000000000001.jsonl";

/// A two-message Claude Code session started in `cwd`.
fn transcript(env: &Env, id: &str, cwd: &Path, text: &str) {
    transcript_of(env, ".claude", id, cwd, text)
}

/// The same for the Claude Code account in `home/<account>`.
fn transcript_of(env: &Env, account: &str, id: &str, cwd: &Path, text: &str) {
    let dir = env.root.join("home").join(account).join("projects/-repos");
    fs::create_dir_all(&dir).unwrap();
    let line = |role: &str, ts: &str, body: &str| {
        format!(
            "{{\"type\":\"{role}\",\"cwd\":\"{}\",\"timestamp\":\"2026-11-25T{ts}.000Z\",\"message\":{{\"role\":\"{role}\",\"content\":\"{body}\"}}}}\n",
            cwd.display()
        )
    };
    let body = line("user", "08:00:00", text) + &line("assistant", "08:01:00", "Done.");
    fs::write(dir.join(format!("{id}.jsonl")), body).unwrap();
}

#[test]
fn dream_update_and_rollback() {
    let env = setup();
    let dreams = env.root.join("home/dreams");

    // Two sessions; the auto-review subagent is left out. The project comes from the folder the
    // session worked in.
    let (ok, out, err) = dreamer(&env, &["scan", "--json"]);
    assert!(ok, "{err}");
    assert_eq!(out.lines().count(), 2, "{out}");
    assert!(out.contains("\"project\":\"acme-app\"") && out.contains("\"dreams\":[\"work\"]"), "{out}");

    // First dream: each folder's sessions go to the dream its .dreamer.toml names.
    let (ok, _, err) = dreamer(&env, &["dream"]);
    assert!(ok, "{err}");
    let work = read(dreams.join("work/AGENTS.md"));
    assert!(work.contains("Run the linter before every commit"), "{work}");
    assert!(work.contains("password=[REDACTED]"), "{work}");
    assert!(!work.contains("supersecret1"));
    assert!(work.contains("[acme-app](topics/acme-app.md)"), "{work}");
    assert!(!work.contains("hardware"), "{work}");
    let topic = read(dreams.join("work/topics/acme-app.md"));
    assert!(topic.starts_with("---\ntopic: acme-app\nkind: project\nupdated: 2026-11-26\nsessions: 1\n"), "{topic}");
    assert!(topic.contains("- [fact] Frames snap to the grid. [claude:aaaa1111 2026-11-26]"), "{topic}");
    assert!(!topic.contains("```"));
    // After the knowledge: what was done lately, written by dreamer itself.
    assert!(topic.contains("## Recent activity\n\n- 2026-11-26 Drag fix: Fixed drag. [claude:aaaa1111]"), "{topic}");
    let private = read(dreams.join("private/AGENTS.md"));
    assert!(private.contains("[hardware](topics/hardware.md)"), "{private}");
    assert!(!private.contains("acme-app"), "{private}");
    assert!(read(dreams.join("private/sessions.md")).contains("Printer"));

    // Nothing new: no new version.
    let (ok, _, err) = dreamer(&env, &["dream", "work"]);
    assert!(ok, "{err}");
    assert!(err.contains("0 new"), "{err}");
    let (_, hist, _) = dreamer(&env, &["history", "work"]);
    assert_eq!(hist.lines().count(), 1, "{hist}");

    // The session goes on: the next dream keeps the old learning and adds the new one.
    let t = env.root.join("home").join(CLAUDE_SESSION);
    let mut text = read(t.clone());
    text.push_str(&format!(
        "{{\"type\":\"user\",\"cwd\":\"{}\",\"timestamp\":\"2026-11-27T09:00:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":\"one more thing: document it\"}}}}\n",
        env.root.join("src").display()
    ));
    fs::write(&t, text).unwrap();
    let (ok, _, err) = dreamer(&env, &["dream", "work"]);
    assert!(ok, "{err}");
    assert!(!err.contains("full rebuild"), "{err}");
    let topic = read(dreams.join("work/topics/acme-app.md"));
    assert!(topic.contains("Frames snap to the grid."), "{topic}");
    assert!(topic.contains("Docs live in docs/guide.md. [claude:aaaa1111 2026-11-27]"), "{topic}");
    // The activity follows the session, and is never merged back in as if it were knowledge.
    assert!(topic.contains("- 2026-11-27 Drag fix: Fixed drag, then docs. [claude:aaaa1111]"), "{topic}");
    assert_eq!(topic.matches("Drag fix:").count(), 1, "{topic}");
    assert_eq!(topic.matches("## Recent activity").count(), 1, "{topic}");
    let (_, hist, _) = dreamer(&env, &["history", "work"]);
    assert_eq!(hist.lines().count(), 2, "{hist}");
    let (ok, diff, _) = dreamer(&env, &["diff", "work", "--stat"]);
    assert!(ok && diff.contains("acme-app.md"), "{diff}");

    // Roll back to the first version.
    let (ok, out, err) = dreamer(&env, &["rollback", "work", "~1"]);
    assert!(ok, "{err}");
    assert!(out.contains("restored"), "{out}");
    assert!(!read(dreams.join("work/topics/acme-app.md")).contains("guide.md"));
    let (_, hist, _) = dreamer(&env, &["history", "work"]);
    assert!(hist.lines().next().unwrap().contains("rollback(work)"), "{hist}");

    // The rollback also restored the old state, so the next dream redoes the newer session.
    let (ok, _, err) = dreamer(&env, &["dream", "work", "--dry-run"]);
    assert!(ok, "{err}");
    assert!(err.contains("1 new"), "{err}");

    // None of this touched the other dream.
    assert_eq!(read(dreams.join("private/AGENTS.md")), private);
}

#[test]
fn works_without_a_config_file() {
    let mut env = setup();
    env.config = env.root.join("no-such-config.toml");
    let (ok, out, err) = dreamer(&env, &["sources"]);
    assert!(ok, "{err}");
    assert!(out.lines().any(|l| l.starts_with("claude ")) && out.lines().any(|l| l.starts_with("codex ")), "{out}");
    let (ok, out, err) = dreamer(&env, &["scan", "--json"]);
    assert!(ok, "{err}");
    assert_eq!(out.lines().count(), 2, "{out}");
}

#[test]
fn full_rebuild_keeps_knowledge_of_deleted_transcripts() {
    let env = setup();
    assert!(dreamer(&env, &["dream", "private"]).0);
    fs::remove_dir_all(env.root.join("home/.codex")).unwrap();
    let (ok, _, err) = dreamer(&env, &["dream", "private", "--full"]);
    assert!(ok, "{err}");
    assert!(read(env.root.join("home/dreams/private/topics/hardware.md")).contains("Power saving"));
}

#[test]
fn failed_llm_writes_nothing() {
    let env = setup();
    fs::write(&env.config, "llm = [\"false\"]\nsettle_minutes = 0\n").unwrap();
    let (ok, _, err) = dreamer(&env, &["dream", "work"]);
    assert!(ok, "{err}"); // digest failures are reported, the sessions wait
    assert!(err.contains("failed"), "{err}");
    assert!(!env.root.join("home/dreams/work/AGENTS.md").exists());
}

#[test]
fn a_second_account_is_found_and_can_be_excluded_and_dreams_publish() {
    let env = setup();
    // A second Claude subscription: its own config dir next to the first, found by its name.
    let work_account = env.root.join("home/.claude-work/projects/-src");
    fs::create_dir_all(&work_account).unwrap();
    let session = read(env.root.join("home").join(CLAUDE_SESSION)).replace("Fix acme-app drag", "Client deploy");
    fs::write(work_account.join("bbbb2222-0000-0000-0000-000000000002.jsonl"), session).unwrap();
    // Sessions in src go into two dreams; `mine` leaves the work subscription out and is published.
    fs::write(env.root.join("src/.dreamer.toml"), "dream = [\"work\", \"mine\"]\n").unwrap();
    let bare = env.root.join("mine.git");
    assert!(Command::new("git").args(["init", "-q", "--bare", "-b", "main"]).arg(&bare).status().unwrap().success());
    let cfg = read(env.config.clone())
        + &format!("\n[dreams.mine]\nexclude_sources = [\"claude-work\"]\nremote = \"{}\"\n", bare.display());
    fs::write(&env.config, cfg).unwrap();

    let (ok, out, err) = dreamer(&env, &["sources"]);
    assert!(ok, "{err}");
    let line = out.lines().find(|l| l.starts_with("claude-work")).unwrap_or_else(|| panic!("{out}"));
    assert_eq!(line.split_whitespace().take(4).collect::<Vec<_>>(), ["claude-work", "claude", "1", "1"], "{out}");

    let (ok, out, _) = dreamer(&env, &["scan", "mine", "--json"]);
    assert!(ok);
    assert!(out.contains("aaaa1111") && !out.contains("bbbb2222"), "{out}");

    let (ok, _, err) = dreamer(&env, &["dream"]);
    assert!(ok, "{err}");
    assert!(err.contains("mine: pushed 1 version(s)"), "{err}");
    let dreams = env.root.join("home/dreams");
    assert!(!read(dreams.join("mine/sessions.md")).contains("bbbb2222"));
    assert!(read(dreams.join("work/sessions.md")).contains("claude:bbbb2222"));

    // The remote holds only that dream, at the root.
    let out = Command::new("git").arg("-C").arg(&bare).args(["ls-tree", "--name-only", "main"]).output().unwrap();
    let files = String::from_utf8_lossy(&out.stdout);
    assert!(files.lines().any(|l| l == "AGENTS.md") && !files.lines().any(|l| l == "work" || l == "mine"), "{files}");
    let (ok, _, err) = dreamer(&env, &["publish", "mine"]);
    assert!(ok && err.contains("up to date"), "{err}");
}

#[test]
fn only_marked_folders_are_read() {
    let env = setup();
    let repos = env.root.join("repos");
    for d in ["client/src", "secret", "plain"] {
        fs::create_dir_all(repos.join(d)).unwrap();
    }
    transcript(&env, "cccc0001-0000-0000-0000-000000000001", &repos.join("client/src"), "client printer bug");
    transcript(&env, "cccc0002-0000-0000-0000-000000000002", &repos.join("secret"), "NDA stuff");
    transcript(&env, "cccc0003-0000-0000-0000-000000000003", &repos.join("plain"), "plain work");

    let client = repos.join("client");
    // A mark goes into the config; first by mistake into another dream, then moved.
    assert!(dreamer(&env, &["mark", "private", "--dir", client.to_str().unwrap()]).0);
    let (ok, out, err) = dreamer(&env, &["mark", "work", "--dir", client.to_str().unwrap()]);
    assert!(ok, "{err}");
    assert!(out.contains("to dreams.work.folders"), "{out}");
    let cfg = read(env.config.clone());
    assert!(cfg.contains(&format!("[dreams.work]\nfolders = [\"{}\"]", client.display())), "{cfg}");
    assert!(cfg.contains("[dreams.private]\nfolders = []"), "{cfg}");
    assert!(!client.join(".dreamer.toml").exists());
    // Settings the config does not hold go into a .dreamer.toml.
    assert!(dreamer(&env, &["mark", "--skip", "--dir", repos.join("secret").to_str().unwrap()]).0);
    assert!(read(repos.join("secret/.dreamer.toml")).contains("skip = true"));
    // The mark of `client` also covers `client/src`.
    let (_, shown, _) = dreamer(&env, &["mark", "--dir", repos.join("client/src").to_str().unwrap()]);
    assert!(shown.contains("client (config: dreams.work.folders): dream work"), "{shown}");
    let (_, shown, _) = dreamer(&env, &["mark", "--dir", repos.join("plain").to_str().unwrap()]);
    assert!(shown.contains("never read"), "{shown}");

    let (ok, out, err) = dreamer(&env, &["scan"]);
    assert!(ok);
    assert!(out.lines().any(|l| l.contains("claude:cccc0001") && l.contains(" work ")), "{out}");
    assert!(!out.contains("cccc0002") && !out.contains("cccc0003"), "{out}");
    assert!(err.contains("2 more session(s)"), "{err}");
    let (_, all, _) = dreamer(&env, &["scan", "--all"]);
    assert!(all.lines().any(|l| l.contains("cccc0003") && l.contains("(unmarked)")), "{all}");
    assert!(all.lines().any(|l| l.contains("cccc0002") && l.contains("(skip)")), "{all}");

    let (ok, _, err) = dreamer(&env, &["dream"]);
    assert!(ok, "{err}");
    let sessions = |d: &str| read(env.root.join(format!("home/dreams/{d}/sessions.md")));
    // The folder decides: the client session is in work whatever it is about.
    assert!(sessions("work").contains("cccc0001"));
    assert!(!sessions("private").contains("cccc0001"));
    // Skipped and unmarked: never sent to the LLM, in no dream.
    let digests = env.root.join("home/.local/state/dreamer/digests/claude");
    assert!(digests.join("cccc0001-0000-0000-0000-000000000001.json").exists());
    for id in ["cccc0002-0000-0000-0000-000000000002", "cccc0003-0000-0000-0000-000000000003"] {
        assert!(!digests.join(format!("{id}.json")).exists(), "{id}");
        for d in ["work", "private"] {
            assert!(!sessions(d).contains(&id[..8]), "{d} {id}");
        }
    }

    // Taking a folder out later removes what was learned there. A file wins over the config.
    let (ok, _, err) = dreamer(&env, &["mark", "--skip", "--dir", client.to_str().unwrap()]);
    assert!(ok, "{err}");
    let (ok, _, err) = dreamer(&env, &["dream", "work"]);
    assert!(ok, "{err}");
    assert!(err.contains("full rebuild"), "{err}");
    assert!(!sessions("work").contains("cccc0001"));

    // A dream that no folder names any more is emptied.
    fs::remove_file(env.root.join("home/.dreamer.toml")).unwrap();
    let (ok, _, err) = dreamer(&env, &["dream"]);
    assert!(ok, "{err}");
    assert!(!env.root.join("home/dreams/private").exists(), "{err}");
    let (_, hist, _) = dreamer(&env, &["history", "private"]);
    assert!(hist.lines().next().unwrap().contains("no sessions left"), "{hist}");
}

#[test]
fn dreams_ship_claude_md_and_link_points_agents_at_them() {
    let env = setup();
    assert!(dreamer(&env, &["dream", "work"]).0);
    let work = env.root.join("home/dreams/work");
    assert_eq!(read(work.join("CLAUDE.md")).lines().last(), Some("@AGENTS.md"));
    assert!(read(work.join("AGENTS.md")).contains("## How to use this"));

    // By default the block goes into every account's global instructions.
    let (ok, out, err) = dreamer(&env, &["link", "work"]);
    assert!(ok, "{err}");
    assert_eq!(out.lines().filter(|l| l.starts_with("added")).count(), 3, "{out}");
    let settings = env.root.join("home/.claude/settings.json");
    assert!(read(settings.clone()).contains("# dreamer:work"));
    let claude_md = read(env.root.join("home/.claude/CLAUDE.md"));
    assert!(claude_md.contains("@~/dreams/work/AGENTS.md"), "{claude_md}");
    let codex_md = read(env.root.join("home/.codex/AGENTS.md"));
    assert!(codex_md.contains("read ~/dreams/work/AGENTS.md") && !codex_md.contains('@'), "{codex_md}");
    assert!(dreamer(&env, &["link", "work", "--remove"]).0);
    assert_eq!(read(env.root.join("home/.claude/CLAUDE.md")), "");
    assert_eq!(read(settings), "{}\n");

    // Or into given files, keeping what is in them.
    let mine = env.root.join("agent/CLAUDE.md");
    fs::create_dir_all(mine.parent().unwrap()).unwrap();
    fs::write(&mine, "# Mine\n\nKeep this.\n").unwrap();
    let args = ["link", "work", "--file", mine.to_str().unwrap()];
    assert!(dreamer(&env, &args).0);
    assert!(read(mine.clone()).starts_with("# Mine\n\nKeep this.\n\n<!-- dreamer:work begin -->"));
    let (_, again, _) = dreamer(&env, &args);
    assert!(again.starts_with("unchanged"), "{again}");
    assert!(dreamer(&env, &["link", "work", "--file", mine.to_str().unwrap(), "--remove"]).0);
    assert_eq!(read(mine), "# Mine\n\nKeep this.\n");
}

/// A machine nobody set up yet: no .dreamer.toml anywhere, a personal Claude Code and Codex
/// account, and a second Claude Code account (`.claude-work`) used in `jobs/`.
fn unmarked_with_two_accounts() -> Env {
    let env = setup();
    fs::remove_file(env.root.join("src/.dreamer.toml")).unwrap();
    fs::remove_file(env.root.join("home/.dreamer.toml")).unwrap();
    for d in ["src/tool", "jobs/client-a", "jobs/client-b"] {
        fs::create_dir_all(env.root.join(d)).unwrap();
    }
    transcript(&env, "dddd0001-0000-0000-0000-000000000001", &env.root.join("src/tool"), "tidy the tool");
    let a = env.root.join("jobs/client-a");
    let b = env.root.join("jobs/client-b");
    transcript_of(&env, ".claude-work", "eeee0001-0000-0000-0000-000000000001", &a, "client a deploy");
    transcript_of(&env, ".claude-work", "eeee0002-0000-0000-0000-000000000002", &b, "client b invoice");
    env
}

#[test]
fn init_suggests_a_dream_per_account_set_and_sets_everything_up() {
    let env = unmarked_with_two_accounts();
    // The plain account is signed in at a company; its dream is named after that login.
    let login = "{\"oauthAccount\":{\"emailAddress\":\"sam@acme-corp.com\",\"accountUuid\":\"u-1\"}}";
    fs::write(env.root.join("home/.claude.json"), login).unwrap();
    let (ok, out, err) = dreamer(&env, &["init", "--yes"]);
    assert!(ok, "{err}");
    assert!(out.contains("2 sets of accounts"), "{out}");
    assert!(
        out.contains("Dream for claude + codex [acme-corp]") && out.contains("Dream for claude-work [work]"),
        "{out}"
    );

    // One mark per parent folder, for the dream of the account that worked there, and the accounts
    // kept apart. All of it in the config, which keeps its lines; no .dreamer.toml anywhere.
    let cfg = read(env.config.clone());
    let r = env.root.display();
    assert!(cfg.starts_with("llm = "), "{cfg}");
    assert!(
        cfg.contains(&format!("[dreams.acme-corp]\nfolders = [\"{r}/src\"]\nexclude_sources = [\"claude-work\"]")),
        "{cfg}"
    );
    assert!(
        cfg.contains(&format!("[dreams.work]\nfolders = [\"{r}/jobs\"]\nexclude_sources = [\"claude\", \"codex\"]")),
        "{cfg}"
    );
    for d in ["src", "jobs", "home"] {
        assert!(!env.root.join(d).join(".dreamer.toml").exists(), "{d}");
    }
    // The home folder is offered but not marked unless asked.
    assert!(out.contains("started in your home folder itself"), "{out}");
    assert!(!cfg.contains("\"~\""), "{cfg}");

    // Each account's agents are pointed at their own dream.
    assert!(read(env.root.join("home/.claude/CLAUDE.md")).contains("dreamer:acme-corp begin"));
    assert!(read(env.root.join("home/.codex/AGENTS.md")).contains("dreamer:acme-corp begin"));
    let work_md = read(env.root.join("home/.claude-work/CLAUDE.md"));
    assert!(work_md.contains("dreamer:work begin") && !work_md.contains("dreamer:acme-corp"), "{work_md}");

    assert!(out.contains("Done. 4 session(s) will be read."), "{out}");
    let (ok, _, err) = dreamer(&env, &["dream"]);
    assert!(ok, "{err}");
    assert!(read(env.root.join("home/dreams/work/sessions.md")).contains("eeee0001"));
    assert!(!read(env.root.join("home/dreams/acme-corp/sessions.md")).contains("eeee"));

    // A second run has nothing left to suggest for those folders.
    let (ok, out, _) = dreamer(&env, &["init", "--yes"]);
    assert!(ok);
    assert!(out.contains("already marked") && !out.contains("in 2 folders"), "{out}");
}

#[test]
fn init_answers_decide_per_folder() {
    let env = unmarked_with_two_accounts();
    // Dream names: accept both. jobs: each -> client-a: accept, client-b: no. src: no. home: no
    // (default). Keep apart: no. Write: yes. Link work: no.
    let answers = "\n\neach\n\nn\nn\n\nn\ny\nn\n";
    let (ok, out, err) = dreamer_in(&env, &["init"], answers);
    assert!(ok, "{err}");
    let cfg = read(env.config.clone());
    let r = env.root.display();
    assert!(cfg.contains(&format!("[dreams.work]\nfolders = [\"{r}/jobs/client-a\"]\n")), "{cfg}\n{out}");
    assert!(!cfg.contains("exclude_sources") && !cfg.contains("[dreams.acme"), "{cfg}");
    assert!(!env.root.join("home/.claude-work/CLAUDE.md").exists(), "{out}");
    assert!(out.contains("Done. 1 session(s) will be read."), "{out}");
}

#[test]
fn init_with_one_account_set_asks_for_one_dream() {
    let env = setup();
    fs::remove_file(env.root.join("src/.dreamer.toml")).unwrap();
    fs::remove_file(env.root.join("home/.dreamer.toml")).unwrap();
    // Dream name: notes. src/acme-app: accept. Home: mark it too. Write: yes. Link: no.
    let (ok, out, err) = dreamer_in(&env, &["init"], "notes\n\nnotes\ny\nn\n");
    assert!(ok, "{err}");
    assert!(out.contains("One set of accounts"), "{out}");
    let cfg = read(env.config.clone());
    let r = env.root.display();
    assert!(cfg.contains(&format!("[dreams.notes]\nfolders = [\"~\", \"{r}/src/acme-app\"]\n")), "{cfg}\n{out}");
    assert!(!cfg.contains("exclude_sources"), "{cfg}");
    assert!(!env.root.join("home/.claude/CLAUDE.md").exists());
    assert!(out.contains("Done. 2 session(s) will be read."), "{out}");

    // Declining at the end writes nothing.
    let env = setup();
    fs::remove_file(env.root.join("src/.dreamer.toml")).unwrap();
    let (ok, out, _) = dreamer_in(&env, &["init"], "\n\nn\n");
    assert!(ok && out.contains("Nothing written."), "{out}");
    assert!(!read(env.config.clone()).contains("[dreams"));

    // So does input that ends early: no silent "yes" to the rest.
    let (ok, _, err) = dreamer_in(&env, &["init"], "\n\n");
    assert!(!ok && err.contains("input ended"), "{err}");
    assert!(!read(env.config.clone()).contains("[dreams"));
}

#[test]
fn entries_that_do_not_fit_move_to_the_archive_word_for_word() {
    let env = setup();
    // One session leaves 45 facts about acme-app; with the one from the other session that is
    // six more than a topic file keeps.
    transcript(&env, "ffff0001-0000-0000-0000-000000000001", &env.root.join("src/acme-app"), "write down many facts");
    let (ok, _, err) = dreamer(&env, &["dream", "work"]);
    assert!(ok, "{err}");
    let topics = env.root.join("home/dreams/work/topics");
    let main = read(topics.join("acme-app.md"));
    let archive = read(topics.join("acme-app.archive.md"));

    // All entries have one source, so the oldest go, and of those the last ones in the file.
    for kept in ["Fact number 1 holds.", "Fact number 39 holds.", "Frames snap to the grid."] {
        assert!(main.contains(kept) && !archive.contains(kept), "{kept}");
    }
    for moved in ["Fact number 40 holds.", "Fact number 45 holds."] {
        assert!(archive.contains(&format!("- [fact] {moved} [claude:ffff0001 2026-11-25]")), "{moved}\n{archive}");
        assert!(!main.contains(moved), "{moved}");
    }
    assert!(archive.starts_with("---\ntopic: acme-app\nkind: archive\n"), "{archive}");
    assert!(
        main.contains("## Archive\n\n6 older entries") && main.contains("[acme-app.archive.md](acme-app.archive.md)"),
        "{main}"
    );
    // Both sessions are in the recent activity, newest first.
    let recent = main.split("## Recent activity").nth(1).unwrap_or_else(|| panic!("{main}"));
    let lines: Vec<&str> = recent.lines().filter(|l| l.starts_with("- ")).collect();
    assert_eq!(
        lines,
        [
            "- 2026-11-26 Drag fix: Fixed drag. [claude:aaaa1111]",
            "- 2026-11-25 Many facts: Wrote down many facts. [claude:ffff0001]"
        ]
    );

    // The next run adds to the same files: nothing is archived twice and the tail is not knowledge.
    let t = env.root.join("home").join(CLAUDE_SESSION);
    let mut text = read(t.clone());
    text.push_str(&format!(
        "{{\"type\":\"user\",\"cwd\":\"{}\",\"timestamp\":\"2026-11-27T09:00:00.000Z\",\"message\":{{\"role\":\"user\",\"content\":\"one more thing: document it\"}}}}\n",
        env.root.join("src").display()
    ));
    fs::write(&t, text).unwrap();
    let (ok, _, err) = dreamer(&env, &["dream", "work"]);
    assert!(ok, "{err}");
    assert!(!err.contains("full rebuild"), "{err}");
    let main = read(topics.join("acme-app.md"));
    let archive = read(topics.join("acme-app.archive.md"));
    assert!(main.contains("Docs live in docs/guide.md."), "{main}");
    assert_eq!(archive.matches("Fact number 45 holds.").count(), 1, "{archive}");
    // The file is back at its limit: one more entry came in, so one more went out.
    let knowledge = main.split("<!-- dreamer:").next().unwrap();
    assert_eq!(knowledge.lines().filter(|l| l.starts_with("- ")).count(), 40, "{main}");
    assert!(main.contains("## Archive\n\n7 older entries"), "{main}");
}

#[test]
fn a_worktree_kept_elsewhere_uses_the_repository_file_and_survives_its_removal() {
    let env = setup();
    let repo = env.root.join("repos/shop");
    fs::create_dir_all(repo.join(".git/worktrees/fix")).unwrap();
    fs::write(repo.join(".dreamer.toml"), "dream = \"shop\"\n").unwrap();
    // An agent tool keeps its worktrees in a folder of its own, where no .dreamer.toml is.
    let wt = env.root.join("agent-worktrees/shop-fix");
    fs::create_dir_all(&wt).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}/.git/worktrees/fix\n", repo.display())).unwrap();
    transcript(&env, "abab0001-0000-0000-0000-000000000001", &wt, "fix the cart in a worktree");

    let (ok, out, err) = dreamer(&env, &["scan", "shop", "--json"]);
    assert!(ok, "{err}");
    assert!(out.contains("abab0001") && out.contains("\"project\":\"shop\""), "{out}");
    let (ok, _, err) = dreamer(&env, &["dream", "shop"]);
    assert!(ok, "{err}");
    let sessions = env.root.join("home/dreams/shop/sessions.md");
    assert!(read(sessions.clone()).contains("| shop |"), "{}", read(sessions.clone()));

    // The worktree is removed when the work is merged. The session stays where it was.
    fs::remove_dir_all(&wt).unwrap();
    let (ok, out, _) = dreamer(&env, &["scan", "shop", "--json"]);
    assert!(ok && out.contains("abab0001") && out.contains("\"project\":\"shop\""), "{out}");
    let (ok, _, err) = dreamer(&env, &["dream", "shop"]);
    assert!(ok, "{err}");
    assert!(!err.contains("full rebuild") && err.contains("0 new"), "{err}");
    assert!(read(sessions).contains("abab0001"));
}

#[test]
fn init_offers_worktrees_as_their_repository() {
    let env = setup();
    fs::remove_file(env.root.join("home/.dreamer.toml")).unwrap();
    let repo = env.root.join("repos/shop");
    let wts = env.root.join("home/.t3/worktrees/shop");
    for name in ["a", "b"] {
        fs::create_dir_all(repo.join(".git/worktrees").join(name)).unwrap();
        let wt = wts.join(format!("t3-{name}"));
        fs::create_dir_all(&wt).unwrap();
        fs::write(wt.join(".git"), format!("gitdir: {}/.git/worktrees/{name}\n", repo.display())).unwrap();
    }
    transcript(&env, "acac0001-0000-0000-0000-000000000001", &wts.join("t3-a"), "fix the cart");
    transcript(&env, "acac0002-0000-0000-0000-000000000002", &wts.join("t3-b"), "fix the till");

    let (ok, out, err) = dreamer(&env, &["init", "--yes"]);
    assert!(ok, "{err}");
    assert!(out.contains("repos/shop  (2 sessions)") && !out.contains("t3-a"), "{out}");
    let cfg = read(env.config.clone());
    assert!(cfg.contains(&format!("\"{}\"", repo.display())) && !cfg.contains("worktrees/shop"), "{cfg}");
    let (_, scan, _) = dreamer(&env, &["scan", "--json"]);
    assert!(scan.contains("acac0001") && scan.contains("acac0002"), "{scan}");
}

#[test]
fn a_removed_folder_keeps_the_dream_its_file_last_named() {
    let env = setup();
    let dir = env.root.join("scratch/feature");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(".dreamer.toml"), "dream = \"side\"\n").unwrap();
    transcript(&env, "acac0001-0000-0000-0000-000000000001", &dir, "a side project");
    assert!(dreamer(&env, &["dream", "side"]).0);
    let side = env.root.join("home/dreams/side/sessions.md");
    assert!(read(side.clone()).contains("acac0001"));

    // The file changes while the folder still exists: that is what is remembered.
    fs::write(dir.join(".dreamer.toml"), "dream = \"other\"\n").unwrap();
    let (ok, _, err) = dreamer(&env, &["dream", "side", "other"]);
    assert!(ok, "{err}");
    assert!(!env.root.join("home/dreams/side").exists(), "{err}");
    let other = env.root.join("home/dreams/other/sessions.md");
    assert!(read(other.clone()).contains("acac0001"));

    fs::remove_dir_all(env.root.join("scratch")).unwrap();
    let (ok, _, err) = dreamer(&env, &["dream", "other"]);
    assert!(ok, "{err}");
    assert!(err.contains("0 new") && !err.contains("full rebuild"), "{err}");
    assert!(read(other).contains("acac0001"));
    let (_, out, _) = dreamer(&env, &["scan", "other", "--json"]);
    assert!(out.contains("acac0001") && out.contains("\"dreams\":[\"other\"]"), "{out}");
}

/// Stand-in for `claude mcp add/remove --scope user`: logs the call and keeps the one server in
/// `.claude.json` of the account `CLAUDE_CONFIG_DIR` selects (`~/.claude.json` without it).
const FAKE_CLAUDE: &str = r#"#!/bin/sh
echo "${CLAUDE_CONFIG_DIR:-default} $*" >> "$HOME/claude-calls.log"
f="${CLAUDE_CONFIG_DIR:-$HOME}/.claude.json"
case "$1 $2" in
  "mcp add") name=$5; shift 6; cmd=$1; shift; args=""
    for a; do args="$args\"$a\","; done
    printf '{"keep":1,"mcpServers":{"%s":{"type":"stdio","command":"%s","args":[%s]}}}\n' "$name" "$cmd" "${args%,}" > "$f" ;;
  "mcp remove") printf '{"keep":1}\n' > "$f" ;;
esac
"#;

/// A folder with the fake `claude` in it, to put on the PATH.
fn fake_claude(env: &Env) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = env.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("claude"), FAKE_CLAUDE).unwrap();
    fs::set_permissions(bin.join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

#[test]
fn link_mcp_registers_a_server_that_answers_over_stdio() {
    let env = setup();
    assert!(dreamer(&env, &["dream", "work"]).0);
    let bin = fake_claude(&env);
    let home = env.root.join("home");

    // --mcp: the block points at the server, Codex gets it in config.toml, Claude Code through
    // `claude mcp add` (the plain ~/.claude without CLAUDE_CONFIG_DIR); the hook stays.
    let (ok, out, err) = dreamer_at(&env, &["link", "work", "--mcp"], "", &env.root, Some(&path_with(&bin)));
    assert!(ok, "{err}");
    assert_eq!(
        out.lines().filter(|l| l.contains("MCP server dreamer-work") && l.starts_with("added")).count(),
        2,
        "{out}"
    );
    let claude_md = read(home.join(".claude/CLAUDE.md"));
    assert!(claude_md.contains("MCP server `dreamer-work`") && !claude_md.contains('@'), "{claude_md}");
    assert!(read(home.join(".claude/settings.json")).contains("# dreamer:work"));
    let codex = read(home.join(".codex/config.toml"));
    assert!(codex.contains("[mcp_servers.dreamer-work]") && codex.contains("\"mcp\", \"~/dreams/work\""), "{codex}");
    let calls = read(home.join("claude-calls.log"));
    assert!(
        calls.starts_with("default mcp add --scope user dreamer-work -- ")
            && calls.trim_end().ends_with(" mcp ~/dreams/work"),
        "{calls}"
    );

    // Again: nothing to do.
    let (_, out, _) = dreamer_at(&env, &["link", "work", "--mcp"], "", &env.root, Some(&path_with(&bin)));
    assert!(out.lines().all(|l| l.starts_with("unchanged")), "{out}");

    // The server, started where an agent would start it: in the project's folder.
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"project_memory","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search","arguments":{"query":"linter commit"}}}"#,
    ]
    .join("\n");
    let (ok, out, err) = dreamer_at(&env, &["mcp", "~/dreams/work"], &input, &env.root.join("src/acme-app"), None);
    assert!(ok, "{err}");
    let replies: Vec<serde_json::Value> = out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(replies.len(), 3, "{out}");
    let instructions = replies[0]["result"]["instructions"].as_str().unwrap();
    assert!(
        instructions.contains("This folder is the project `acme-app`") && instructions.contains("Run the linter"),
        "{instructions}"
    );
    let memory = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(memory.starts_with("# acme-app (dreamer: work") && memory.contains("Frames snap to the grid."), "{memory}");
    let found = replies[2]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        found.contains("**user** (Facts)") && found.contains("Run the linter") && !found.contains("supersecret"),
        "{found}"
    );

    // Linking without --mcp goes back to the import and takes the registrations out.
    let (ok, out, err) = dreamer_at(&env, &["link", "work"], "", &env.root, Some(&path_with(&bin)));
    assert!(ok, "{err}");
    assert_eq!(out.lines().filter(|l| l.starts_with("removed") && l.contains("MCP server")).count(), 2, "{out}");
    assert!(read(home.join(".claude/CLAUDE.md")).contains("@~/dreams/work/AGENTS.md"));
    assert!(!read(home.join(".codex/config.toml")).contains("mcp_servers"));
    assert_eq!(read(home.join(".claude.json")), "{\"keep\":1}\n");
}

#[test]
fn link_mcp_selects_each_claude_account_follows_the_binary_and_works_without_claude() {
    let env = setup();
    assert!(dreamer(&env, &["dream", "work"]).0);
    let bin = fake_claude(&env);
    let home = env.root.join("home");
    let other = home.join(".claude-work");
    fs::create_dir_all(other.join("projects")).unwrap();
    let exe = Path::new(env!("CARGO_BIN_EXE_dreamer")).canonicalize().unwrap();

    // dreamer is not on the PATH: the server runs by its full path. Any account but the plain
    // ~/.claude is selected with CLAUDE_CONFIG_DIR and keeps its servers in its own .claude.json.
    let args = ["link", "work", "--mcp", "--source", "claude", "--source", "claude-work"];
    let (ok, out, err) = dreamer_at(&env, &args, "", &env.root, Some(&path_with(&bin)));
    assert!(ok, "{err}");
    let calls = read(home.join("claude-calls.log"));
    assert!(calls.lines().any(|l| l.starts_with(&format!("{} mcp add", other.display()))), "{calls}");
    assert!(calls.lines().any(|l| l.starts_with("default mcp add")), "{calls}");
    assert!(read(other.join(".claude.json")).contains(&format!("\"command\":\"{}\"", exe.display())), "{out}");
    assert!(read(home.join(".claude.json")).contains("dreamer-work"));

    // Once dreamer is on the PATH, the plain name is registered instead, so an upgrade that moves
    // the binary keeps working: every registration is replaced.
    std::os::unix::fs::symlink(&exe, bin.join("dreamer")).unwrap();
    let (ok, out, err) = dreamer_at(&env, &["link", "work", "--mcp"], "", &env.root, Some(&path_with(&bin)));
    assert!(ok, "{err}");
    assert_eq!(out.lines().filter(|l| l.starts_with("updated") && l.contains("MCP server")).count(), 2, "{out}");
    assert_eq!(out.lines().filter(|l| l.starts_with("added") && l.contains("MCP server")).count(), 1, "codex: {out}");
    assert!(read(home.join(".claude.json")).contains("\"command\":\"dreamer\""));
    let calls = read(home.join("claude-calls.log"));
    assert!(calls.lines().any(|l| l == "default mcp remove --scope user dreamer-work"), "{calls}");
    let (_, out, _) = dreamer_at(&env, &["link", "work", "--mcp"], "", &env.root, Some(&path_with(&bin)));
    assert!(out.lines().all(|l| l.starts_with("unchanged")), "{out}");
    assert!(read(home.join(".codex/config.toml")).contains("command = \"dreamer\""));
    fs::remove_file(bin.join("dreamer")).unwrap();
    let (_, out, _) =
        dreamer_at(&env, &["link", "work", "--mcp", "--source", "codex"], "", &env.root, Some(&path_with(&bin)));
    assert!(
        out.contains("updated") && read(home.join(".codex/config.toml")).contains(&exe.display().to_string()),
        "{out}"
    );

    // Without claude on the PATH, nothing fails: dreamer says what to run.
    fs::remove_file(home.join(".claude.json")).unwrap();
    let empty = env.root.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let args = ["link", "work", "--mcp", "--source", "claude"];
    let (ok, out, err) = dreamer_at(&env, &args, "", &env.root, Some(&empty.display().to_string()));
    assert!(ok, "{err}");
    let line = out.lines().find(|l| l.contains("MCP server")).unwrap();
    assert!(line.starts_with("skipped") && line.contains("could not run claude"), "{out}");
    assert!(line.contains("run: claude mcp 'add' '--scope' 'user' 'dreamer-work' '--' "), "{out}");

    // Nor when there is a claude that cannot be run.
    fs::write(empty.join("claude"), "not a program").unwrap();
    let (ok, out, err) = dreamer_at(&env, &args, "", &env.root, Some(&empty.display().to_string()));
    assert!(ok, "{err}");
    assert!(out.contains("skipped") && out.contains("could not run claude"), "{out}");
}
