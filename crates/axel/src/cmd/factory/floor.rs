//! `axel factory open`: the floor (RFD 0011, "The floor"). Inside Rex, a
//! window of three panes: the floor on the left, and on the right the
//! conversation above the composer, both following the thread picked on the
//! floor. Outside Rex, the floor alone.
//!
//! The panes share one small file, the focus: the floor writes the picked
//! thread's id there, and the two panes on the right switch when it changes.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use anyhow::{Context, Result};
use axel_i18n::t;
use axel_tui::floor::{Floor, producers};

use crate::cmd::{Ctx, ui};

/// Columns kept for the conversation and composer (about 350 px at a usual
/// font size, as the owner asked).
const CONVERSATION_COLUMNS: u16 = 48;

/// The share of the right column the conversation keeps over the composer.
const CONVERSATION_RATIO: f64 = 0.78;

/// Bytes read from a focus file: a thread id is 26 characters.
const FOCUS_BYTES_MAX: u64 = 256;

/// Which of the floor's right-hand panes this process is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum FollowPane {
    Messages,
    Composer,
}

/// The focus file of the floor of `root`, under Axel's home.
fn focus_file(root: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    root.hash(&mut hasher);
    let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    crate::paths::home().join("floor").join(format!("{name}-{:016x}", hasher.finish())).join("focus")
}

/// The thread the focus names, if any. A missing, unreadable or malformed
/// file names none: the panes then ask for a pick.
pub fn read_focus(file: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    let file = std::fs::File::open(file).ok()?;
    // One byte past the bound tells a long file from one exactly at it.
    file.take(FOCUS_BYTES_MAX + 1).read_to_string(&mut text).ok()?;
    let id = text.trim();
    is_thread_id(id).then(|| id.to_string())
}

/// Point the panes at `thread`: written whole, then renamed, so a reader
/// never sees half an id.
fn write_focus(file: &Path, thread: &str) -> Result<()> {
    assert!(is_thread_id(thread), "a thread id is plain text within the bound");
    let directory = file.parent().context("a focus file has a directory")?;
    std::fs::create_dir_all(directory)?;
    let staged = directory.join("focus.new");
    std::fs::write(&staged, thread)?;
    std::fs::rename(&staged, file)?;
    Ok(())
}

fn is_thread_id(thread: &str) -> bool {
    !thread.is_empty() && thread.len() as u64 <= FOCUS_BYTES_MAX && thread.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn open(path: &Path) -> Result<()> {
    let root = path.canonicalize().with_context(|| t!("no factory directory at {path}", path = path.display()).to_string())?;
    let focus = focus_file(&root);
    let ctx = Ctx::open()?;
    let Some(rex) = ctx.rex.as_ref() else {
        drop(ctx);
        return run_floor(&root, &focus);
    };
    let exe = std::env::current_exe().context(t!("finding the axel binary"))?;
    let exe = exe.display().to_string();
    let root_text = root.display().to_string();
    let focus_text = focus.display().to_string();
    let floor_cmd = vec![exe.clone(), "factory".into(), "floor".into(), root_text, "--focus".into(), focus_text.clone()];
    let follow = |pane: &str| vec![exe.clone(), "factory".into(), "follow".into(), pane.into(), "--focus".into(), focus_text.clone()];
    let env = ui::passthrough_env();
    let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let window = rex.new_window(&t!("floor · {name}", name = name), &floor_cmd, Some(&root), &env, true)?;
    let floor_block = window.block_ids.first().context(t!("Rex opened no pane for the floor"))?.clone();
    let columns = rex.terminal_size(&floor_block).map(|s| s.columns).unwrap_or(160);
    let keep = 1.0 - f64::from(CONVERSATION_COLUMNS) / f64::from(columns.max(CONVERSATION_COLUMNS * 2));
    let messages = rex.split_right(&floor_block, t!("conversation"), &follow("messages"), keep, Some(&root), &env, false)?;
    rex.split_below(&messages, t!("composer"), &follow("composer"), CONVERSATION_RATIO, Some(&root), &env, false)?;
    // Rex opens the window behind the current one even when asked to focus
    // it; bring it forward once its panes are in place.
    rex.focus_window(&window.window_id)?;
    Ok(())
}

/// The floor pane: start the producers, then draw until the owner quits.
pub fn run_floor(root: &Path, focus: &Path) -> Result<()> {
    let (sender, events) = mpsc::channel();
    let open: producers::OpenStore = Box::new(|| {
        let ctx = Ctx::open()?;
        let owner = ctx.owner()?.public().to_string();
        Ok((ctx.store, owner))
    });
    producers::watch_store(open, sender.clone());
    producers::watch_factory(root.to_path_buf(), sender);
    let floor = Floor::new(root.to_path_buf(), read_focus(focus));
    let on_focus = |thread: &str| {
        if let Err(error) = write_focus(focus, thread) {
            // The floor keeps running; the panes keep their thread.
            eprintln!("axel: {error:#}");
        }
    };
    axel_tui::floor::run(events, floor, &on_focus)
}

/// One of the right-hand panes.
pub fn follow(pane: FollowPane, focus: &Path) -> Result<()> {
    let current = || read_focus(focus);
    match pane {
        FollowPane::Messages => ui::run_floor_stream(&current),
        FollowPane::Composer => ui::run_floor_compose(&current),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_focus_round_trips_and_refuses_junk() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("floor/focus");
        assert_eq!(read_focus(&file), None, "no file names no thread");
        write_focus(&file, "01JF3KABCDEF").unwrap();
        assert_eq!(read_focus(&file).as_deref(), Some("01JF3KABCDEF"));
        std::fs::write(&file, "../../etc/passwd").unwrap();
        assert_eq!(read_focus(&file), None, "a path is not a thread id");
        std::fs::write(&file, "x".repeat(FOCUS_BYTES_MAX as usize + 10)).unwrap();
        assert_eq!(read_focus(&file), None, "a file past the bound names no thread");
        std::fs::write(&file, "x".repeat(FOCUS_BYTES_MAX as usize)).unwrap();
        assert!(read_focus(&file).is_some(), "a file at the bound is read");
    }

    #[test]
    fn each_factory_has_its_own_focus_file() {
        let a = focus_file(Path::new("/f/scarce"));
        let b = focus_file(Path::new("/g/scarce"));
        assert_ne!(a, b);
        assert!(a.to_string_lossy().contains("scarce-"));
    }
}
