//! Application state: comparison tabs, the documents being merged, folder
//! scans in the background, and what every key and button does. Drawing
//! lives in `views.rs`, which records actions as an `Intent`.

use crate::diff::{self, Block, Kind};
use crate::dirs::{self, Node};
use crate::theme::{Palette, Watcher};
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// One file of a comparison, as lines.
pub struct Doc {
    pub path: PathBuf,
    pub lines: Vec<String>,
    /// The lines as they are on disk.
    orig: Vec<String>,
    pub crlf: bool,
    pub final_nl: bool,
    pub binary: bool,
    /// Not on disk yet; saving creates it.
    pub missing: bool,
    pub error: Option<String>,
}

impl Doc {
    pub fn load(path: &Path) -> Self {
        let mut d = Doc { path: path.to_path_buf(), lines: vec![], orig: vec![], crlf: false, final_nl: true, binary: false, missing: false, error: None };
        match std::fs::read(path) {
            Ok(b) if b[..b.len().min(8192)].contains(&0) => d.binary = true,
            Ok(b) => {
                let text = String::from_utf8_lossy(&b);
                d.crlf = text.contains("\r\n");
                d.final_nl = text.is_empty() || text.ends_with('\n');
                d.lines = text.lines().map(String::from).collect();
                d.orig = d.lines.clone();
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => d.missing = true,
            Err(e) => d.error = Some(e.to_string()),
        }
        d
    }

    pub fn dirty(&self) -> bool {
        self.lines != self.orig
    }

    pub fn save(&mut self) -> Result<(), String> {
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut text = self.lines.join(eol);
        if self.final_nl && !self.lines.is_empty() {
            text += eol;
        }
        if let Some(p) = self.path.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.path, text).map_err(|e| format!("{}: {e}", self.path.display()))?;
        self.orig = self.lines.clone();
        self.missing = false;
        Ok(())
    }

    pub fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path.display().to_string())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub block: usize,
    pub line: [Option<usize>; 3],
}

/// A line being typed into.
pub struct Edit {
    pub pane: usize,
    pub line: usize,
    pub text: String,
    /// Put the text cursor here when the field opens.
    pub cursor: Option<usize>,
}

pub struct FileCmp {
    pub docs: Vec<Doc>,
    pub blocks: Vec<Block>,
    pub rows: Vec<Row>,
    /// The current change (an index into `blocks`).
    pub cur: Option<usize>,
    undo: Vec<Vec<Vec<String>>>,
    redo: Vec<Vec<Vec<String>>>,
    pub edit: Option<Edit>,
    pub scroll_to: Option<usize>,
    /// Scroll just enough to show this row.
    pub reveal: Option<usize>,
    pub hscroll: f32,
    ignore_ws: bool,
}

impl FileCmp {
    pub fn new(paths: &[PathBuf], ignore_ws: bool) -> Self {
        let mut f = Self { docs: paths.iter().map(|p| Doc::load(p)).collect(), blocks: vec![], rows: vec![], cur: None, undo: vec![], redo: vec![], edit: None, scroll_to: None, reveal: None, hscroll: 0.0, ignore_ws };
        f.recompute();
        f.go(1);
        f
    }

    pub fn n(&self) -> usize {
        self.docs.len()
    }

    pub fn set_ignore_ws(&mut self, on: bool) {
        self.ignore_ws = on;
        self.recompute();
    }

    pub fn recompute(&mut self) {
        let lines: Vec<&[String]> = self.docs.iter().map(|d| d.lines.as_slice()).collect();
        self.blocks = diff::blocks(&diff::ids(&lines, self.ignore_ws));
        self.rows.clear();
        for (b, bl) in self.blocks.iter().enumerate() {
            for k in 0..bl.rows() {
                let line = [0, 1, 2].map(|p| (bl.r[p].start + k < bl.r[p].end).then_some(bl.r[p].start + k));
                self.rows.push(Row { block: b, line });
            }
        }
        if self.cur.is_some_and(|c| self.blocks.get(c).is_none_or(|b| b.kind == Kind::Same)) {
            // Keep the place: the nearest change at or after where it was.
            let c = self.cur.unwrap();
            self.cur = (c..self.blocks.len()).chain((0..c).rev()).find(|&b| self.blocks[b].kind != Kind::Same);
        }
    }

    pub fn changes(&self) -> usize {
        self.blocks.iter().filter(|b| b.kind != Kind::Same).count()
    }

    pub fn conflicts(&self) -> usize {
        self.blocks.iter().filter(|b| b.kind == Kind::Conflict).count()
    }

