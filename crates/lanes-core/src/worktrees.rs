//! Git worktrees a ticket's sessions created, recorded as they appear so cleanup can remove them.
//!
//! The `lanes hook` sees every shell command a session runs. A command that runs `git worktree add` is parsed for
//! its repository and target, and the worktree is recorded only once `git worktree list` confirms it exists.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::paths::{LanesHome, now_unix};
use crate::platform;
use crate::timeline::{self, EventKind};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Worktree {
    pub path: PathBuf,
    /// The repository's main worktree, where `git worktree remove` runs.
    pub repo: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub at: u64,
    /// The column whose session created it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// One `git worktree add` found in a shell command, before git has confirmed it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AddCommand {
    /// The folder git ran in (`-C`, else the shell's folder at that point).
    git_dir: PathBuf,
    path: Option<PathBuf>,
    branch: Option<String>,
}

/// Records the worktrees a session's shell command created. Called from the hook, so it ignores anything it can't confirm.
pub fn record_from_command(home: &LanesHome, ticket_id: &str, column: Option<&str>, command: &str, cwd: &Path) -> Result<()> {
    if !command.contains("worktree") {
        return Ok(());
    }
    let known = recorded(home, ticket_id);
    for add in parse_adds(command, cwd) {
        let Some(worktree) = confirm(&add, column) else { continue };
        if !known.iter().any(|k| same_path(&k.path, &worktree.path)) {
            append(home, ticket_id, &worktree)?;
        }
    }
    Ok(())
}

/// Every worktree recorded for the ticket, once per folder.
pub fn recorded(home: &LanesHome, ticket_id: &str) -> Vec<Worktree> {
    let Ok(text) = std::fs::read_to_string(file(home, ticket_id)) else { return Vec::new() };
    let mut worktrees: Vec<Worktree> = Vec::new();
    for worktree in text.lines().filter_map(|line| serde_json::from_str::<Worktree>(line).ok()) {
        if !worktrees.iter().any(|w| same_path(&w.path, &worktree.path)) {
            worktrees.push(worktree);
        }
    }
    worktrees
}

/// Removes a worktree without `--force`, so git refuses one with uncommitted or untracked changes. The branch is kept.
pub fn remove(worktree: &Worktree) -> Result<String> {
    let output =
        platform::current().quiet_command("git").arg("-C").arg(&worktree.repo).args(["worktree", "remove"]).arg(&worktree.path).output().context("running git")?;
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)).trim().to_string();
    anyhow::ensure!(output.status.success(), "{text}");
    Ok(text)
}

fn file(home: &LanesHome, ticket_id: &str) -> PathBuf {
    home.ticket_dir(ticket_id).join("worktrees.jsonl")
}

fn append(home: &LanesHome, ticket_id: &str, worktree: &Worktree) -> Result<()> {
    std::fs::create_dir_all(home.ticket_dir(ticket_id))?;
    let mut out = std::fs::OpenOptions::new().create(true).append(true).open(file(home, ticket_id))?;
    writeln!(out, "{}", serde_json::to_string(worktree)?)?;
    let branch = worktree.branch.as_deref().map(|b| format!(" on {b}")).unwrap_or_default();
    timeline::record_by(home, ticket_id, EventKind::WorktreeAdded, format!("{}{branch}", worktree.path.display()), worktree.by.as_deref())
}

/// Looks the worktree up in `git worktree list`: by its folder, or by its new branch when the folder was a shell variable.
fn confirm(add: &AddCommand, column: Option<&str>) -> Option<Worktree> {
    let listed = list(&add.git_dir)?;
    let main = listed.first()?.path.clone();
    let by_path = add.path.as_ref().and_then(|path| listed.iter().skip(1).find(|w| same_path(&w.path, path)));
    let by_branch = || add.branch.as_ref().and_then(|branch| listed.iter().skip(1).find(|w| w.branch.as_ref() == Some(branch)));
    let found = by_path.or_else(by_branch)?;
    Some(Worktree { path: found.path.clone(), repo: main, branch: found.branch.clone(), at: now_unix(), by: column.map(str::to_string) })
}

