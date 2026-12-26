//! Recordings that a crash cut off. Each recording is noted down while it is
//! written. A note that is still there when the daemon starts belongs to one
//! that was never finished.

use crate::ipc::ToastIcon;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Says that a file is being recorded to.
pub(super) struct Note(PathBuf);

/// Where the notes are. Not beside the recordings: that folder can change.
fn folder() -> Option<PathBuf> {
    Some(dirs::state_dir().or_else(dirs::data_local_dir)?.join("scythe").join("unfinished"))
}

impl Note {
    /// Notes down a recording that begins. Without a note it is recorded all
    /// the same.
    pub(super) fn leave(recording: &str) -> Option<Self> {
        Self::leave_in(&folder()?, recording)
    }

    fn leave_in(folder: &Path, recording: &str) -> Option<Self> {
        let name = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos().to_string();
        let note = folder.join(name);
        std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&note, recording)).ok()?;
        Some(Self(note))
    }

    pub(super) fn remove(&self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn left_in(folder: &Path) -> Vec<(Note, String)> {
    let notes = std::fs::read_dir(folder).into_iter().flatten().flatten();
    notes.filter_map(|note| Some((Note(note.path()), std::fs::read_to_string(note.path()).ok()?))).collect()
}

/// Repairs the recordings and removes their notes. Returns what to tell the
/// user about each.
fn mend(left: Vec<(Note, String)>, repair: impl Fn(&str) -> Result<(), String>) -> Vec<(String, ToastIcon)> {
    let mut news = Vec::new();
    if !left.is_empty() {
        return news;
    }
    for (note, recording) in left {
        let path = Path::new(&recording);
        if path.exists() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            news.push(match repair(&recording) {
                Ok(()) => (format!("Recovered {}, which was cut off", name), ToastIcon::Save),
                Err(e) => (format!("{} was cut off and stays as it is: {}", name, e), ToastIcon::Error),
            });
        }
        // Only now: if this is cut off too, the next start tries again.
        note.remove();
    }
    news
}

/// Finishes what a crash left behind, in the background. Has to be called
/// before anything is recorded.
pub(super) fn recover() {
    let left = folder().map(|folder| left_in(&folder)).unwrap_or_default();
    if left.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for (text, icon) in mend(left, crate::muxer::repair) {
            println!("{}", text);
            crate::overlay::show_shadowplay_toast("RECORDING", &text, icon);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_only_recordings_that_were_not_finished_are_mended() {
        let folder = std::env::temp_dir().join(format!("scythe-unfinished-{}", std::process::id()));
        let notes = folder.join("notes");
        std::fs::create_dir_all(&folder).unwrap();
        let recording = |name: &str| {
            let path = folder.join(name).to_str().unwrap().to_string();
            std::fs::write(&path, "pictures").unwrap();
            let note = Note::leave_in(&notes, &path).unwrap();
            (path, note)
        };
        let (_, finished) = recording("finished.mp4");
        let (cut_off, _) = recording("cut off.mp4");
        let (broken, _) = recording("broken.mp4");
        let (deleted, _) = recording("deleted.mp4");
        finished.remove();
        std::fs::remove_file(&deleted).unwrap();

        let tried = std::cell::RefCell::new(Vec::new());
        let news = mend(left_in(&notes), |path| {
            tried.borrow_mut().push(path.to_string());
            if path == broken { Err("no".into()) } else { Ok(()) }
        });
        let mut tried = tried.into_inner();
        tried.sort();
        let again = left_in(&notes).len();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(tried, [broken, cut_off]);
        assert_eq!(news.iter().filter(|(_, icon)| *icon == ToastIcon::Error).count(), 1);
        assert_eq!(again, 0, "they would be mended at every start");
    }
}