    pub fn dirty(&self) -> bool {
        self.docs.iter().any(Doc::dirty)
    }

    fn snapshot(&mut self) {
        self.undo.push(self.docs.iter().map(|d| d.lines.clone()).collect());
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, redo: bool) {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let Some(state) = from.pop() else { return };
        to.push(self.docs.iter().map(|d| d.lines.clone()).collect());
        for (d, l) in self.docs.iter_mut().zip(state) {
            d.lines = l;
        }
        self.edit = None;
        self.recompute();
    }

    /// Replace pane `to`'s lines of block `b` with pane `from`'s.
    pub fn copy_block(&mut self, b: usize, from: usize, to: usize) {
        let Some(bl) = self.blocks.get(b).cloned() else { return };
        if self.docs[to].binary || self.docs[from].binary {
            return;
        }
        self.snapshot();
        let src: Vec<String> = self.docs[from].lines[bl.r[from].clone()].to_vec();
        self.docs[to].lines.splice(bl.r[to].clone(), src);
        self.cur = Some(b);
        self.recompute();
    }

    /// Three-way: merge again from the middle file as it is on disk (the base),
    /// taking every change only one side made, or both made alike. Conflicts
    /// keep the base's lines. Returns how many changes were taken.
    pub fn merge_all(&mut self) -> usize {
        if self.n() != 3 {
            return 0;
        }
        let base = &self.docs[1].orig;
        let ids = diff::ids(&[&self.docs[0].lines, base, &self.docs[2].lines], self.ignore_ws);
        let (mut merged, mut taken) = (vec![], 0);
        for bl in diff::blocks(&ids) {
            let from = match bl.kind {
                Kind::Same | Kind::Conflict => 1,
                Kind::Change if bl.differs[0] => 0,
                Kind::Change => 2,
            };
            taken += (from != 1) as usize;
            let src = if from == 1 { &base[bl.r[1].clone()] } else { &self.docs[from].lines[bl.r[from].clone()] };
            merged.extend_from_slice(src);
        }
        if merged != self.docs[1].lines {
            self.snapshot();
            self.docs[1].lines = merged;
            self.recompute();
        }
        taken
    }

    /// Move to the next (+1) or previous (-1) change.
    pub fn go(&mut self, dir: i32) {
        let ch: Vec<usize> = (0..self.blocks.len()).filter(|&b| self.blocks[b].kind != Kind::Same).collect();
        let next = match (self.cur, dir > 0) {
            (None, true) => ch.first().copied(),
            (None, false) => ch.last().copied(),
            (Some(c), true) => ch.iter().copied().find(|&b| b > c).or(Some(c)),
            (Some(c), false) => ch.iter().rev().copied().find(|&b| b < c).or(Some(c)),
        };
        if let Some(b) = next {
            self.cur = Some(b);
            self.scroll_to = self.rows.iter().position(|r| r.block == b);
        }
    }

    pub fn row_of(&self, pane: usize, line: usize) -> Option<usize> {
        self.rows.iter().position(|r| r.line[pane] == Some(line))
    }

    pub fn set_line(&mut self, pane: usize, line: usize, text: String) {
        if self.docs[pane].lines.get(line) != Some(&text) {
            let end = (line + 1).min(self.docs[pane].lines.len());
            self.splice(pane, line.min(end)..end, vec![text]);
        }
    }

    pub fn insert_line(&mut self, pane: usize, at: usize, text: String) {
        self.splice(pane, at..at, vec![text]);
    }

    /// Replace some lines of one pane, as one undo step.
    pub fn splice(&mut self, pane: usize, range: std::ops::Range<usize>, new: Vec<String>) {
        let len = self.docs[pane].lines.len();
        let range = range.start.min(len)..range.end.min(len);
        self.snapshot();
        self.docs[pane].lines.splice(range, new);
        self.recompute();
    }

    pub fn reload(&mut self) {
        for d in &mut self.docs {
            *d = Doc::load(&d.path.clone());
        }
        self.edit = None;
        self.undo.clear();
        self.redo.clear();
        self.recompute();
    }
}

pub struct DirCmp {
    pub roots: Vec<PathBuf>,
    pub tree: Option<Node>,
    pub loading: bool,
    pub progress: Arc<AtomicUsize>,
    /// Where we are below the roots.
    pub rel: Vec<String>,
    pub cursor: usize,
    /// Put the cursor on this name once the listing is shown.
    pub select: Option<String>,
    pub reveal: bool,
    pub req: u64,
    /// A file was saved somewhere; scan again when this tab is shown.
    pub stale: bool,
}

