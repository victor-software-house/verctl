---
verctl: minor
---

Move configuration discovery to `.config/ver.{toml,yaml,yml,jsonc,json}` and read TOML, YAML, JSONC, and JSON directly through `ctl-core` `0.8.0-rc.7`.

- Default configuration directory `config::DIR` is `.config`, default template directory is `.config/templates`, and default declarations path `config::FILE` is `.config/ver.toml`.
- CLI commands omit a hardcoded `--config` default and discover the single `.config/ver.<ext>` file when `-c`/`--config` and `VERCTL_CONFIG` are unset, rejecting duplicate stems.
- `Config::load` and historical revision config readers select the parser from the file extension (`.toml`, `.yaml`, `.yml`, `.jsonc`, `.json`) and reject unsupported extensions.
- Adopt built-in `linux-x64-musl` and `linux-arm64-musl` targets in verctl's `.config/ver.toml` and remove local `mise-tasks/musl/` scripts.
