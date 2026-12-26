# Instructions for reviews

kanga-ecad is a KiCad-compatible electronic CAD toolset in Rust, with a server and a web viewer.
`docs/architecture.md` has the plan.

## How to review

- Report every problem you find in the first review. Do not hold any back for a later one.
- When a problem occurs in several places, name all of them in one comment.
- In later reviews, look at what changed since the last one, and at what that affects.
- Comment on what can go wrong: bugs, lost or damaged data, security, results that differ from
  KiCad's, and work or memory that grows much faster than the input. Say which input causes it.
- Leave out style, naming, and wording, unless they mislead. `rustfmt`, Clippy, and the tests run in
  CI.
- Do not ask for protection from values that only the calling code chooses, such as limits and
  options, if the documentation says what is safe.

## What to know

- Files of designs can come from strangers. Reading them must not panic, and servers limit how much
  they can use. Without limits, a large design may take long.
- The crates have not been released. Breaking changes to their interfaces are fine if everything in
  the workspace is updated.
- Except for the server and the storage crates, crates use no async runtime, network, or UI, and
  build for `wasm32-unknown-unknown`.
- KiCad's source is under the GPL and this repository is under the MIT license, so KiCad's code must
  not be copied or translated. Comments may name the KiCad function whose behavior is matched.
- Tests that need KiCad or its files skip themselves, with a message, when those are missing, as in
  CI.
- Imports are in one `use` block at the top of a file, with at most one more each for `pub use` and
  `pub(crate) use`.
