//! 调外部 git / gh，以及固定的输出契约。

use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Out {
    pub code: i32,
    pub text: String,
}

impl Out {
    pub fn ok(&self) -> bool {
        self.code == 0
    }
    pub fn trimmed(&self) -> String {
        self.text.trim().to_string()
    }
    pub fn lines(&self) -> Vec<String> {
        self.text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    }
}

#[derive(Clone)]
pub struct Tools {
    pub git: PathBuf,
    pub gh: PathBuf,
}

impl Tools {
    /// 传了就用传的；没传就优先用本机固定安装路径，再退 PATH。
    pub fn new(git: Option<&str>, gh: Option<&str>) -> Self {
        let git = match git {
            Some(p) => PathBuf::from(p),
            None => {
                let fixed = PathBuf::from(r"C:\Program Files\Git\cmd\git.exe");
                if fixed.exists() {
                    fixed
                } else {
                    PathBuf::from("git")
                }
            }
        };
        let gh = match gh {
            Some(p) => PathBuf::from(p),
            None => {
                let fixed = PathBuf::from(r"C:\Program Files\GitHub CLI\gh.exe");
                if fixed.exists() {
                    fixed
                } else {
                    PathBuf::from("gh")
                }
            }
        };
        Self { git, gh }
    }

    pub fn git_in(&self, dir: &Path, args: &[&str]) -> Out {
        run(&self.git, Some(dir), args)
    }

    pub fn gh_in(&self, dir: Option<&Path>, args: &[&str]) -> Out {
        run(&self.gh, dir, args)
    }
}

fn run(exe: &Path, dir: Option<&Path>, args: &[&str]) -> Out {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    if let Some(d) = dir {
        cmd.current_dir(d);
    }
    match cmd.output() {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).to_string();
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.trim().is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&err);
            }
            Out {
                code: o.status.code().unwrap_or(1),
                text,
            }
        }
        Err(e) => Out {
            code: 1,
            text: e.to_string(),
        },
    }
}

/// 四行契约：STATUS / CLASS / SHA / REMOTE / NOTE。
pub struct Finish {
    pub status: &'static str,
    pub class: &'static str,
    pub sha: String,
    pub remote: String,
    pub note: String,
}

impl Finish {
    pub fn new(status: &'static str, class: &'static str, sha: &str, remote: &str, note: &str) -> Self {
        Self {
            status,
            class,
            sha: sha.to_string(),
            remote: remote.to_string(),
            note: note.to_string(),
        }
    }

    pub fn ok(class: &'static str, sha: &str, remote: &str, note: &str) -> Self {
        Self::new("ok", class, sha, remote, note)
    }

    pub fn failed(class: &'static str, note: &str) -> Self {
        Self::new("failed", class, "-", "n/a", note)
    }

    pub fn blocked(class: &'static str, sha: &str, remote: &str, note: &str) -> Self {
        Self::new("blocked", class, sha, remote, note)
    }

    pub fn emit(self) -> ! {
        println!("STATUS={}", self.status);
        println!("CLASS={}", self.class);
        println!("SHA={}", self.sha);
        println!("REMOTE={}", self.remote);
        println!("NOTE={}", self.note);
        std::process::exit(match self.status {
            "blocked" => 2,
            "failed" => 1,
            _ => 0,
        });
    }
}

/// 对外发言是另一套四行：STATUS / CLASS=issue / URL / NOTE。
pub fn emit_issue(status: &str, url: &str, note: &str) -> ! {
    println!("STATUS={status}");
    println!("CLASS=issue");
    println!("URL={url}");
    println!("NOTE={note}");
    std::process::exit(match status {
        "blocked" => 2,
        "failed" => 1,
        _ => 0,
    });
}

/// 从远端 URL 里抠 owner/name。
pub fn repo_slug(url: &str) -> Option<String> {
    let re = fancy_regex::Regex::new(r"github\.com[:/]+([^/]+)/([^/.]+)").ok()?;
    let caps = re.captures(url).ok()??;
    Some(format!("{}/{}", &caps[1], &caps[2]))
}
