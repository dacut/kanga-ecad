# kanga-ecad
KiCad compatible libraries and frameworks in Rust

## Trying the server

`kanga-server` serves the KiCad projects in a directory and follows changes to their files. It only
reads them. The web viewer for it is still to come; [the protocol](crates/kanga-protocol/src/lib.rs)
says what it answers.

```sh
cargo run --release -p kanga-server -- path/to/projects
```

It has no sign-in yet, so by default only the computer it runs on can reach it. See `--help` for
other options.

[docs/architecture.md](docs/architecture.md) has the plan.
