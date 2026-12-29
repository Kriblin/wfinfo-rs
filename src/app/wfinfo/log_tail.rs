//! Follows the game log across the game starting, restarting and replacing the file.

use std::{
    fs::{self, File, Metadata},
    io::{self, BufRead, BufReader, Seek, SeekFrom},
    path::PathBuf,
};

use log::{debug, info};

/// Whether the log is being read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TailState {
    Watching,
    /// The file is not there (yet), e.g. the game has not been started.
    Missing,
    /// The file is there but cannot be read.
    Unreadable(String),
}

/// The open log and how far it has been read.
#[derive(Debug)]
struct Attached {
    /// Kept open, so the file's identity cannot be given to a new file while we compare it.
    file: File,
    id: Option<FileId>,
    position: u64,
}

/// Reads the lines added to a log file, one [`LogTail::poll`] at a time.
///
/// Nothing here ends the reading for good: a missing or unreadable file is tried again on the
/// next poll. A file that appears is read from its end, so an old session is not read as new
/// reward screens. A file that is replaced or emptied while it is read is a new session of the
/// game and is read from its start.
#[derive(Debug)]
pub(super) struct LogTail {
    path: PathBuf,
    attached: Option<Attached>,
    state: TailState,
}

impl LogTail {
    /// Opens nothing yet: the first [`Self::poll`] does.
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            attached: None,
            state: TailState::Missing,
        }
    }

    pub(super) fn state(&self) -> &TailState {
        &self.state
    }

    /// Returns the complete lines added since the last call.
    pub(super) fn poll(&mut self) -> Vec<String> {
        match self.read() {
            Ok(lines) => {
                self.state = TailState::Watching;
                lines
            }
            Err(err) => {
                self.attached = None;
                self.state = if err.kind() == io::ErrorKind::NotFound {
                    TailState::Missing
                } else {
                    TailState::Unreadable(err.to_string())
                };
                Vec::new()
            }
        }
    }

    fn read(&mut self) -> io::Result<Vec<String>> {
        let metadata = fs::metadata(&self.path)?;
        // On most file systems a directory opens and seeks like an empty file, so it would look
        // like a log that is being watched.
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a file", self.path.display()),
            ));
        }
        let id = file_id(&metadata);

        let Some(attached) = &mut self.attached else {
            let mut file = File::open(&self.path)?;
            let position = file.seek(SeekFrom::End(0))?;
            debug!("Reading {} from position {position}", self.path.display());
            self.attached = Some(Attached { file, id, position });
            return Ok(Vec::new());
        };

        if attached.id != id {
            info!("{} was replaced, reading the new file", self.path.display());
            attached.file = File::open(&self.path)?;
            attached.id = id;
            attached.position = 0;
        } else if metadata.len() < attached.position {
            info!(
                "{} was truncated, reading from the start",
                self.path.display()
            );
            attached.position = 0;
        } else if metadata.len() == attached.position {
            return Ok(Vec::new());
        }

        let (lines, position) = read_complete_lines(&mut attached.file, attached.position)?;
        attached.position = position;
        Ok(lines)
    }
}

/// What tells one file from another at the same path.
#[cfg(unix)]
type FileId = (u64, u64);
#[cfg(not(unix))]
type FileId = ();

#[cfg(unix)]
fn file_id(metadata: &Metadata) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.dev(), metadata.ino()))
}

/// Without an identity only a file that got shorter is known to be new.
#[cfg(not(unix))]
fn file_id(_metadata: &Metadata) -> Option<FileId> {
    None
}

/// Reads the complete lines after `position`.
///
/// Returns the lines and the position after the last complete line. A partial last line is
/// left for the next call, so a line written in two parts is not read as two broken halves.
fn read_complete_lines(file: &mut File, position: u64) -> io::Result<(Vec<String>, u64)> {
    file.seek(SeekFrom::Start(position))?;

    let mut reader = BufReader::new(file);
    let mut lines = Vec::new();
    let mut consumed = position;
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        let read = reader.read_until(b'\n', &mut buffer)?;
        if read == 0 || buffer.last() != Some(&b'\n') {
            break;
        }
        consumed += read as u64;
        let line = String::from_utf8_lossy(&buffer);
        lines.push(line.trim_end_matches(['\n', '\r']).to_string());
    }
    Ok((lines, consumed))
}

