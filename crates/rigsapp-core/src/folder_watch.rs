//! Waits for changes in a folder (a file saved, created, renamed or deleted) without polling:
//! the thread sleeps in the system until something changes.

use std::io;
use std::path::Path;
use std::time::Duration;

#[cfg(windows)]
mod win32;

pub struct FolderWatch {
    #[cfg(windows)]
    inner: win32::ChangeNotification,
}

impl FolderWatch {
    /// Watches the files directly in `folder` (not its subfolders).
    pub fn new(folder: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        {
            Ok(Self {
                inner: win32::ChangeNotification::new(folder)?,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = folder;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "folder watching needs Windows",
            ))
        }
    }

    /// Blocks until something changes in the folder, then until it has stayed quiet for
    /// `quiet`: editors often save a file in several steps (write, rename, touch).
    pub fn wait_settled(&mut self, quiet: Duration) -> io::Result<()> {
        #[cfg(windows)]
        {
            self.inner.wait(None)?;
            while self.inner.wait(Some(quiet))? {}
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = quiet;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "folder watching needs Windows",
            ))
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn wakes_up_when_a_file_is_saved() {
        let folder = std::env::temp_dir().join(format!("rigsapp-folder-watch-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut watch = FolderWatch::new(&folder).unwrap();
        let file = folder.join("preset.toml");
        let writer = std::thread::spawn({
            let file = file.clone();
            move || {
                std::thread::sleep(Duration::from_millis(50));
                std::fs::write(&file, "description = \"x\"\n").unwrap();
            }
        });
        watch.wait_settled(Duration::from_millis(100)).unwrap();
        writer.join().unwrap();
        assert!(file.exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
