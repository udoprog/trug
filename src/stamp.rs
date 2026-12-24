//! Fingerprints of what a build step read, and the record of its last run that `trug serve`
//! keeps between builds to decide whether the step runs again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use terrarium_core::{FileId, Filesystem};

use crate::inputs::Inputs;

pub(crate) type Hash = [u8; 32];

/// A hash over a step's configuration and the hashes of the outputs it consumes.
pub(crate) struct Key(Sha256);

impl Key {
    pub fn new(step: &str) -> Self {
        Self(Sha256::new()).str(step)
    }

    pub fn str(self, value: &str) -> Self {
        self.bytes(value.as_bytes())
    }

    pub fn path(self, value: &Path) -> Self {
        self.bytes(value.as_os_str().as_encoded_bytes())
    }

    /// The file's length, modification time and identity, not its contents.
    pub fn stat(self, fs: &Filesystem, path: &Path) -> Self {
        self.debug(&meta(fs, path))
    }

    /// For in-memory records only: `Debug` output is stable within one binary.
    pub fn debug(self, value: &impl std::fmt::Debug) -> Self {
        self.str(&format!("{value:?}"))
    }

    pub fn bytes(mut self, value: &[u8]) -> Self {
        self.0.update((value.len() as u64).to_le_bytes());
        self.0.update(value);
        self
    }

    pub fn finish(self) -> Hash {
        self.0.finalize().into()
    }
}

/// What decides that a file changed without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Meta {
    len: u64,
    mtime: Option<SystemTime>,
    id: FileId,
}

fn meta(fs: &Filesystem, path: &Path) -> Option<Meta> {
    let m = fs.metadata(path).ok()?;
    Some(Meta {
        len: m.len(),
        mtime: m.modified().ok().map(SystemTime::from),
        id: m.id(),
    })
}

pub(crate) fn is_newer(fs: &Filesystem, path: &Path, since: SystemTime) -> bool {
    let mtime = meta(fs, path).and_then(|meta| meta.mtime);
    mtime.is_some_and(|mtime| mtime >= since)
}

fn content(fs: &Filesystem, path: &Path) -> Option<Hash> {
    fs.read(path).ok().map(|bytes| Sha256::digest(bytes).into())
}

/// Files as they were just before they were read.
#[derive(Debug, Default)]
pub(crate) struct Before(BTreeMap<PathBuf, Option<Hash>>);

impl Before {
    pub fn note(&mut self, fs: &Filesystem, path: PathBuf) {
        let hash = content(fs, &path);
        self.0.insert(path, hash);
    }

    /// Those which have changed since.
    pub fn stale(&self, fs: &Filesystem) -> impl Iterator<Item = &PathBuf> {
        let changed = |(path, hash): &(&PathBuf, &Option<Hash>)| content(fs, path) != **hash;
        self.0.iter().filter(changed).map(|(path, _)| path)
    }
}

/// What is skipped below a tree: build output, staging and version control.
#[derive(Clone)]
pub(crate) struct Walk {
    /// What a step reads from.
    pub fs: Filesystem,
    pub skip: Vec<PathBuf>,
    /// Names starting with this are dist's staging siblings.
    pub staging_prefix: String,
    /// The directory dist and its siblings are in, and the names in it once the build's staging
    /// was there.
    pub beside: Option<(PathBuf, Option<Hash>)>,
}

impl Walk {
    pub(crate) fn skipped(&self, path: &Path) -> bool {
        let name = path.file_name().map(|n| n.to_string_lossy());
        self.skip.iter().any(|dir| path.starts_with(dir))
            || name.is_some_and(|n| n == ".git" || n.starts_with(&self.staging_prefix))
    }

    /// Notes the names in `dir`, which holds dist, before any step runs.
    pub(crate) fn start_beside(&mut self, dir: &Path) {
        self.beside = Some((dir.to_owned(), self.listing(dir)));
    }

    /// Whether `dir`'s entries may have changed since `since`, or the start of the build for
    /// the directory which holds dist: making the staging directory moves its mtime.
    fn listing_moved(&self, dir: &Path, listing: Option<Hash>, since: SystemTime) -> bool {
        let fs = &self.fs;
        if !is_newer(fs, dir, since) {
            return false;
        }
        match &self.beside {
            Some((beside, before)) if crate::dist::real(fs, dir) == *beside => *before != listing,
            _ => true,
        }
    }

