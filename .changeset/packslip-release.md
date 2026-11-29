---
forkctl: patch
---

Releases now carry five tarballs and a signed packslip, so `mise use packslip:victor-software-house/forkctl` installs, locks, and completes forkctl and links its skill:

- `forkctl_<version>_linux_x64.tar.gz` and `forkctl_<version>_linux_arm64.tar.gz` are now glibc builds, the arm64 one built natively on an arm64 runner.
- The static musl builds move to `forkctl_<version>_linux_x64_musl.tar.gz` and `forkctl_<version>_linux_arm64_musl.tar.gz`. Anything that downloads `_linux_x64` or `_linux_arm64` for a static binary must take the `_musl` name. mise picks the glibc build on a glibc host and falls back to musl when the host's glibc is older or absent.
- `packslip.sigstore.json` signs the tarballs and `.ctl/packslip.toml`, which names the executable, the completions for bash, zsh, fish, powershell, elvish, and nushell, and the skill.

`forkctl completion` takes `nushell` as an alias of `nu` and `pwsh` as an alias of `powershell`, the names packslip and mise use.
forkctl now builds on ctl-core 0.8.0-rc.3.
