//! Folder comparison: one tree of every name found under 2 or 3 folders,
//! each marked the same, different or missing somewhere; plus copy and delete.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub struct Meta {
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Same,
    Different,
    /// Not on every side.
    Missing,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub meta: [Option<Meta>; 3],
    pub state: State,
    pub children: Vec<Node>,
    pub error: Option<String>,
}

impl Node {
    pub fn is_dir(&self) -> bool {
        self.meta.iter().flatten().any(|m| m.is_dir)
    }

    /// The node at a path of names below this one.
    pub fn find(&self, rel: &[String]) -> Option<&Node> {
        match rel.split_first() {
            None => Some(self),
            Some((first, rest)) => self.children.iter().find(|c| &c.name == first)?.find(rest),
        }
    }

    /// How many files below differ or are missing.
    pub fn changed_files(&self) -> usize {
        if !self.is_dir() {
            return (self.state != State::Same) as usize;
        }
        self.children.iter().map(Node::changed_files).sum()
    }
}

pub fn scan(roots: &[PathBuf], progress: &AtomicUsize) -> Node {
    let paths: Vec<Option<PathBuf>> = roots.iter().cloned().map(Some).collect();
    let meta = [0, 1, 2].map(|p| roots.get(p).and_then(|r| meta_of(r)));
    let (children, error) = children(&paths, progress);
    let state = if children.iter().all(|c| c.state == State::Same) && error.is_none() { State::Same } else { State::Different };
    Node { name: String::new(), meta, state, children, error }
}

fn meta_of(p: &Path) -> Option<Meta> {
    let l = std::fs::symlink_metadata(p).ok()?;
    let m = std::fs::metadata(p).unwrap_or(l.clone());
    Some(Meta { is_dir: m.is_dir(), is_link: l.file_type().is_symlink(), size: if m.is_dir() { 0 } else { m.len() }, modified: m.modified().ok() })
}

fn children(paths: &[Option<PathBuf>], progress: &AtomicUsize) -> (Vec<Node>, Option<String>) {
    let n = paths.len();
    let mut names: BTreeMap<String, [Option<Meta>; 3]> = BTreeMap::new();
    let mut error = None;
    for (p, dir) in paths.iter().enumerate() {
        let Some(dir) = dir else { continue };
        match std::fs::read_dir(dir) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if let Some(m) = meta_of(&e.path()) {
                        names.entry(name).or_insert([None, None, None])[p] = Some(m);
                    }
                }
            }
            Err(e) => error = Some(format!("{}: {e}", dir.display())),
        }
    }
    let mut out: Vec<Node> = names
        .into_iter()
        .map(|(name, meta)| {
            let sub: Vec<Option<PathBuf>> = (0..n).map(|p| meta[p].as_ref().and(paths[p].as_ref()).map(|d| d.join(&name))).collect();
            let all = (0..n).all(|p| meta[p].is_some());
            let dirs: Vec<bool> = meta.iter().take(n).flatten().map(|m| m.is_dir).collect();
            let (mut kids, mut err, mut state) = (vec![], None, if all { State::Same } else { State::Missing });
            let links: Vec<bool> = meta.iter().take(n).flatten().map(|m| m.is_link).collect();
            if dirs.iter().all(|d| *d) && links.iter().any(|l| *l) {
                // linked folders aren't entered (they can loop); same target counts as the same.
                if all {
                    let targets: Vec<_> = sub.iter().flatten().map(|p| std::fs::read_link(p).ok()).collect();
                    if targets.windows(2).any(|w| w[0] != w[1]) {
                        state = State::Different;
                    }
                }
            } else if dirs.iter().all(|d| *d) {
                (kids, err) = children(&sub, progress);
                if all && (err.is_some() || kids.iter().any(|c| c.state != State::Same)) {
                    state = State::Different;
                }
            } else if dirs.iter().any(|d| *d) {
                if all {
                    state = State::Different;
                }
            } else if all {
                progress.fetch_add(1, Ordering::Relaxed);
                let files: Vec<&PathBuf> = sub.iter().flatten().collect();
                match same_files(&files) {
                    Ok(true) => {}
                    Ok(false) => state = State::Different,
                    Err(e) => {
                        state = State::Different;
                        err = Some(e);
                    }
                }
            }
            Node { name, meta, state, children: kids, error: err }
        })
        .collect();
    sort(&mut out);
    (out, error)
}