    /// The names in `dir`, in order, without what is skipped.
    fn listing(&self, dir: &Path) -> Option<Hash> {
        let fs = &self.fs;
        let mut names: Vec<_> = fs
            .read_dir(dir)
            .ok()?
            .flatten()
            .filter(|entry| !self.skipped(&entry.path()))
            .map(|entry| entry.file_name())
            .collect();
        names.sort();
        let mut hasher = Sha256::new();
        for name in names {
            hasher.update(name.as_encoded_bytes());
            hasher.update([0]);
        }
        Some(hasher.finalize().into())
    }

    /// The files at or below `path` modified at or after `since`.
    fn newer(&self, path: &Path, since: SystemTime, out: &mut BTreeSet<PathBuf>) {
        let fs = &self.fs;
        let mut pending = vec![path.to_owned()];
        while let Some(at) = pending.pop() {
            let is_dir = fs.is_dir(&at);
            for entry in fs.read_dir(&at).into_iter().flatten().flatten() {
                let path = entry.path();
                if self.skipped(&path) {
                    continue;
                }
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    pending.push(path);
                } else if is_newer(fs, &path, since) {
                    out.insert(path);
                }
            }
            if !is_dir && is_newer(fs, &at, since) {
                out.insert(at);
            }
        }
    }

    /// Every file below `dir` with its metadata, in order; `None` when `dir` is missing.
    fn tree(&self, dir: &Path) -> Option<Hash> {
        self.tree_newest(dir).map(|(hash, _)| hash)
    }

    /// [`Walk::tree`], with the newest mtime among the files and directories it walked. A
    /// directory's mtime moves when an entry is added or removed, so a skipped child (dist's
    /// staging sibling, say) moves its parent's; `dir`'s own counts only when it is a file.
    fn tree_newest(&self, dir: &Path) -> Option<(Hash, Option<SystemTime>)> {
        let fs = &self.fs;
        let mut hasher = Sha256::new();
        if fs.is_file(dir) {
            let meta = meta(fs, dir);
            hasher.update(format!("{meta:?}"));
            return Some((hasher.finalize().into(), meta.and_then(|m| m.mtime)));
        }
        if !fs.is_dir(dir) {
            return None;
        }
        let mut newest = None;
        let mut pending = vec![dir.to_owned()];
        let mut files = Vec::new();
        while let Some(at) = pending.pop() {
            let Ok(entries) = fs.read_dir(&at) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if self.skipped(&path) {
                    continue;
                }
                match entry.file_type() {
                    Ok(t) if t.is_dir() => {
                        // Not `entry.metadata()`: Windows answers that from the parent's
                        // listing, where NTFS updates a directory's mtime late.
                        newest = newest.max(meta(fs, &path).and_then(|m| m.mtime));
                        pending.push(path);
                    }
                    _ => files.push(path),
                }
            }
        }
        files.sort();
        for file in files {
            let meta = meta(fs, &file);
            newest = newest.max(meta.and_then(|m| m.mtime));
            hasher.update(file.as_os_str().as_encoded_bytes());
            hasher.update(format!("{meta:?}"));
        }
        Some((hasher.finalize().into(), newest))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Stamp {
    /// A file's metadata and content hash, `None` when missing; metadata is checked first.
    File(Option<Meta>, Option<Hash>),
    /// The names in a directory.
    Dir(Option<Hash>),
    /// Every path and file metadata below a directory.
    Tree(Option<Hash>),
}

impl Stamp {
    fn file(fs: &Filesystem, path: &Path) -> Self {
        let meta = meta(fs, path);
        Stamp::File(meta, meta.and_then(|_| content(fs, path)))
    }

