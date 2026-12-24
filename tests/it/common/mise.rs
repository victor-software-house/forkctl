use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use indoc::formatdoc;

use super::{empty_dir, isolated_command, make_executable, repo_file};

pub(crate) struct MountedCatalog {
    pub repo: PathBuf,
    _tasks: tempfile::TempDir,
}

impl MountedCatalog {
    pub(crate) fn new(repo: &Path) -> Self {
        let tasks = empty_dir();
        let task_path = tasks.path().join("fork");
        let source = fs::read_to_string(repo_file("tasks/fork/fork")).unwrap();
        assert!(
            source.contains(r#"profile = "minimal""#),
            "mounted task must not inherit rustup's machine profile"
        );
        let source = source
            .replace(
                &format!(
                    r#", "packslip:victor-software-house/forkctl" = "{}""#,
                    env!("CARGO_PKG_VERSION")
                ),
                "",
            )
            .replace(
                r#"exec forkctl "$@""#,
                &format!(r#"exec {} "$@""#, env!("CARGO_BIN_EXE_forkctl")),
            );
        assert!(
            !source.contains("mise where packslip:victor-software-house/forkctl"),
            "mounted test task still resolves the published forkctl binary"
        );
        fs::write(&task_path, source).unwrap();
        make_executable(&task_path);
        let include = serde_json::to_string(&tasks.path().display().to_string()).unwrap();
        let mise_toml = formatdoc! {"
            [settings]
            experimental = true

            [task_config]
            includes = [{include}]
        "};
        fs::write(repo.join("mise.toml"), mise_toml).unwrap();
        Self {
            repo: repo.to_owned(),
            _tasks: tasks,
        }
    }

    pub(crate) fn mise(&self, args: &[&str]) -> Output {
        isolated_command(&self.repo, "mise")
            .args(args)
            .env("MISE_TRUSTED_CONFIG_PATHS", &self.repo)
            .current_dir(&self.repo)
            .output()
            .unwrap()
    }

    pub(crate) fn complete(
        &self,
        spec: &Path,
        shell: &str,
        cword: usize,
        words: &[&str],
    ) -> String {
        let output = isolated_command(&self.repo, "usage")
            .args(["complete-word", "--file"])
            .arg(spec)
            .args(["--shell", shell, "--cword", &cword.to_string(), "--"])
            .args(words)
            .env("MISE_TRUSTED_CONFIG_PATHS", &self.repo)
            .current_dir(&self.repo)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "usage completion failed for {shell}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "usage completion warned for {shell}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    pub(crate) fn lefthook(&self, args: &[&str]) -> Output {
        isolated_command(&self.repo, "lefthook")
            .args(args)
            .env("MISE_TRUSTED_CONFIG_PATHS", &self.repo)
            .current_dir(&self.repo)
            .output()
            .unwrap()
    }
}
