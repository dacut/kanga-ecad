# kanga-ecad

This repository will create a Rust-native, web-focused electronic CAD (EDA: electronic design
automation) toolset with a focus on KiCad compatibility (file formats, libraries, etc.). Core
libraries must be UI-agnostic—that is, they must not require a UI to operate.

This is a Cargo workspace, with all crates living under the crates/ directory. Rust edition 2024
will be used throughout.

Note that rustfmt.toml specifies some oddities with imports. There should be at most one use, one
pub(crate) use, and/or one pub use block at the top of a file that groups everything, e.g.:

```rust
use {
    crate::foo,
    bar::baz,
    std::io::Write as _,
};

pub(crate) use {
    crate::internal::foo,
};

pub use {
    http::Request,
};
```

Prefer small crates that do a single task when possible, as long as code is not duplicated across
crates. If necessary, gate items using feature flags to reduce compiled code size.

By default, changes should be committed to a branch and submitted as a pull request. Before opening
it, review the whole change locally and thoroughly, and fix what that finds in one go.

Request a GitHub Copilot review (this is not always done automatically). If Copilot makes comments
on the review, assess their validity before fixing them. If valid, look for the same kind of problem
in the rest of the change, commit a fix for all of it, and resolve the comment with "Fixed in
<commit-id>". If invalid, resolve the comment with an explanation why.

After all comments have been resolved, request another review only if the fixes were for a real bug
or changed behavior significantly. Small fixes, documentation, and tests do not need one. Once no
further review is needed and CI passes, merge the pull request (squash merging if multiple commits
were made).
