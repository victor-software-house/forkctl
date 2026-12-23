---
forkctl: patch
---

Replace `gh` and `git push` on GitHub remotes in bootstrap `init` and `publish --propose`/`--promote <pr-url>` with native `ctl-git` Smart HTTP v1 push and `ctl-forge` GitHub REST (`2026-03-10`) calls, add `--github-token-cmd`, `--github-host`, and `--no-set-default-branch`, and set the repository default branch on GitHub bootstrap unless opted out.
