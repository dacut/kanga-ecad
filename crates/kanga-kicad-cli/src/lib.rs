//! Finding and quietly running KiCad's `kicad-cli`, for tests, and finding KiCad's own projects to run
//! it on.
//!
//! On macOS, `kicad-cli` is in KiCad's application bundle, so the system treats each run as an
//! application with windows: it bounces in the Dock and can take the focus from what the user is
//! typing in. There is no option to turn that off. The program is therefore run from a bundle of
//! our own that says it only works in the background. KiCad's own bundle is never changed.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

/// Where KiCad's installer for macOS puts the program.
const DEFAULT_CLI: &str = "/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli";

/// Finds `kicad-cli` through the environment variable `KICAD_CLI`, or where KiCad's installer for
/// macOS puts it. If it is not there, this says so, and the test should skip itself.
///
/// `temp_dir` is a directory to keep files in, which should be `env!("CARGO_TARGET_TMPDIR")`.
///
/// The files that come with KiCad are in `../SharedSupport` from the program, as in KiCad's bundle.
pub fn kicad_cli(temp_dir: impl AsRef<Path>) -> Option<PathBuf> {
    let cli = env::var_os("KICAD_CLI").map_or_else(|| DEFAULT_CLI.into(), PathBuf::from);
    if !cli.is_file() {
        eprintln!("skipped: no kicad-cli at {} (set KICAD_CLI)", cli.display());
        return None;
    }

    #[cfg(target_os = "macos")]
    let cli = macos::background_cli(&cli, temp_dir.as_ref())
        .unwrap_or_else(|error| panic!("cannot make a bundle for {}: {error}", cli.display()));
    #[cfg(not(target_os = "macos"))]
    let _ = temp_dir;

    Some(cli)
}

/// Finds a checkout of KiCad's source through the environment variable `KICAD_SOURCE_DIR`, or in a
/// directory `kicad` next to this workspace. If it is not there, this says so, and the test should
/// skip itself.
///
/// Its files must not be changed, so tests should work on [copies](copy_projects).
pub fn kicad_source_dir() -> Option<PathBuf> {
    let default = || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../kicad");
    let dir = env::var_os("KICAD_SOURCE_DIR").map_or_else(default, PathBuf::from);
    if !dir.join("qa/data").is_dir() {
        eprintln!("skipped: no KiCad checkout at {} (set KICAD_SOURCE_DIR)", dir.display());
        return None;
    }
    Some(dir)
}

/// Copies the schematics and project files below a directory, since KiCad writes files next to those
/// it opens. Gives the schematics that are the roots of projects, the largest first.
pub fn copy_projects(from: &Path, to: &Path) -> io::Result<Vec<PathBuf>> {
    let mut copies = Vec::new();
    copy_files(from, to, &mut copies)?;
    // The other sheets are part of the projects.
    copies.retain(|(path, _)| path.with_extension("kicad_pro").exists());
    copies.sort_by(|(a, a_size), (b, b_size)| b_size.cmp(a_size).then_with(|| a.cmp(b)));
    Ok(copies.into_iter().map(|(path, _)| path).collect())
}