#[cfg(test)]
mod tests {
    use std::{
        fs::OpenOptions,
        io::Write,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;
    use std::path::Path;

    fn temp_log() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "wfinfo-rs-log-tail-test-{}-{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir.join("EE.log")
    }

    fn append(path: &Path, text: &str) {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn attaches_at_the_end_of_an_existing_log() {
        let path = temp_log();
        append(&path, "old session\n");
        let mut tail = LogTail::new(path.clone());

        assert!(tail.poll().is_empty());
        assert_eq!(tail.state(), &TailState::Watching);

        append(&path, "new line\n");
        assert_eq!(tail.poll(), ["new line"]);
    }

    #[test]
    fn waits_for_a_missing_log_then_reads_what_is_appended() {
        let path = temp_log();
        let mut tail = LogTail::new(path.clone());

        assert!(tail.poll().is_empty());
        assert_eq!(tail.state(), &TailState::Missing);

        append(&path, "written before we saw the file\n");
        assert!(tail.poll().is_empty());
        assert_eq!(tail.state(), &TailState::Watching);

        append(&path, "reward screen\n");
        assert_eq!(tail.poll(), ["reward screen"]);
    }

    #[test]
    fn reads_only_complete_lines() {
        let path = temp_log();
        append(&path, "");
        let mut tail = LogTail::new(path.clone());
        tail.poll();

        append(&path, "first\r\nsecond\nthi");
        assert_eq!(tail.poll(), ["first", "second"]);

        // The partial line is completed by a later write.
        append(&path, "rd\nfourth\n");
        assert_eq!(tail.poll(), ["third", "fourth"]);
        assert!(tail.poll().is_empty());
    }

    #[test]
    fn truncated_log_is_read_from_start() {
        let path = temp_log();
        append(&path, "old line one\nold line two\n");
        let mut tail = LogTail::new(path.clone());
        tail.poll();

        fs::write(&path, "new\n").unwrap();
        assert_eq!(tail.poll(), ["new"]);
        assert_eq!(tail.state(), &TailState::Watching);
    }

    #[cfg(unix)]
    #[test]
    fn replaced_log_is_read_from_the_start() {
        let path = temp_log();
        append(&path, "old\n");
        let mut tail = LogTail::new(path.clone());
        tail.poll();

        // Longer than the old file, so only the identity tells that it is new.
        let replacement = path.with_extension("new");
        fs::write(&replacement, "new session line one\nline two\n").unwrap();
        fs::rename(&replacement, &path).unwrap();

        assert_eq!(tail.poll(), ["new session line one", "line two"]);
        append(&path, "line three\n");
        assert_eq!(tail.poll(), ["line three"]);
    }

    #[test]
    fn log_removed_and_created_again_is_followed() {
        let path = temp_log();
        append(&path, "old\n");
        let mut tail = LogTail::new(path.clone());
        tail.poll();

        fs::remove_file(&path).unwrap();
        assert!(tail.poll().is_empty());
        assert_eq!(tail.state(), &TailState::Missing);

        append(&path, "start of the new session\n");
        assert!(tail.poll().is_empty());
        assert_eq!(tail.state(), &TailState::Watching);

        append(&path, "reward screen\n");
        assert_eq!(tail.poll(), ["reward screen"]);
    }

    #[test]
    fn unreadable_path_recovers() {
        let path = temp_log();
        // A directory at the path can be found but not read as a file.
        fs::create_dir(&path).unwrap();
        let mut tail = LogTail::new(path.clone());

        assert!(tail.poll().is_empty());
        assert!(tail.poll().is_empty());
        assert!(matches!(tail.state(), TailState::Unreadable(_)));

        fs::remove_dir(&path).unwrap();
        append(&path, "old\n");
        assert!(tail.poll().is_empty());
        assert_eq!(tail.state(), &TailState::Watching);

        append(&path, "new\n");
        assert_eq!(tail.poll(), ["new"]);
    }
}