impl DirCmp {
    pub fn n(&self) -> usize {
        self.roots.len()
    }

    /// The rows shown: `None` is the ".." row.
    pub fn listing(&self, hide_same: bool) -> Vec<Option<&Node>> {
        let mut v: Vec<Option<&Node>> = if self.rel.is_empty() { vec![] } else { vec![None] };
        if let Some(n) = self.tree.as_ref().and_then(|t| t.find(&self.rel)) {
            v.extend(n.children.iter().filter(|c| !hide_same || c.state != dirs::State::Same).map(Some));
        }
        v
    }

    pub fn here(&self) -> Option<&Node> {
        self.tree.as_ref().and_then(|t| t.find(&self.rel))
    }

    pub fn path(&self, side: usize, name: Option<&str>) -> PathBuf {
        let mut p = self.roots[side].clone();
        for r in &self.rel {
            p.push(r);
        }
        if let Some(n) = name {
            p.push(n);
        }
        p
    }
}

pub struct NewForm {
    pub paths: [String; 3],
    pub three: bool,
    pub error: Option<String>,
}

pub enum TabKind {
    New(NewForm),
    Files(FileCmp),
    Dirs(DirCmp),
}

pub struct Tab {
    pub id: u64,
    pub kind: TabKind,
}

impl Tab {
    pub fn title(&self) -> String {
        let names = |ps: Vec<String>| {
            let mut u = ps.clone();
            u.dedup();
            if u.len() == 1 { u.remove(0) } else { ps.join(" ⟷ ") }
        };
        let fname = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        match &self.kind {
            TabKind::New(_) => "New comparison".into(),
            TabKind::Files(f) => names(f.docs.iter().map(|d| d.name()).collect()) + if f.dirty() { " •" } else { "" },
            TabKind::Dirs(d) => names(d.roots.iter().map(|p| fname(p)).collect()),
        }
    }

    pub fn dirty(&self) -> bool {
        matches!(&self.kind, TabKind::Files(f) if f.dirty())
    }
}

#[derive(Clone, Debug)]
pub enum Intent {
    NewTab,
    CloseTab(usize),
    CloseNow(usize),
    SwitchTab(usize),
    /// Open these 2 or 3 paths, in the current "New comparison" tab if it is one.
    Compare(Vec<String>),
    Save,
    Reload,
    ReloadNow,
    Undo,
    Redo,
    Next,
    Prev,
    CopyBlock { block: usize, from: usize, to: usize },
    /// Alt+Right / Alt+Left on the current change or folder row.
    CopyCurrent(bool),
    MergeAll,
    DirOpen,
    DirUp,
    DirGo(usize),
    DirCopy { name: String, from: usize, to: usize },
    DirCopyNow { name: String, from: usize, to: usize },
    DirDelete { name: String, side: usize },
    DirDeleteNow { name: String, side: usize },
    ToggleWs,
    ToggleSame,
    Palette,
    Zoom(f32),
    Quit,
    QuitNow,
}

pub struct Confirm {
    pub title: String,
    pub body: String,
    pub ok: String,
    pub then: Intent,
}

enum Msg {
    Scanned { tab: u64, req: u64, tree: Node, note: Option<Result<String, String>> },
}

