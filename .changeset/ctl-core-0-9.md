---
"forkctl": patch
---

Build on `ctl-core` 0.9.0-rc.7: error text on a piped stderr is no longer wrapped, the `Usage:` line of a parse error no longer lists optional flags as required, and a failed run under GitHub Actions also writes an `::error::` annotation unless the output is JSON.