fn copy_files(from: &Path, to: &Path, schematics: &mut Vec<(PathBuf, u64)>) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let path = entry?.path();
        let copy = to.join(path.file_name().unwrap_or_default());
        let extension = path.extension().unwrap_or_default();
        if path.is_dir() {
            copy_files(&path, &copy, schematics)?;
        } else if extension == "kicad_sch" || extension == "kicad_pro" {
            fs::create_dir_all(to)?;
            let size = fs::copy(&path, &copy)?;
            if extension == "kicad_sch" {
                schematics.push((copy, size));
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        ffi::OsStr,
        fs,
        hash::{DefaultHasher, Hash as _, Hasher as _},
        io,
        os::unix::fs::symlink,
        path::{Path, PathBuf},
        process,
        sync::atomic::{AtomicUsize, Ordering},
    };

    const INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key>
    <string>kicad-cli</string>
    <key>CFBundleIdentifier</key>
    <string>org.kanga.ecad.kicad-cli</string>
    <key>CFBundleName</key>
    <string>kicad-cli</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSBackgroundOnly</key>
    <true/>
</dict>
</plist>
"#;

    /// Tells apart the bundles that this process is making.
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    /// Makes a bundle in `temp_dir` with a copy of the program and links to the rest of KiCad's
    /// bundle, unless there already is one, and returns the path of the copy. A program that is not
    /// in a bundle does not need this.
    pub(crate) fn background_cli(cli: &Path, temp_dir: &Path) -> io::Result<PathBuf> {
        let cli = cli.canonicalize()?;
        let Some(contents) = cli.ancestors().nth(2) else { return Ok(cli) };
        if contents.file_name() != Some(OsStr::new("Contents")) {
            return Ok(cli);
        }

        // An updated KiCad gets a new bundle.
        let metadata = cli.metadata()?;
        let mut hasher = DefaultHasher::new();
        (&cli, metadata.len(), metadata.modified()?).hash(&mut hasher);
        let bundle = temp_dir.join(format!("kicad-cli-{:016x}.app", hasher.finish()));
        let background_cli = bundle.join("Contents/MacOS/kicad-cli");
        if background_cli.is_file() {
            return Ok(background_cli);
        }

        // Other tests may be doing the same, so this one appears all at once.
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let partial = temp_dir.join(format!("kicad-cli-{}-{number}.partial", process::id()));
        fill_bundle(&partial.join("Contents"), contents, &cli)?;
        if let Err(error) = fs::rename(&partial, &bundle) {
            fs::remove_dir_all(&partial)?;
            if !background_cli.is_file() {
                return Err(error);
            }
        }
        Ok(background_cli)
    }

    fn fill_bundle(ours: &Path, theirs: &Path, cli: &Path) -> io::Result<()> {
        fs::create_dir_all(ours.join("MacOS"))?;
        fs::write(ours.join("Info.plist"), INFO_PLIST)?;
        fs::copy(cli, ours.join("MacOS/kicad-cli"))?;

        for entry in fs::read_dir(theirs)? {
            let entry = entry?;
            let name = entry.file_name();
            if !["Info.plist", "MacOS", "_CodeSignature"].iter().any(|&other| name == other) {
                symlink(entry.path(), ours.join(&name))?;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use {super::*, std::thread};

        #[test]
        fn makes_one_bundle() {
            let dir = std::env::temp_dir().join(format!("kanga-kicad-cli-{}", process::id()));
            let contents = dir.join("KiCad.app/Contents");
            for name in ["MacOS", "SharedSupport", "_CodeSignature"] {
                fs::create_dir_all(contents.join(name)).unwrap();
            }
            fs::write(contents.join("Info.plist"), "theirs").unwrap();
            fs::write(contents.join("SharedSupport/file"), "shared").unwrap();
            let cli = contents.join("MacOS/kicad-cli");
            fs::write(&cli, "program").unwrap();
            let temp = dir.join("tmp");
            fs::create_dir(&temp).unwrap();

            let copies: Vec<PathBuf> = thread::scope(|scope| {
                let threads: Vec<_> =
                    (0..8).map(|_| scope.spawn(|| background_cli(&cli, &temp).unwrap())).collect();
                threads.into_iter().map(|thread| thread.join().unwrap()).collect()
            });
            assert!(copies.iter().all(|copy| copy == &copies[0]));
            assert_eq!(fs::read_dir(&temp).unwrap().count(), 1);

            let ours = copies[0].ancestors().nth(2).unwrap();
            assert_eq!(fs::read_to_string(&copies[0]).unwrap(), "program");
            assert_eq!(fs::read_to_string(ours.join("SharedSupport/file")).unwrap(), "shared");
            assert!(fs::read_to_string(ours.join("Info.plist")).unwrap().contains("Background"));
            assert!(!ours.join("_CodeSignature").exists());

            // KiCad's bundle is as it was, and a changed program gets a bundle of its own.
            assert_eq!(fs::read_to_string(contents.join("Info.plist")).unwrap(), "theirs");
            fs::write(&cli, "newer program").unwrap();
            assert_ne!(background_cli(&cli, &temp).unwrap(), copies[0]);

            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn leaves_programs_without_a_bundle() {
            let program = std::env::current_exe().unwrap().canonicalize().unwrap();
            let used = background_cli(&program, Path::new("/nonexistent")).unwrap();
            assert_eq!(used, program);
        }
    }
}