pub fn sort(v: &mut [Node]) {
    v.sort_by(|a, b| b.is_dir().cmp(&a.is_dir()).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.name.cmp(&b.name)));
}

fn same_files(files: &[&PathBuf]) -> Result<bool, String> {
    let sizes: Vec<u64> = files.iter().map(|f| std::fs::metadata(f).map(|m| m.len())).collect::<Result<_, _>>().map_err(|e| e.to_string())?;
    if sizes.windows(2).any(|w| w[0] != w[1]) {
        return Ok(false);
    }
    let mut readers: Vec<std::fs::File> = files.iter().map(std::fs::File::open).collect::<Result<_, _>>().map_err(|e| e.to_string())?;
    let mut bufs = vec![vec![0u8; 64 * 1024]; readers.len()];
    loop {
        let mut lens = vec![];
        for (r, b) in readers.iter_mut().zip(bufs.iter_mut()) {
            lens.push(read_full(r, b).map_err(|e| e.to_string())?);
        }
        if lens.windows(2).any(|w| w[0] != w[1]) || bufs.windows(2).any(|w| w[0][..lens[0]] != w[1][..lens[0]]) {
            return Ok(false);
        }
        if lens[0] == 0 {
            return Ok(true);
        }
    }
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Copy a file or a whole folder over `dst` (replacing what's there).
pub fn copy(src: &Path, dst: &Path) -> std::io::Result<usize> {
    let m = std::fs::metadata(src)?;
    if let Ok(d) = std::fs::symlink_metadata(dst) {
        if d.is_dir() != m.is_dir() || d.file_type().is_symlink() {
            remove(dst)?;
        }
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if !m.is_dir() {
        std::fs::copy(src, dst)?;
        return Ok(1);
    }
    std::fs::create_dir_all(dst)?;
    let mut count = 0;
    for e in std::fs::read_dir(src)?.flatten() {
        count += copy(&e.path(), &dst.join(e.file_name()))?;
    }
    Ok(count)
}

pub fn remove(p: &Path) -> std::io::Result<()> {
    let m = std::fs::symlink_metadata(p)?;
    if m.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) }
}

pub fn human(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if v < 1024.0 || unit == "TB" {
            return if unit == "B" { format!("{n} B") } else { format!("{v:.1} {unit}") };
        }
        v /= 1024.0;
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_marks_states_and_copy_fixes_them() {
        let t = std::env::temp_dir().join(format!("oximerge-test-{}", std::process::id()));
        let (a, b) = (t.join("a"), t.join("b"));
        for (p, body) in [("a/same.txt", "x"), ("b/same.txt", "x"), ("a/sub/diff.txt", "1"), ("b/sub/diff.txt", "2"), ("a/only.txt", "o")] {
            std::fs::create_dir_all(t.join(p).parent().unwrap()).unwrap();
            std::fs::write(t.join(p), body).unwrap();
        }
        let progress = AtomicUsize::new(0);
        let root = scan(&[a.clone(), b.clone()], &progress);
        let st = |n: &Node, rel: &[&str]| n.find(&rel.iter().map(|s| s.to_string()).collect::<Vec<_>>()).map(|n| n.state);
        assert_eq!(st(&root, &["same.txt"]), Some(State::Same));
        assert_eq!(st(&root, &["only.txt"]), Some(State::Missing));
        assert_eq!(st(&root, &["sub"]), Some(State::Different));
        assert_eq!(st(&root, &["sub", "diff.txt"]), Some(State::Different));
        assert_eq!(root.children[0].name, "sub");
        assert_eq!(root.changed_files(), 2);
        copy(&a.join("sub"), &b.join("sub")).unwrap();
        copy(&a.join("only.txt"), &b.join("only.txt")).unwrap();
        assert_eq!(scan(&[a, b], &progress).state, State::Same);
        std::fs::remove_dir_all(t).unwrap();
    }
}