pub struct App {
    pub pal: Palette,
    watcher: Watcher,
    last_poll: Instant,
    pub tabs: Vec<Tab>,
    pub active: usize,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub ctx: egui::Context,
    pub confirm: Option<Confirm>,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_sel: usize,
    pub toast: Option<(String, bool, Instant)>,
    pub recent: Vec<Vec<String>>,
    pub ignore_ws: bool,
    pub hide_same: bool,
    next_id: u64,
    shot: Option<(PathBuf, u32)>,
    shot_rx: Option<Receiver<Result<(), String>>>,
    quitting: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shot: Option<PathBuf>, mut paths: Vec<String>) -> Self {
        crate::views::install_fonts(&cc.egui_ctx);
        let watcher = Watcher::new();
        watcher.palette.apply(&cc.egui_ctx);
        let (tx, rx) = channel();
        let recent: Vec<Vec<String>> = std::fs::read(crate::config_file("recent.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut app = Self {
            pal: watcher.palette,
            watcher,
            last_poll: Instant::now(),
            tabs: vec![],
            active: 0,
            tx,
            rx,
            ctx: cc.egui_ctx.clone(),
            confirm: None,
            palette_open: false,
            palette_query: String::new(),
            palette_sel: 0,
            toast: None,
            recent: if shot.is_some() { vec![] } else { recent },
            ignore_ws: false,
            hide_same: false,
            next_id: 0,
            shot: shot.clone().map(|p| (p, 0)),
            shot_rx: None,
            quitting: false,
        };
        if shot.is_some() && paths.is_empty() {
            let demo = demo_files();
            app.apply(Intent::Compare(vec![demo.join("left").display().to_string(), demo.join("right").display().to_string()]));
            paths = vec![demo.join("left/merge.rs").display().to_string(), demo.join("right/merge.rs").display().to_string()];
        }
        if paths.len() >= 2 {
            app.apply(Intent::Compare(paths));
        } else {
            let mut form = NewForm { paths: Default::default(), three: false, error: None };
            if let Some(p) = paths.first() {
                form.paths[0] = p.clone();
            }
            app.push_tab(TabKind::New(form));
        }
        app
    }

    fn push_tab(&mut self, kind: TabKind) {
        self.next_id += 1;
        self.tabs.push(Tab { id: self.next_id, kind });
        self.active = self.tabs.len() - 1;
    }

    pub fn toast(&mut self, text: impl Into<String>, ok: bool) {
        self.toast = Some((text.into(), ok, Instant::now()));
    }

    fn scan(&mut self, k: usize, op: Option<Box<dyn FnOnce() -> Result<String, String> + Send>>) {
        let Some(Tab { id, kind: TabKind::Dirs(d) }) = self.tabs.get_mut(k) else { return };
        d.req += 1;
        d.loading = true;
        d.stale = false;
        let (tab, req, roots, progress, tx, ctx) = (*id, d.req, d.roots.clone(), d.progress.clone(), self.tx.clone(), self.ctx.clone());
        progress.store(0, std::sync::atomic::Ordering::Relaxed);
        std::thread::spawn(move || {
            let note = op.map(|f| f());
            let tree = dirs::scan(&roots, &progress);
            tx.send(Msg::Scanned { tab, req, tree, note }).ok();
            ctx.request_repaint();
        });
    }

    fn handle(&mut self, m: Msg) {
        match m {
            Msg::Scanned { tab, req, tree, note } => {
                if let Some(Tab { kind: TabKind::Dirs(d), .. }) = self.tabs.iter_mut().find(|t| t.id == tab) {
                    if d.req == req {
                        d.tree = Some(tree);
                        d.loading = false;
                        // Stay as deep as still exists.
                        while !d.rel.is_empty() && d.tree.as_ref().and_then(|t| t.find(&d.rel)).is_none() {
                            d.rel.pop();
                        }
                        d.reveal = true;
                    }
                }
                match note {
                    Some(Ok(t)) => self.toast(t, true),
                    Some(Err(e)) => self.toast(e, false),
                    None => {}
                }
            }
        }
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn remember(&mut self, paths: &[String]) {
        self.recent.retain(|r| r != paths);
        self.recent.insert(0, paths.to_vec());
        self.recent.truncate(16);
        if self.shot.is_some() {
            return;
        }
        let file = crate::config_file("recent.json");
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(b) = serde_json::to_vec_pretty(&self.recent) {
            let _ = std::fs::write(file, b);
        }
    }

    /// What to open for these paths, or why not.
    fn open(&mut self, raw: Vec<String>) -> Result<(), String> {
        let mut paths: Vec<PathBuf> = raw.iter().map(|p| expand(p)).collect();
        if !(2..=3).contains(&paths.len()) {
            return Err("Choose two or three files or folders.".into());
        }
        for p in &paths {
            if !p.exists() {
                return Err(format!("{} doesn't exist.", p.display()));
            }
        }
        let dirs: Vec<bool> = paths.iter().map(|p| p.is_dir()).collect();
        if dirs.iter().any(|d| *d) && !dirs.iter().all(|d| *d) {
            // A file against a folder means the file of the same name in it, like diff does.
            let name = paths.iter().find(|p| !p.is_dir()).and_then(|p| p.file_name()).map(|n| n.to_owned()).unwrap();
            for p in paths.iter_mut().filter(|p| p.is_dir()) {
                p.push(&name);
            }
        }
        let paths: Vec<PathBuf> = paths.into_iter().map(|p| std::fs::canonicalize(&p).unwrap_or(p)).collect();
        let shown: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
        self.remember(&shown);
        let kind = if dirs.iter().all(|d| *d) {
            TabKind::Dirs(DirCmp { roots: paths, tree: None, loading: true, progress: Default::default(), rel: vec![], cursor: 0, select: None, reveal: true, req: 0, stale: false })
        } else {
            TabKind::Files(FileCmp::new(&paths, self.ignore_ws))
        };
        if matches!(self.tabs.get(self.active).map(|t| &t.kind), Some(TabKind::New(_))) {
            self.tabs[self.active].kind = kind;
        } else {
            self.push_tab(kind);
        }
        let k = self.active;
        self.scan(k, None);
        Ok(())
    }

    pub fn apply(&mut self, intent: Intent) {
        let k = self.active;
        let hide_same = self.hide_same;
        match intent {
            Intent::NewTab => {
                if let Some(i) = self.tabs.iter().position(|t| matches!(t.kind, TabKind::New(_))) {
                    self.active = i;
                } else {
                    self.push_tab(TabKind::New(NewForm { paths: Default::default(), three: false, error: None }));
                }
            }
            Intent::CloseTab(i) => {
                if self.tabs.get(i).is_some_and(Tab::dirty) {
                    self.confirm = Some(Confirm { title: "Close without saving?".into(), body: format!("{} has changes that aren't saved.", self.tabs[i].title().trim_end_matches(" •")), ok: "Close".into(), then: Intent::CloseNow(i) });
                } else {
                    self.apply(Intent::CloseNow(i));
                }
            }
            Intent::CloseNow(i) => {
                if i < self.tabs.len() {
                    self.tabs.remove(i);
                }
                if self.tabs.is_empty() {
                    self.apply(Intent::NewTab);
                }
                if self.active >= self.tabs.len() || (self.active > i) {
                    self.active = self.active.saturating_sub(1).min(self.tabs.len() - 1);
                }
                self.after_switch();
            }
            Intent::SwitchTab(i) => {
                self.active = i.min(self.tabs.len() - 1);
                self.after_switch();
            }
            Intent::Compare(paths) => {
                if let Err(e) = self.open(paths) {
                    if let Some(Tab { kind: TabKind::New(f), .. }) = self.tabs.get_mut(k) {
                        f.error = Some(e);
                    } else {
                        self.toast(e, false);
                    }
                }
            }
            Intent::Save => {
                let mut saved = 0;
                let mut err = None;
                if let TabKind::Files(f) = &mut self.tabs[k].kind {
                    commit_edit(f);
                    for d in f.docs.iter_mut().filter(|d| d.dirty() || (d.missing && !d.lines.is_empty())) {
                        match d.save() {
                            Ok(()) => saved += 1,
                            Err(e) => err = Some(e),
                        }
                    }
                }
                if let Some(e) = err {
                    self.toast(e, false);
                } else if saved > 0 {
                    self.toast(format!("Saved {saved} file{}", if saved == 1 { "" } else { "s" }), true);
                    for t in &mut self.tabs {
                        if let TabKind::Dirs(d) = &mut t.kind {
                            d.stale = true;
                        }
                    }
                } else {
                    self.toast("Nothing to save", true);
                }
            }
            Intent::Reload => match &self.tabs[k].kind {
                TabKind::Files(f) if f.dirty() => {
                    self.confirm = Some(Confirm { title: "Reload from disk?".into(), body: "Your changes that aren't saved will be lost.".into(), ok: "Reload".into(), then: Intent::ReloadNow });
                }
                _ => self.apply(Intent::ReloadNow),
            },
            Intent::ReloadNow => match &mut self.tabs[k].kind {
                TabKind::Files(f) => f.reload(),
                TabKind::Dirs(_) => self.scan(k, None),
                TabKind::New(_) => {}
            },
            Intent::Undo | Intent::Redo => {
                if let TabKind::Files(f) = &mut self.tabs[k].kind {
                    f.undo(matches!(intent, Intent::Redo));
                }
            }
            Intent::Next | Intent::Prev => {
                let dir = if matches!(intent, Intent::Next) { 1 } else { -1 };
                match &mut self.tabs[k].kind {
                    TabKind::Files(f) => f.go(dir),
                    TabKind::Dirs(d) => {
                        // The next row that isn't the same.
                        let rows = d.listing(hide_same);
                        let mut c = d.cursor as i64 + dir as i64;
                        while c >= 0 && (c as usize) < rows.len() {
                            if rows[c as usize].is_some_and(|n| n.state != dirs::State::Same) {
                                d.cursor = c as usize;
                                d.reveal = true;
                                break;
                            }
                            c += dir as i64;
                        }
                    }
                    TabKind::New(_) => {}
                }
            }
            Intent::CopyBlock { block, from, to } => {
                if let TabKind::Files(f) = &mut self.tabs[k].kind {
                    f.copy_block(block, from, to);
                }
            }
            Intent::CopyCurrent(rightward) => match &mut self.tabs[k].kind {
                TabKind::Files(f) => {
                    let n = f.n();
                    let (from, to) = match (n, rightward) {
                        (2, true) => (0, 1),
                        (2, false) => (1, 0),
                        (_, true) => (0, 1),
                        (_, false) => (2, 1),
                    };
                    if let Some(b) = f.cur {
                        f.copy_block(b, from, to);
                    }
                }
                TabKind::Dirs(d) => {
                    let n = d.n();
                    let (from, to) = match (n, rightward) {
                        (2, true) => (0, 1),
                        (2, false) => (1, 0),
                        (_, true) => (0, 1),
                        (_, false) => (2, 1),
                    };
                    let name = d.listing(hide_same).get(d.cursor).copied().flatten().map(|n| n.name.clone());
                    if let Some(name) = name {
                        self.apply(Intent::DirCopy { name, from, to });
                    }
                }
                TabKind::New(_) => {}
            },
            Intent::MergeAll => {
                if let TabKind::Files(f) = &mut self.tabs[k].kind {
                    let n = f.merge_all();
                    let left = f.conflicts();
                    self.toast(format!("Took {n} change{} into the middle; {left} conflict{} left", if n == 1 { "" } else { "s" }, if left == 1 { "" } else { "s" }), true);
                }
            }
            Intent::DirOpen => {
                let TabKind::Dirs(d) = &mut self.tabs[k].kind else { return };
                let Some(row) = d.listing(hide_same).get(d.cursor).copied() else { return };
                let Some(node) = row else {
                    self.apply(Intent::DirUp);
                    return;
                };
                if node.is_dir() {
                    d.rel.push(node.name.clone());
                    d.cursor = 0;
                    d.reveal = true;
                } else {
                    let name = node.name.clone();
                    let paths: Vec<PathBuf> = (0..d.n()).map(|s| d.path(s, Some(&name))).collect();
                    let kind = TabKind::Files(FileCmp::new(&paths, self.ignore_ws));
                    self.push_tab(kind);
                }
            }
            Intent::DirUp => {
                let TabKind::Dirs(d) = &mut self.tabs[k].kind else { return };
                if let Some(name) = d.rel.pop() {
                    d.select = Some(name);
                    d.reveal = true;
                }
            }
            Intent::DirGo(depth) => {
                let TabKind::Dirs(d) = &mut self.tabs[k].kind else { return };
                if depth < d.rel.len() {
                    d.select = Some(d.rel[depth].clone());
                    d.rel.truncate(depth);
                    d.reveal = true;
                }
            }
            Intent::DirCopy { name, from, to } => {
                let TabKind::Dirs(d) = &self.tabs[k].kind else { return };
                let (src, dst) = (d.path(from, Some(&name)), d.path(to, Some(&name)));
                if !src.exists() {
                    return;
                }
                if dst.exists() {
                    self.confirm = Some(Confirm {
                        title: format!("Replace {name}?"),
                        body: format!("{}\nwill be replaced with\n{}", dst.display(), src.display()),
                        ok: "Replace".into(),
                        then: Intent::DirCopyNow { name, from, to },
                    });
                } else {
                    self.apply(Intent::DirCopyNow { name, from, to });
                }
            }
            Intent::DirCopyNow { name, from, to } => {
                let TabKind::Dirs(d) = &self.tabs[k].kind else { return };
                let (src, dst) = (d.path(from, Some(&name)), d.path(to, Some(&name)));
                self.scan(k, Some(Box::new(move || dirs::copy(&src, &dst).map(|n| format!("Copied {name} ({n} file{})", if n == 1 { "" } else { "s" })).map_err(|e| format!("Copy failed: {e}")))));
            }
            Intent::DirDelete { name, side } => {
                let TabKind::Dirs(d) = &self.tabs[k].kind else { return };
                let p = d.path(side, Some(&name));
                self.confirm = Some(Confirm { title: format!("Delete {name}?"), body: format!("{}\nwill be deleted for good.", p.display()), ok: "Delete".into(), then: Intent::DirDeleteNow { name, side } });
            }
            Intent::DirDeleteNow { name, side } => {
                let TabKind::Dirs(d) = &self.tabs[k].kind else { return };
                let p = d.path(side, Some(&name));
                self.scan(k, Some(Box::new(move || dirs::remove(&p).map(|_| format!("Deleted {name}")).map_err(|e| format!("Delete failed: {e}")))));
            }
            Intent::ToggleWs => {
                self.ignore_ws = !self.ignore_ws;
                for t in &mut self.tabs {
                    if let TabKind::Files(f) = &mut t.kind {
                        f.set_ignore_ws(self.ignore_ws);
                    }
                }
            }
            Intent::ToggleSame => {
                self.hide_same = !self.hide_same;
                for t in &mut self.tabs {
                    if let TabKind::Dirs(d) = &mut t.kind {
                        d.cursor = 0;
                        d.reveal = true;
                    }
                }
            }
            Intent::Palette => {
                self.palette_open = !self.palette_open;
                self.palette_query.clear();
                self.palette_sel = 0;
            }
            Intent::Zoom(z) => {
                let f = if z == 0.0 { 1.0 } else { (self.ctx.zoom_factor() + z).clamp(0.6, 2.0) };
                self.ctx.set_zoom_factor(f);
            }
            Intent::Quit => {
                let n = self.tabs.iter().filter(|t| t.dirty()).count();
                if n > 0 {
                    self.confirm = Some(Confirm { title: "Quit without saving?".into(), body: format!("{n} comparison{} ha{} changes that aren't saved.", if n == 1 { "" } else { "s" }, if n == 1 { "s" } else { "ve" }), ok: "Quit".into(), then: Intent::QuitNow });
                } else {
                    self.apply(Intent::QuitNow);
                }
            }
            Intent::QuitNow => {
                self.quitting = true;
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn after_switch(&mut self) {
        let k = self.active;
        if matches!(&self.tabs[k].kind, TabKind::Dirs(d) if d.stale && !d.loading) {
            self.scan(k, None);
        }
    }

    /// Palette commands.
    pub fn commands(&self) -> Vec<(String, Intent)> {
        let mut v: Vec<(String, Intent)> = vec![
            ("New comparison (Ctrl+N)".into(), Intent::NewTab),
            ("Save (Ctrl+S)".into(), Intent::Save),
            ("Next change (Alt+Down)".into(), Intent::Next),
            ("Previous change (Alt+Up)".into(), Intent::Prev),
            ("Copy change / item to the right (Alt+Right)".into(), Intent::CopyCurrent(true)),
            ("Copy change / item to the left (Alt+Left)".into(), Intent::CopyCurrent(false)),
            ("Take all non-conflicting changes into the middle".into(), Intent::MergeAll),
            ("Undo (Ctrl+Z)".into(), Intent::Undo),
            ("Redo (Ctrl+Y)".into(), Intent::Redo),
            ("Reload / rescan (Ctrl+R)".into(), Intent::Reload),
            ("Up one folder (Backspace)".into(), Intent::DirUp),
            (if self.ignore_ws { "Compare whitespace again (Ctrl+I)" } else { "Ignore whitespace (Ctrl+I)" }.into(), Intent::ToggleWs),
            (if self.hide_same { "Show identical items (Ctrl+H)" } else { "Hide identical items (Ctrl+H)" }.into(), Intent::ToggleSame),
            ("Close tab (Ctrl+W)".into(), Intent::CloseTab(self.active)),
            ("Zoom in (Ctrl +)".into(), Intent::Zoom(0.1)),
            ("Zoom out (Ctrl -)".into(), Intent::Zoom(-0.1)),
            ("Reset zoom (Ctrl 0)".into(), Intent::Zoom(0.0)),
            ("Quit (Ctrl+Q)".into(), Intent::Quit),
        ];
        for (i, t) in self.tabs.iter().enumerate() {
            v.push((format!("Go to tab: {}", t.title()), Intent::SwitchTab(i)));
        }
        for r in &self.recent {
            v.push((format!("Compare again: {}", r.iter().map(|p| crate::views::home_short(p)).collect::<Vec<_>>().join("  ⟷  ")), Intent::Compare(r.clone())));
        }
        v
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some((path, frames)) = &mut self.shot else { return };
        *frames += 1;
        ctx.request_repaint();
        if *frames == 120 {
            let (tx, rx) = channel();
            let path = path.clone();
            ctx.request_screenshot(move |img| {
                let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                let r = image::save_buffer(&path, &bytes, img.size[0] as u32, img.size[1] as u32, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string());
                tx.send(r).ok();
            });
            self.shot_rx = Some(rx);
        }
        if let Some(r) = self.shot_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            if let Err(e) = r {
                eprintln!("oximerge: screenshot failed: {e}");
            }
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

/// Finish typing into a line before saving.
pub fn commit_edit(f: &mut FileCmp) {
    if let Some(e) = f.edit.take() {
        f.set_line(e.pane, e.line, e.text);
    }
}

/// Home-relative (tilde) and relative paths as absolute ones.
pub fn expand(p: &str) -> PathBuf {
    let p = p.trim();
    match p.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => PathBuf::from(format!("{}{rest}", crate::home().display())),
        _ => std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p)),
    }
}

/// Two small folders to show when a check takes a picture without paths.
fn demo_files() -> PathBuf {
    let d = std::env::temp_dir().join("oximerge-demo");
    let left = "use std::fs;\n\n/// Joins two lists of lines.\nfn merge(a: &[String], b: &[String]) -> Vec<String> {\n    let mut out = Vec::new();\n    for line in a {\n        out.push(line.clone());\n    }\n    for line in b {\n        out.push(line.clone());\n    }\n    out\n}\n\nfn main() {\n    let a = read(\"left.txt\");\n    let b = read(\"right.txt\");\n    println!(\"{} lines\", merge(&a, &b).len());\n}\n\nfn read(path: &str) -> Vec<String> {\n    fs::read_to_string(path).unwrap().lines().map(String::from).collect()\n}\n";
    let right = "use std::fs;\nuse std::io;\n\n/// Joins two lists of lines, skipping repeats.\nfn merge(a: &[String], b: &[String]) -> Vec<String> {\n    let mut out = Vec::new();\n    for line in a.iter().chain(b) {\n        if !out.contains(line) {\n            out.push(line.clone());\n        }\n    }\n    out\n}\n\nfn main() -> io::Result<()> {\n    let a = read(\"left.txt\")?;\n    let b = read(\"right.txt\")?;\n    println!(\"{} lines\", merge(&a, &b).len());\n    Ok(())\n}\n\nfn read(path: &str) -> io::Result<Vec<String>> {\n    Ok(fs::read_to_string(path)?.lines().map(String::from).collect())\n}\n";
    for (p, body) in [("left/merge.rs", left), ("right/merge.rs", right), ("left/README.md", "# Demo\n"), ("right/README.md", "# Demo\n"), ("left/notes/todo.txt", "one\ntwo\n"), ("right/notes/todo.txt", "one\nthree\n"), ("right/new.txt", "new\n")] {
        let f = d.join(p);
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::write(f, body);
    }
    d
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(m) = self.rx.try_recv() {
            self.handle(m);
        }
        if self.last_poll.elapsed() >= Duration::from_secs(2) {
            self.last_poll = Instant::now();
            if self.watcher.poll() {
                self.pal = self.watcher.palette;
                self.pal.apply(ctx);
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.tabs.iter().any(Tab::dirty) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.apply(Intent::Quit);
        }
        if self.tabs.iter().any(|t| matches!(&t.kind, TabKind::Dirs(d) if d.loading)) {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        ctx.request_repaint_after(Duration::from_secs(2));
        self.screenshot(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let intents = crate::views::draw(self, ui);
        for it in intents {
            self.apply(it);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_merge_undo_and_save() {
        let t = std::env::temp_dir().join(format!("oximerge-app-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        let w = |n: &str, s: &str| {
            std::fs::write(t.join(n), s).unwrap();
            t.join(n)
        };
        let (l, b, r) = (w("l", "a\nL\nc\nd\n"), w("b", "a\nb\nc\nd\n"), w("r", "a\nb\nc\nD\n"));
        let mut f = FileCmp::new(&[l.clone(), b.clone(), r], false);
        assert_eq!((f.changes(), f.conflicts(), f.cur), (2, 0, Some(1)));
        assert_eq!(f.merge_all(), 2);
        assert_eq!(f.docs[1].lines, ["a", "L", "c", "D"]);
        f.merge_all();
        assert_eq!(f.docs[1].lines, ["a", "L", "c", "D"], "merging twice changes nothing");
        f.undo(false);
        assert_eq!(f.docs[1].lines, ["a", "b", "c", "d"]);
        f.undo(true);
        f.docs[1].save().unwrap();
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "a\nL\nc\nD\n");

        let mut f = FileCmp::new(&[l, t.join("missing")], false);
        assert!(f.docs[1].missing);
        f.copy_block(0, 0, 1);
        assert_eq!(f.changes(), 0);
        f.insert_line(1, 0, "x".into());
        f.splice(1, 0..1, vec![]);
        assert!(f.dirty());
        std::fs::remove_dir_all(t).unwrap();
    }
}