struct Listed {
    path: PathBuf,
    branch: Option<String>,
}

fn list(git_dir: &Path) -> Option<Vec<Listed>> {
    let output = platform::current().quiet_command("git").arg("-C").arg(git_dir).args(["worktree", "list", "--porcelain"]).output().ok()?;
    output.status.success().then(|| parse_list(&String::from_utf8_lossy(&output.stdout)))
}

fn parse_list(porcelain: &str) -> Vec<Listed> {
    let mut listed: Vec<Listed> = Vec::new();
    for line in porcelain.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            listed.push(Listed { path: PathBuf::from(path), branch: None });
        } else if let (Some(branch), Some(last)) = (line.strip_prefix("branch "), listed.last_mut()) {
            last.branch = Some(branch.trim_start_matches("refs/heads/").to_string());
        }
    }
    listed
}

fn same_path(a: &Path, b: &Path) -> bool {
    let normal = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    platform::current().paths_equal(&normal(a), &normal(b))
}

/// Finds each `git ... worktree add` in a command line, following `cd` / `Set-Location` / `pushd` between commands.
fn parse_adds(command: &str, cwd: &Path) -> Vec<AddCommand> {
    let mut folder = cwd.to_path_buf();
    let mut adds = Vec::new();
    for segment in segments(&tokenize(command)) {
        match segment.first().map(|t| t.to_ascii_lowercase()).as_deref() {
            Some("cd" | "set-location" | "pushd" | "sl" | "chdir") => {
                if let Some(target) = segment.iter().skip(1).find(|t| !t.eq_ignore_ascii_case("/d") && !t.starts_with('-')) {
                    folder = folder.join(target);
                }
            }
            Some(program) if is_git(program) => adds.extend(parse_git(&segment[1..], &folder)),
            _ => {}
        }
    }
    adds
}

fn is_git(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program).trim_matches('&');
    matches!(name, "git" | "git.exe")
}

fn parse_git(args: &[String], folder: &Path) -> Option<AddCommand> {
    let mut git_dir = folder.to_path_buf();
    let mut rest = args.iter();
    loop {
        match rest.next()?.as_str() {
            "-C" => git_dir = git_dir.join(rest.next()?),
            "-c" => {
                rest.next()?;
            }
            "worktree" => break,
            flag if flag.starts_with('-') => {}
            _ => return None,
        }
    }
    (rest.next()?.as_str() == "add").then(|| parse_add(rest.cloned().collect(), git_dir))
}

fn parse_add(args: Vec<String>, git_dir: PathBuf) -> AddCommand {
    let mut branch = None;
    let mut positional = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-b" | "-B" | "--orphan" => branch = args.next(),
            "--reason" => {
                args.next();
            }
            flag if flag.starts_with('-') => {}
            _ => positional.push(arg),
        }
    }
    let path = positional.into_iter().next().filter(|p| !p.contains('$') && !p.contains('%')).map(|p| git_dir.join(p));
    AddCommand { git_dir, path, branch }
}

const SEPARATORS: &[&str] = &["&&", "||", ";", "|", "\n"];

fn segments(tokens: &[String]) -> Vec<&[String]> {
    tokens.split(|t| SEPARATORS.contains(&t.as_str())).filter(|s| !s.is_empty()).collect()
}

