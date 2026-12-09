//! R 类：只读核查。不暂存、不提交、不推送，也不改仓库任何状态。

use std::path::PathBuf;

use crate::tool::{repo_slug, Finish, Tools};

pub struct Args {
    pub repo: String,
    pub remote: String,
    pub branch: String,
    pub git: Option<String>,
    pub gh: Option<String>,
}

pub fn run(a: Args) {
    let repo = PathBuf::from(&a.repo);
    let tools = Tools::new(a.git.as_deref(), a.gh.as_deref());

    if !repo.exists() {
        Finish::failed("r", &format!("repo path not found: {}", a.repo)).emit();
    }
    let git = |args: &[&str]| tools.git_in(&repo, args);

    if !git(&["rev-parse", "--git-dir"]).ok() {
        Finish::failed("r", &format!("not a git repository: {}", a.repo)).emit();
    }

    let branch = if a.branch.is_empty() {
        git(&["rev-parse", "--abbrev-ref", "HEAD"]).trimmed()
    } else {
        a.branch.clone()
    };
    let local_full = git(&["rev-parse", "HEAD"]).trimmed();
    let local_short = git(&["rev-parse", "--short", "HEAD"]).trimmed();

    // gh 登录状态
    let mut auth = "missing";
    let gh_status = tools.gh_in(None, &["auth", "status"]);
    if gh_status.text.contains("Logged in to github.com account") {
        auth = "logged-in";
    }

    let porcelain = git(&["status", "--porcelain"]);
    let dirty = !porcelain.text.trim().is_empty();

    // 远端 HEAD 用 ls-remote，保持只读
    let ls = git(&["ls-remote", "--heads", &a.remote, &branch]).trimmed();
    let remote_full = ls
        .split_whitespace()
        .next()
        .filter(|s| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or("")
        .to_string();

    let mut remote_state = "n/a";
    let mut ahead = 0;
    let mut behind = 0;
    if !remote_full.is_empty() {
        if remote_full == local_full {
            remote_state = "in-sync";
        } else if git(&["cat-file", "-e", &format!("{remote_full}^{{commit}}")]).ok() {
            let counts = git(&[
                "rev-list",
                "--left-right",
                "--count",
                &format!("HEAD...{remote_full}"),
            ])
            .trimmed();
            let parts: Vec<&str> = counts.split_whitespace().collect();
            if parts.len() >= 2 {
                ahead = parts[0].parse().unwrap_or(0);
                behind = parts[1].parse().unwrap_or(0);
            }
            remote_state = if behind > 0 && ahead > 0 {
                "diverged"
            } else if behind > 0 {
                "behind"
            } else {
                "ahead"
            };
        } else {
            remote_state = "ahead";
        }
    }

    let url = git(&["remote", "get-url", &a.remote]).trimmed();
    let slug = repo_slug(&url);

    let mut ci = "n/a".to_string();
    let mut pages = "n/a".to_string();
    if let Some(slug) = &slug {
        let run = tools.gh_in(
            None,
            &[
                "run", "list", "--repo", slug, "--limit", "1", "--json",
                "status,conclusion,headBranch",
            ],
        );
        if let Some(v) = parse_json(&run.text) {
            let conclusion = v.get("conclusion").and_then(|c| c.as_str()).unwrap_or("");
            let status = v.get("status").and_then(|c| c.as_str()).unwrap_or("");
            ci = if conclusion.is_empty() || conclusion == "null" {
                status.to_string()
            } else {
                conclusion.to_string()
            };
        }
        let p = tools.gh_in(
            None,
            &[
                "api",
                &format!("repos/{slug}/pages/builds/latest"),
                "--jq",
                ".status",
            ],
        );
        // 只认单行状态词（built / errored / …）；404 之类会把 gh 的报错混进来
        let p = p.lines().next().unwrap_or("").trim().to_string();
        if !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            pages = p;
        }
    }

    let short_remote = if remote_full.is_empty() {
        "-".to_string()
    } else {
        remote_full[..7].to_string()
    };

    println!("---");
    println!("repo      : {}", a.repo);
    println!("branch    : {branch}");
    println!("auth      : {auth}");
    println!("dirty     : {}", if dirty { "yes" } else { "no" });
    println!("local     : {local_short}");
    println!("remote    : {short_remote}");
    println!("ahead     : {ahead}");
    println!("behind    : {behind}");
    println!("ci-latest : {ci}");
    println!("pages     : {pages}");
    if dirty {
        println!("---");
        print!("{}", porcelain.text);
    }

    let note = if auth == "missing" {
        "gh not logged in; run the device-code flow in SKILL.md section 9"
    } else if remote_state == "behind" {
        &format!("remote is {behind} commit(s) ahead; sync before pushing")
    } else if remote_state == "diverged" {
        &format!("local {ahead} / remote {behind}; needs a human decision before any push")
    } else if remote_state == "ahead" {
        &format!("local has {ahead} commit(s) not on remote")
    } else if dirty {
        "working tree has uncommitted changes"
    } else {
        "no action needed"
    };

    Finish::ok("r", &local_short, remote_state, note).emit();
}

fn parse_json(text: &str) -> Option<serde_json::Value> {
    let start = text.find('[')?;
    let end = text.rfind(']')?;
    let v: serde_json::Value = serde_json::from_str(&text[start..=end]).ok()?;
    v.as_array()?.first().cloned()
}