    /// Whether `path` no longer matches; a file whose metadata moved but whose contents are
    /// the same stays unchanged, and takes the new metadata once that is old enough to trust.
    fn changed(&mut self, path: &Path, walk: &Walk) -> bool {
        let fs = &walk.fs;
        match self {
            Stamp::File(old_meta, old_hash) => {
                let now = meta(fs, path);
                if now == *old_meta {
                    return false;
                }
                let since = racy_since();
                let hash = now.and_then(|_| content(fs, path));
                if old_hash.is_none() || hash != *old_hash {
                    return true;
                }
                // A write within the same clock tick could leave the metadata as it is now, so
                // a file written just now is read again next time.
                if now.and_then(|m| m.mtime).is_some_and(|t| t < since) {
                    *old_meta = now;
                }
                false
            }
            Stamp::Dir(hash) => walk.listing(path) != *hash,
            Stamp::Tree(hash) => walk.tree(path) != *hash,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    File,
    Dir,
    Tree,
}

/// The stamps of a step's inputs, taken once it has run.
#[derive(Debug, Default)]
pub(crate) struct Stamps {
    entries: Vec<(PathBuf, Kind, Stamp)>,
    /// An input was written while the step ran, so its output may be older than the stamp.
    racy: bool,
}

impl Stamps {
    /// Stamps `inputs` and the `guards` (outputs the step left in caches, checked so a cleaned
    /// cache reruns it). An input modified at or after `since` makes the record dirty.
    pub fn take(inputs: &Inputs, guards: &[PathBuf], since: SystemTime, walk: &Walk) -> Self {
        let fs = &walk.fs;
        let mut entries = Vec::new();
        let mut racy = false;
        let all = inputs
            .files
            .iter()
            .map(|p| (p, Kind::File))
            .chain(inputs.dirs.iter().map(|p| (p, Kind::Dir)))
            .chain(inputs.trees.iter().map(|p| (p, Kind::Tree)));
        for (path, kind) in all {
            let (stamp, moved) = match kind {
                // Its walked entries, not its root: see `Walk::tree_newest`.
                Kind::Tree => {
                    let tree = walk.tree_newest(path);
                    (
                        Stamp::Tree(tree.map(|(hash, _)| hash)),
                        tree.and_then(|(_, t)| t).is_some_and(|t| t >= since),
                    )
                }
                Kind::Dir => {
                    let listing = walk.listing(path);
                    let moved = walk.listing_moved(path, listing, since);
                    (Stamp::Dir(listing), moved)
                }
                Kind::File => (Stamp::file(fs, path), is_newer(fs, path, since)),
            };
            racy |= moved;
            entries.push((path.clone(), kind, stamp));
        }
        for path in guards {
            entries.push((path.clone(), Kind::File, Stamp::File(meta(fs, path), None)));
        }
        Self { entries, racy }
    }

    /// The inputs which are no longer as they were.
    fn stale(&mut self, walk: &Walk) -> impl Iterator<Item = PathBuf> {
        self.entries
            .iter_mut()
            .filter_map(|(path, _, stamp)| stamp.changed(path, walk).then(|| path.clone()))
    }

    pub fn changed(&mut self, walk: &Walk) -> bool {
        self.racy
            || self
                .entries
                .iter_mut()
                .any(|(path, _, stamp)| stamp.changed(path, walk))
    }
}

pub(crate) const RACY_MARGIN: std::time::Duration = std::time::Duration::from_millis(20);

/// A file modified at or after this may be written again without its mtime moving. File times
/// come from a coarse clock that can lag this one by a tick.
pub(crate) fn racy_since() -> SystemTime {
    SystemTime::now()
        .checked_sub(RACY_MARGIN)
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

/// What a step saw while it ran.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    /// What it read, stamped once it has run.
    pub inputs: Inputs,
    /// Watched as trees but not stamped: where a module's grants could match a new file.
    pub watch: Vec<PathBuf>,
    /// Outputs it left in caches, stamped so a cleaned cache reruns it.
    pub guards: Vec<PathBuf>,
    /// Its inputs can't be known, so it always runs.
    pub unknown: bool,
}

/// The last run of one step.
#[derive(Debug)]
struct Record<T> {
    key: Hash,
    /// When it started.
    since: SystemTime,
    /// Merged with the last good run's when it failed, so fixing either side rebuilds.
    seen: Seen,
    stamps: Stamps,
    /// The output and its hash; `None` when it failed.
    out: Option<(T, Hash)>,
}

/// One step's record, if it has run.
#[derive(Debug)]
pub(crate) struct Slot<T>(Option<Record<T>>);

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Clone> Slot<T> {
    /// The last output, when the step needn't run again for `key`.
    pub fn reuse(&mut self, key: &Hash, walk: &Walk) -> Option<(T, Hash)> {
        let record = self.0.as_mut()?;
        if record.seen.unknown || record.key != *key || record.out.is_none() {
            return None;
        }
        if record.stamps.changed(walk) {
            return None;
        }
        record.out.clone()
    }

    /// Runs the step and keeps what it saw and produced as its record.
    pub fn run<E>(
        &mut self,
        key: Hash,
        walk: &Walk,
        run: impl FnOnce(&mut Seen) -> Result<T, E>,
        hash: impl FnOnce(&T) -> Hash,
    ) -> Result<(T, Hash), E> {
        let since = racy_since();
        let mut seen = Seen::default();
        let result = run(&mut seen).map(|value| {
            let hash = hash(&value);
            (value, hash)
        });
        let stamps = if result.is_ok() {
            Stamps::take(&seen.inputs, &seen.guards, since, walk)
        } else {
            if let Some(old) = self.0.take() {
                seen.inputs.extend(old.seen.inputs);
                seen.watch.extend(old.seen.watch);
            }
            Stamps::default()
        };
        self.0 = Some(Record {
            key,
            since,
            seen,
            stamps,
            out: result.as_ref().ok().cloned(),
        });
        result
    }
}

impl<T> Slot<T> {
    /// What the step read and watches, failed runs included.
    pub fn add_inputs(&self, to: &mut Inputs) {
        if let Some(record) = &self.0 {
            to.extend(record.seen.inputs.clone());
            to.trees.extend(record.seen.watch.iter().cloned());
        }
    }

    /// Adds the inputs written after both `start` and the start of the step, or changed since it
    /// ended.
    pub fn stale(&mut self, walk: &Walk, start: SystemTime, to: &mut BTreeSet<PathBuf>) {
        let Some(record) = &mut self.0 else {
            return;
        };
        let inputs = &record.seen.inputs;
        for path in inputs.files.iter().chain(&inputs.trees) {
            walk.newer(path, record.since.max(start), to);
        }
        for path in record.stamps.stale(walk) {
            // A changed tree is better told by the files in it.
            if !to
                .range(path.clone()..)
                .next()
                .is_some_and(|to| to.starts_with(&path))
            {
                to.insert(path);
            }
        }
    }

    /// What the step read in its last run, without what it only watches.
    pub fn inputs(&self) -> Option<&Inputs> {
        self.0.as_ref().map(|r| &r.seen.inputs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_changed_during_or_after_a_run_are_stale() {
        let fs = &crate::testing::memory();
        let dir = crate::testing::temp(fs, "stale");
        fs.create_dir_all(dir.join("tree/sub")).unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(60);
        for name in ["a", "b", "gone", "tree/c", "tree/sub/d"] {
            fs.write(dir.join(name), name).unwrap();
            let file = fs
                .open_with(
                    dir.join(name),
                    terrarium_core::OpenOptions::new().write(true),
                )
                .unwrap();
            file.set_modified(old).unwrap();
        }
        let inputs = Inputs {
            files: ["a", "b", "gone"].map(|name| dir.join(name)).into(),
            trees: [dir.join("tree")].into(),
            ..Inputs::new()
        };
        let stale = |slot: &mut Slot<()>| {
            let mut stale = BTreeSet::new();
            slot.stale(&walk(fs), old, &mut stale);
            stale
        };
        for ok in [true, false] {
            let mut slot = Slot::default();
            let result = slot.run(
                [0; 32],
                &walk(fs),
                |seen| {
                    seen.inputs = inputs.clone();
                    if !ok {
                        fs.write(dir.join("a"), "during").unwrap();
                    }
                    ok.then_some(()).ok_or(())
                },
                |()| [0; 32],
            );
            assert_eq!(result.is_ok(), ok);
            if ok {
                assert!(stale(&mut slot).is_empty());
                fs.write(dir.join("b"), "after").unwrap();
                fs.write(dir.join("tree/sub/d"), "after").unwrap();
                fs.remove_file(dir.join("gone")).unwrap();
                let after = ["b", "gone", "tree/sub/d"].map(|name| dir.join(name));
                assert_eq!(stale(&mut slot), after.into());
            } else {
                assert!(stale(&mut slot).contains(&dir.join("a")));
            }
        }
    }

    fn walk(fs: &Filesystem) -> Walk {
        Walk {
            fs: fs.clone(),
            skip: Vec::new(),
            staging_prefix: ".dist.trug-".into(),
            beside: None,
        }
    }

    #[test]
    fn staging_beside_a_listed_directory_changes_nothing() {
        let fs = &crate::testing::memory();
        let dir = crate::testing::temp(fs, "beside");
        // As dist's directory is given to it.
        let dir = crate::dist::real(fs, &dir);
        fs.write(dir.join("a.scss"), "").unwrap();
        let inputs = Inputs {
            dirs: [dir.clone()].into(),
            ..Inputs::new()
        };
        let since = SystemTime::now() - RACY_MARGIN;
        crate::files::create_dir(fs, dir.join(".dist.trug-staging-1")).unwrap();
        let mut walk = walk(fs);
        walk.start_beside(&dir);
        let mut stamps = Stamps::take(&inputs, &[], since, &walk);
        assert!(!stamps.changed(&walk));
        fs.remove_dir(dir.join(".dist.trug-staging-1")).unwrap();
        assert!(!stamps.changed(&walk));

        // Another name which appears after the start, or after the step, does count.
        fs.write(dir.join("b.scss"), "").unwrap();
        assert!(stamps.changed(&walk));
        let mut stamps = Stamps::take(&inputs, &[], since, &walk);
        assert!(stamps.changed(&walk));
        // In any other directory only the time tells.
        walk.beside = None;
        assert!(Stamps::take(&inputs, &[], since, &walk).changed(&walk));
    }

    fn temp(fs: &Filesystem, name: &str) -> PathBuf {
        crate::testing::temp(fs, name)
    }

    fn key() -> Hash {
        Key::new("test").finish()
    }

    /// A slot whose one run read `inputs`, written before it started.
    fn ran_once(fs: &Filesystem, inputs: Inputs) -> Slot<u32> {
        std::thread::sleep(RACY_MARGIN.saturating_mul(2));
        let mut slot = Slot::default();
        ran(fs, &mut slot, inputs, false, Ok(1));
        slot
    }

    fn ran(
        fs: &Filesystem,
        slot: &mut Slot<u32>,
        inputs: Inputs,
        unknown: bool,
        result: Result<u32, ()>,
    ) {
        let _ = slot.run(
            key(),
            &walk(fs),
            |seen| {
                seen.inputs = inputs;
                seen.unknown = unknown;
                result
            },
            |_| [0; 32],
        );
    }

    #[test]
    fn files_are_checked_by_contents_behind_their_metadata() {
        let fs = &crate::testing::memory();
        let dir = temp(fs, "files");
        let file = dir.join("a.scss");
        fs.write(&file, "a").unwrap();
        let mut slot = ran_once(
            fs,
            Inputs {
                files: [file.clone(), dir.join("missing.scss")].into(),
                ..Inputs::default()
            },
        );
        assert!(slot.reuse(&key(), &walk(fs)).is_some());
        assert!(slot.reuse(&Key::new("other").finish(), &walk(fs)).is_none());
        // Rewritten with the same contents: a new inode and mtime, still clean.
        fs.remove_file(&file).unwrap();
        fs.write(&file, "a").unwrap();
        assert!(slot.reuse(&key(), &walk(fs)).is_some());
        // Edited within the same clock tick: neither its length nor its mtime moves.
        let mtime = fs.metadata(&file).unwrap().modified().unwrap();
        fs.write(&file, "b").unwrap();
        let edited = fs
            .open_with(&file, terrarium_core::OpenOptions::new().write(true))
            .unwrap();
        edited.set_modified(mtime).unwrap();
        drop(edited);
        assert!(slot.reuse(&key(), &walk(fs)).is_none());
        // A missing file that appears.
        let mut slot = ran_once(
            fs,
            Inputs {
                files: [dir.join("missing.scss")].into(),
                ..Inputs::default()
            },
        );
        assert!(slot.reuse(&key(), &walk(fs)).is_some());
        fs.write(dir.join("missing.scss"), "").unwrap();
        assert!(slot.reuse(&key(), &walk(fs)).is_none());
    }

    #[test]
    fn dirs_are_checked_by_names_and_trees_by_everything_below() {
        let fs = &crate::testing::memory();
        let dir = temp(fs, "dirs");
        fs.create_dir_all(dir.join("tree/sub")).unwrap();
        fs.write(dir.join("tree/sub/a.txt"), "a").unwrap();
        let mut listed = ran_once(
            fs,
            Inputs {
                dirs: [dir.clone()].into(),
                ..Inputs::default()
            },
        );
        let mut tree = ran_once(
            fs,
            Inputs {
                trees: [dir.join("tree")].into(),
                ..Inputs::default()
            },
        );
        assert!(tree.reuse(&key(), &walk(fs)).is_some());
        fs.write(dir.join("tree/sub/a.txt"), "changed").unwrap();
        assert!(listed.reuse(&key(), &walk(fs)).is_some());
        assert!(tree.reuse(&key(), &walk(fs)).is_none());
        fs.write(dir.join("new.txt"), "").unwrap();
        assert!(listed.reuse(&key(), &walk(fs)).is_none());
    }

    #[test]
    fn trees_are_racy_by_what_they_walk_not_their_root() {
        let fs = &crate::testing::memory();
        let dir = temp(fs, "racy-tree");
        fs.create_dir_all(dir.join("sub")).unwrap();
        fs.write(dir.join("sub/a.txt"), "a").unwrap();
        std::thread::sleep(RACY_MARGIN.saturating_mul(2));
        let inputs = Inputs {
            trees: [dir.clone()].into(),
            ..Inputs::default()
        };
        let run = |slot: &mut Slot<u32>, during: &dyn Fn()| {
            let _ = slot.run(
                key(),
                &walk(fs),
                |seen| {
                    during();
                    seen.inputs = inputs.clone();
                    Ok::<_, ()>(1)
                },
                |_| [0; 32],
            );
        };
        // A staging sibling made and removed while it ran moves only the root's mtime.
        let mut slot = Slot::default();
        run(&mut slot, &|| {
            let staging = dir.join(".dist.trug-1");
            crate::files::create_dir(fs, &staging).unwrap();
            fs.remove_dir(&staging).unwrap();
        });
        assert!(slot.reuse(&key(), &walk(fs)).is_some());
        // A file added below it, or one removed, is racy.
        std::thread::sleep(RACY_MARGIN.saturating_mul(2));
        run(&mut slot, &|| fs.write(dir.join("sub/b.txt"), "b").unwrap());
        assert!(slot.reuse(&key(), &walk(fs)).is_none());
        std::thread::sleep(RACY_MARGIN.saturating_mul(2));
        run(&mut slot, &|| {
            fs.remove_file(dir.join("sub/b.txt")).unwrap()
        });
        assert!(slot.reuse(&key(), &walk(fs)).is_none());
    }

    #[test]
    fn racy_unknown_and_failed_records_rerun() {
        let fs = &crate::testing::memory();
        let dir = temp(fs, "racy");
        let a = dir.join("a");
        fs.write(&a, "a").unwrap();
        let inputs = Inputs {
            files: [a.clone()].into(),
            ..Inputs::default()
        };
        // Written while the step ran.
        let mut slot = Slot::default();
        let _ = slot.run(
            key(),
            &walk(fs),
            |seen| {
                fs.write(&a, "b")?;
                seen.inputs = inputs.clone();
                Ok::<_, std::io::Error>(1)
            },
            |_| [0; 32],
        );
        assert!(slot.reuse(&key(), &walk(fs)).is_none());
        std::thread::sleep(RACY_MARGIN.saturating_mul(2));
        ran(fs, &mut slot, inputs.clone(), true, Ok(1));
        assert!(slot.reuse(&key(), &walk(fs)).is_none());
        ran(fs, &mut slot, inputs.clone(), false, Ok(1));
        assert_eq!(slot.reuse(&key(), &walk(fs)), Some((1, [0; 32])));
        // A failure keeps watching what the good run read.
        let b = Inputs {
            files: [dir.join("b")].into(),
            ..Inputs::default()
        };
        ran(fs, &mut slot, b, false, Err(()));
        assert!(slot.reuse(&key(), &walk(fs)).is_none());
        let mut watched = Inputs::new();
        slot.add_inputs(&mut watched);
        assert_eq!(watched.files, [a, dir.join("b")].into());
    }
}