/// Splits a shell command into words and separators, honouring single and double quotes.
fn tokenize(command: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut chars = command.chars().peekable();
    let flush = |word: &mut String, tokens: &mut Vec<String>| {
        if !word.is_empty() {
            tokens.push(std::mem::take(word));
        }
    };
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '"' | '\'') => quote = Some(c),
            (None, '\n' | ';') => {
                flush(&mut word, &mut tokens);
                tokens.push(c.to_string());
            }
            (None, '&' | '|') => {
                flush(&mut word, &mut tokens);
                let doubled = chars.peek() == Some(&c);
                if doubled {
                    chars.next();
                }
                tokens.push(if doubled {
                    format!("{c}{c}")
                } else if c == '|' {
                    "|".into()
                } else {
                    ";".into()
                });
            }
            (None, c) if c.is_whitespace() => flush(&mut word, &mut tokens),
            (None, c) => word.push(c),
        }
    }
    flush(&mut word, &mut tokens);
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(command: &str, cwd: &str) -> Vec<AddCommand> {
        parse_adds(command, Path::new(cwd))
    }

    #[test]
    fn finds_worktree_adds_with_their_repo_path_and_branch() {
        let found = add(r#"git -C repos/app worktree add "../wt/T 1" -b t-1 origin/main"#, "C:/w");
        assert_eq!(found, [AddCommand { git_dir: "C:/w/repos/app".into(), path: Some("C:/w/repos/app/../wt/T 1".into()), branch: Some("t-1".into()) }]);

        let found = add("cd /d C:/w/app && git worktree add --detach C:/wt/x; git status", "C:/home");
        assert_eq!(found, [AddCommand { git_dir: "C:/w/app".into(), path: Some("C:/wt/x".into()), branch: None }]);
    }

    #[test]
    fn ignores_other_git_commands_and_keeps_only_the_branch_for_variable_paths() {
        assert!(add("git worktree list; echo git worktree add x; git log --grep worktree", "C:/w").is_empty());
        let found = add("$p = 'C:/wt'; git worktree add $p -b feature", "C:/w");
        assert_eq!(found, [AddCommand { git_dir: "C:/w".into(), path: None, branch: Some("feature".into()) }]);
    }

    #[test]
    fn reads_worktrees_and_branches_from_porcelain_output() {
        let listed = parse_list("worktree C:/r/app\nHEAD abc\nbranch refs/heads/main\n\nworktree C:/wt/x\nHEAD def\ndetached\n");
        let summary: Vec<_> = listed.iter().map(|l| (l.path.to_string_lossy().into_owned(), l.branch.clone())).collect();
        assert_eq!(summary, [("C:/r/app".to_string(), Some("main".to_string())), ("C:/wt/x".to_string(), None)]);
    }

    #[test]
    fn records_each_folder_once_and_logs_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = LanesHome::new(dir.path());
        let worktree = Worktree { path: "C:/wt/x".into(), repo: "C:/r".into(), branch: Some("x".into()), at: 1, by: Some("dev".into()) };
        append(&home, "T-1", &worktree).unwrap();
        append(&home, "T-1", &Worktree { path: "c:\\wt\\x\\".into(), ..worktree.clone() }).unwrap();
        assert_eq!(recorded(&home, "T-1"), [worktree]);
        assert_eq!(timeline::read(&home, "T-1")[0].kind, EventKind::WorktreeAdded);
        assert!(recorded(&home, "T-2").is_empty());
    }

    #[test]
    fn confirms_a_real_worktree_with_git() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap().status.success(), "git {args:?}");
        std::fs::create_dir(&repo).unwrap();
        git(&["init", "-q"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        git(&["worktree", "add", "-q", "../wt", "-b", "t-1"]);
        let home = LanesHome::new(dir.path().join("board"));

        record_from_command(&home, "T-1", Some("dev"), "git worktree add ../wt -b t-1", &repo).unwrap();
        record_from_command(&home, "T-1", Some("dev"), "git worktree add ../missing -b nope", &repo).unwrap();
        let recorded = recorded(&home, "T-1");
        assert_eq!(recorded.len(), 1);
        assert!(same_path(&recorded[0].path, &dir.path().join("wt")) && same_path(&recorded[0].repo, &repo));
        assert_eq!((recorded[0].branch.as_deref(), recorded[0].by.as_deref()), (Some("t-1"), Some("dev")));

        remove(&recorded[0]).unwrap();
        assert!(!dir.path().join("wt").exists());
    }
}
