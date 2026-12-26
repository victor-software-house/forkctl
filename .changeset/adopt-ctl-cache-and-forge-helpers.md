---
forkctl: patch
---

Cache `FORKCTL_GITHUB_TOKEN_CMD` results with a 5-minute default TTL overridable via `FORKCTL_GITHUB_TOKEN_CMD_TTL`, and adopt `ctl-core`'s host URL, `GitHubError`, and `StrExt` helpers.
