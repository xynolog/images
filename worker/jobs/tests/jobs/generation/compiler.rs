//! The `typst` program on the path, with what it was told to compile kept.
//!
//! One source compiles to the same bytes every time, so a test says which
//! PDF it expects by the source it is of.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use xynolog_worker_typst::{LandedCompile, Refused, TypstCompiler};

/// A compiler whose sources are kept in a directory of its own, which goes
/// with it.
pub struct Compiler {
    directory: PathBuf,
    pub program: TypstCompiler,
}

impl Compiler {
    pub fn recording() -> Compiler {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let directory = std::env::temp_dir().join(format!(
            "xynolog-worker-jobs-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).expect("a directory for the sources");
        let recording =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/jobs/generation/recording-typst.sh");
        symlink(on_path(), directory.join("typst")).expect("a link to the program");
        symlink(recording, directory.join("recording")).expect("a link to what keeps the sources");
        Compiler {
            program: TypstCompiler::running(directory.join("recording")),
            directory,
        }
    }

    /// Each source it was told to compile, in order, as it was told it.
    pub fn sources(&self) -> Vec<String> {
        (0..)
            .map(|nth| self.directory.join(format!("source-{nth}")))
            .take_while(|source| source.exists())
            .map(|source| fs::read_to_string(source).expect("a source is text"))
            .collect()
    }

    /// The PDF of the nth source it compiles, from 0, is made to weigh `bytes`.
    pub fn weighs(&self, nth: usize, bytes: usize) {
        fs::write(
            self.directory.join(format!("weight-{nth}")),
            bytes.to_string(),
        )
        .expect("the weight is told");
    }

    /// The compile of the nth source, from 0, ends only once it is let go. It
    /// is said before that compile begins: one under way may have looked.
    pub fn hold(&self, nth: usize) {
        fs::write(self.directory.join(format!("held-{nth}")), "").expect("the compile is held");
    }

    pub fn let_go(&self, nth: usize) {
        fs::remove_file(self.directory.join(format!("held-{nth}"))).expect("the compile was held");
    }
}

impl Drop for Compiler {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

/// The program, by its whole path.
fn on_path() -> PathBuf {
    let path = std::env::var_os("PATH").expect("the tests have a path");
    std::env::split_paths(&path)
        .map(|directory| directory.join("typst"))
        .find(|program| program.is_file())
        .expect("the `typst` program is on the path")
}

/// The PDF `source` compiles to.
pub async fn pdf_of(source: &str) -> Vec<u8> {
    TypstCompiler::running(on_path())
        .compile(source)
        .await
        .expect("the compiler is run")
        .expect("the source compiles")
}

/// What the compiler says of a `source` it refuses.
pub async fn refusal_of(source: &str) -> String {
    let Err(Refused(said)) = TypstCompiler::running(on_path())
        .compile(source)
        .await
        .expect("the compiler is run")
    else {
        panic!("the source compiles: {source}")
    };
    said
}

/// The PDF `source` compiles to with the end of each of `claims` marked, each
/// where the source first has it, and where each mark landed, or what the
/// compiler says of the marked source.
pub async fn landing_of(source: &str, claims: &[&str]) -> Result<LandedCompile, String> {
    let ends: Vec<usize> = claims
        .iter()
        .map(|claim| {
            let (before, _) = source.split_once(claim).expect("the source has the claim");
            before.chars().count() + claim.chars().count()
        })
        .collect();
    TypstCompiler::running(on_path())
        .compile_landing(source, &ends)
        .await
        .expect("the compiler is run")
        .map_err(|Refused(said)| said)
}
