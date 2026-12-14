//! The local copy of the comment feed of one repo:
//! `<config-dir>/state/feed/<owner>.<repo>.json` (spec/events#the-local-copy-of-the-feed).
//!
//! `status` reads the whole feed of each repo. With this copy it asks GitHub only for the
//! comments that changed since its last read (`feed::whole_feed`). The copy holds RAW comments:
//! who wrote what and when, as GitHub gave it. It holds no verdict and no editor of a comment.
//! Every reader judges the comments again against the trust state that it reads from GitHub at
//! that call.
//!
//! The file is input that this program does not trust. The state dir of an agent can be written
//! by the model of that agent, so a changed file is possible. [`load`] checks the size, the
//! format version, the repo and every field of every comment. One fault makes the whole file
//! unusable: the caller reads the feed in full and writes a new copy. A file is never used in
//! part. What a changed file that passes the checks can do: show the LOCAL reader of `status`
//! comments that do not exist, or hide comments that exist. It cannot change what GitHub has,
//! and no command that decides reads this file (`tests/feed_copy_readers.rs`).
//!
//! [`save`] writes atomically (temp file, rename) with mode 0600, under the lock
//! `<file>.lock`. Two commands at once both write a whole copy; the copy of the later full read
//! stays, and of two copies of the same full read the one that was read later.

use crate::clock::parse_ts;
use crate::comments::Comment;
use crate::fsutil::{Mode, lock_exclusive, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The format of the file. A file of another version is not read.
pub const VERSION: u32 = 1;

/// The largest file that is read or written (512 MiB). A feed that needs more gets no copy:
/// every read is a full read then.
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;

/// The longest body of one comment in the file. GitHub stops a comment at 65536 characters.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// How far a time of the file may be ahead of the clock of this host (clock skew).
const MAX_AHEAD_SECS: i64 = 300;

/// The comments of one repo as a read of this host found them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedCopy {
    /// `owner/repo`, as the caller names it.
    pub repo: String,
    /// When the last read of the whole feed started (the clock of this host). A comment that
    /// was deleted after this time can still be in the copy.
    pub full_at: i64,
    /// When the last read started.
    pub read_at: i64,
    /// The `since` and the ETag of the last read of the changes, for a conditional read.
    pub tag: Option<(i64, String)>,
    /// Each comment one time, without its editors (`edits` is `None`).
    pub comments: Vec<Comment>,
}

/// What [`load`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Load {
    /// No file: the first read on this host.
    Missing,
    /// A file that cannot be used, and why. Nothing of it is used.
    Unusable(String),
    Usable(FeedCopy),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    version: u32,
    repo: String,
    full_at: i64,
    read_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    since: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    comments: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: u64,
    issue: u64,
    author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    author_id: Option<u64>,
    created: String,
    updated: String,
    body: String,
    url: String,
    node_id: String,
}

/// The start of a file, for [`save`]: which read wrote it.
#[derive(Deserialize)]
struct Head {
    version: u32,
    repo: String,
    full_at: i64,
    read_at: i64,
}

/// The file of the copy of `repo` under `state_dir` (`<config-dir>/state`). `None` for a name
/// that is not `owner/repo` in the characters of GitHub: such a repo gets no copy. The name is
/// in lower case, as GitHub compares repo names.
pub fn path_of(state_dir: &Path, repo: &str) -> Option<PathBuf> {
    let (owner, name) = repo.split_once('/')?;
    let plain = |s: &str, more: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || more.as_bytes().contains(&b))
    };
    // an owner has no dot, so the first dot of the file name ends the owner
    if !plain(owner, "-") || !plain(name, "-_.") {
        return None;
    }
    Some(state_dir.join("feed").join(format!(
        "{}.{}.json",
        owner.to_ascii_lowercase(),
        name.to_ascii_lowercase()
    )))
}

/// The bytes of `path`, at most [`MAX_BYTES`]. `Ok(None)`: no file. Only a regular file is
/// opened: a link is not followed, and a pipe at the path cannot make the read wait.
fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Err("it is not a regular file".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("it cannot be read: {e}")),
    }
    let file = std::fs::File::open(path).map_err(|e| format!("it cannot be opened: {e}"))?;
    let meta = file.metadata().map_err(|e| format!("no metadata: {e}"))?;
    if !meta.is_file() {
        return Err("it is not a regular file".into());
    }
    if meta.len() > MAX_BYTES {
        return Err(format!("it has more than {MAX_BYTES} bytes"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("it cannot be read: {e}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("it has more than {MAX_BYTES} bytes"));
    }
    Ok(Some(bytes))
}

/// A reason for the `feed:` line of `status`. It can hold text of the file (serde names an
/// unknown field) or of the system: every character that is not visible ASCII becomes `?`, and
/// the text is cut at 200 characters, so a file cannot write to the terminal of the reader.
pub fn plain_reason(why: &str) -> String {
    why.chars()
        .take(200)
        .map(|c| if (' '..='~').contains(&c) { c } else { '?' })
        .collect()
}

/// Text of the file that goes into a header or a line of output: short, and visible ASCII only.
fn plain_text(s: &str, max: usize) -> bool {
    s.len() <= max && s.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// The comment of one entry, or what is wrong with it.
fn comment_of(e: Entry, repo: &str, now: i64) -> Result<Comment, String> {
    let bad = |what: &str| format!("comment {}: {what}", e.id);
    if e.id == 0 || e.issue == 0 {
        return Err(bad("no id or no issue"));
    }
    if e.author.is_empty() || !plain_text(&e.author, 100) || e.author.contains(' ') {
        return Err(bad("bad author"));
    }
    let created_epoch = parse_ts(&e.created).ok_or_else(|| bad("bad created time"))?;
    let updated_epoch = parse_ts(&e.updated).ok_or_else(|| bad("bad updated time"))?;
    if updated_epoch > now + MAX_AHEAD_SECS || created_epoch > now + MAX_AHEAD_SECS {
        return Err(bad("a time after now"));
    }
    if e.body.len() > MAX_BODY_BYTES {
        return Err(bad("body too long"));
    }
    if !plain_text(&e.url, 2048) || !plain_text(&e.node_id, 256) {
        return Err(bad("bad url or node id"));
    }
    Ok(Comment {
        id: e.id,
        repo: repo.to_string(),
        issue: e.issue,
        author: e.author,
        author_id: e.author_id,
        created: e.created,
        updated: e.updated,
        created_epoch,
        updated_epoch,
        body: e.body,
        url: e.url,
        node_id: e.node_id,
        edits: None,
    })
}

/// The copy in `bytes`, or why it cannot be used.
fn parse(bytes: &[u8], repo: &str, now: i64) -> Result<FeedCopy, String> {
    // the version first: a file of another version can have any other shape
    let head: Head = serde_json::from_slice(bytes).map_err(|e| format!("not valid: {e}"))?;
    if head.version != VERSION {
        return Err(format!(
            "format version {}, this crewboard reads version {VERSION}",
            head.version
        ));
    }
    if !head.repo.eq_ignore_ascii_case(repo) {
        return Err("it is the copy of another repo".into());
    }
    let f: FileData = serde_json::from_slice(bytes).map_err(|e| format!("not valid: {e}"))?;
    if f.full_at <= 0 || f.full_at > f.read_at || f.read_at > now + MAX_AHEAD_SECS {
        return Err("bad read times".into());
    }
    let tag = match (f.since, f.etag) {
        (Some(since), Some(etag)) if since >= 0 && plain_text(&etag, 256) => Some((since, etag)),
        (None, None) => None,
        _ => return Err("bad tag".into()),
    };
    let mut ids = BTreeSet::new();
    let mut comments = Vec::with_capacity(f.comments.len());
    for e in f.comments {
        if !ids.insert(e.id) {
            return Err(format!("comment {} is there two times", e.id));
        }
        comments.push(comment_of(e, repo, now)?);
    }
    Ok(FeedCopy {
        repo: repo.to_string(),
        full_at: f.full_at,
        read_at: f.read_at,
        tag,
        comments,
    })
}

/// Read the copy of `repo` from `path`. Every fault makes the whole file [`Load::Unusable`].
pub fn load(path: &Path, repo: &str, now: i64) -> Load {
    match read_bounded(path) {
        Ok(None) => Load::Missing,
        Err(why) => Load::Unusable(plain_reason(&why)),
        Ok(Some(bytes)) => match parse(&bytes, repo, now) {
            Ok(copy) => Load::Usable(copy),
            Err(why) => Load::Unusable(plain_reason(&why)),
        },
    }
}

/// Write `copy` to `path`. `Ok(false)`: the file has the copy of a later read (another command
/// wrote it meanwhile), and it stays. A file whose read time is after `now` (more than the
/// clock difference that [`load`] allows) is no later read: [`load`] refuses it, so it is
/// written over. `now` is the start of the read of the caller: a command that ended more than
/// that difference after it can lose its newer copy to this one, which is a whole copy too.
/// An error leaves the file as it was, and its text is plain ([`plain_reason`]).
pub fn save(path: &Path, copy: &FeedCopy, now: i64) -> Result<bool, String> {
    save_checked(path, copy, now).map_err(|why| plain_reason(&why))
}

fn save_checked(path: &Path, copy: &FeedCopy, now: i64) -> Result<bool, String> {
    let data = FileData {
        version: VERSION,
        repo: copy.repo.clone(),
        full_at: copy.full_at,
        read_at: copy.read_at,
        since: copy.tag.as_ref().map(|(s, _)| *s),
        etag: copy.tag.as_ref().map(|(_, t)| t.clone()),
        comments: copy
            .comments
            .iter()
            .map(|c| Entry {
                id: c.id,
                issue: c.issue,
                author: c.author.clone(),
                author_id: c.author_id,
                created: c.created.clone(),
                updated: c.updated.clone(),
                body: c.body.clone(),
                url: c.url.clone(),
                node_id: c.node_id.clone(),
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&data).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("the copy would have more than {MAX_BYTES} bytes"));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut lock_name = path.as_os_str().to_os_string();
    lock_name.push(".lock");
    let _lock = lock_exclusive(Path::new(&lock_name)).map_err(|e| format!("lock: {e}"))?;
    let on_disk = read_bounded(path)
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice::<Head>(&b).ok())
        .filter(|h| h.version == VERSION && h.repo.eq_ignore_ascii_case(&copy.repo))
        .filter(|h| h.full_at <= h.read_at && h.read_at <= now + MAX_AHEAD_SECS);
    if on_disk.is_some_and(|h| (h.full_at, h.read_at) > (copy.full_at, copy.read_at)) {
        return Ok(false);
    }
    write_atomic(path, &bytes, Mode::Exact(0o600))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::format_ts;
    use serde_json::{Value, json};

    const NOW: i64 = 1_800_000_000;

    fn comment(id: u64, updated: i64) -> Comment {
        Comment {
            id,
            repo: "Example-Org/App".into(),
            issue: 4,
            author: "dev-login".into(),
            author_id: Some(11),
            created: format_ts(updated - 5),
            updated: format_ts(updated),
            created_epoch: updated - 5,
            updated_epoch: updated,
            body: "text\nwith \"quotes\" and \u{1F600}".into(),
            url: format!("https://github.com/example-org/app/issues/4#issuecomment-{id}"),
            node_id: format!("IC_{id}"),
            edits: None,
        }
    }

    fn copy() -> FeedCopy {
        FeedCopy {
            repo: "Example-Org/App".into(),
            full_at: NOW - 3600,
            read_at: NOW - 60,
            tag: Some((NOW - 5000, "W/\"abc\"".into())),
            comments: vec![comment(1, NOW - 4000), comment(2, NOW - 3000)],
        }
    }

    /// The saved copy as JSON, changed by `change`, written back: what [`load`] says to it.
    fn load_changed(change: impl FnOnce(&mut Value)) -> Load {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.json");
        assert_eq!(save(&p, &copy(), NOW), Ok(true));
        let mut v: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        change(&mut v);
        std::fs::write(&p, v.to_string()).unwrap();
        load(&p, "example-org/app", NOW)
    }

    #[test]
    fn a_saved_copy_loads_with_every_field_and_the_file_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let p = path_of(dir.path(), "Example-Org/App").unwrap();
        assert!(p.ends_with("feed/example-org.app.json"), "{}", p.display());
        assert_eq!(load(&p, "Example-Org/App", NOW), Load::Missing);
        assert_eq!(save(&p, &copy(), NOW), Ok(true));
        assert_eq!(load(&p, "Example-Org/App", NOW), Load::Usable(copy()));
        // the repo of the caller in another case is the same repo; the comments name it as the
        // caller does
        let Load::Usable(c) = load(&p, "example-org/app", NOW) else {
            panic!("not usable")
        };
        assert!(c.comments.iter().all(|c| c.repo == "example-org/app"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // control for the next test: the unchanged file is usable
        assert!(matches!(load_changed(|_| {}), Load::Usable(_)));
    }

    #[test]
    fn one_bad_field_makes_the_whole_file_unusable() {
        type Change = Box<dyn FnOnce(&mut Value)>;
        let cases: Vec<(&str, Change)> = vec![
            ("format version 2", Box::new(|v| v["version"] = json!(2))),
            ("another repo", Box::new(|v| v["repo"] = json!("other/app"))),
            ("not valid", Box::new(|v| v["extra"] = json!(1))),
            (
                "not valid",
                Box::new(|v| v["comments"][0]["verdict"] = json!("ok")),
            ),
            ("not valid", Box::new(|v| v["comments"] = json!("none"))),
            ("bad read times", Box::new(|v| v["full_at"] = json!(0))),
            ("bad read times", Box::new(|v| v["full_at"] = json!(NOW))),
            (
                "bad read times",
                Box::new(|v| v["read_at"] = json!(NOW + 301)),
            ),
            ("bad tag", Box::new(|v| v["etag"] = json!("a\r\nX-Evil: 1"))),
            (
                "bad tag",
                Box::new(|v| {
                    v.as_object_mut().unwrap().remove("since");
                }),
            ),
            ("two times", Box::new(|v| v["comments"][1]["id"] = json!(1))),
            ("no id", Box::new(|v| v["comments"][0]["id"] = json!(0))),
            ("no id", Box::new(|v| v["comments"][0]["issue"] = json!(0))),
            (
                "bad author",
                Box::new(|v| v["comments"][0]["author"] = json!("")),
            ),
            (
                "bad author",
                Box::new(|v| v["comments"][0]["author"] = json!("a b")),
            ),
            (
                "bad created",
                Box::new(|v| v["comments"][0]["created"] = json!("soon")),
            ),
            (
                "bad updated",
                Box::new(|v| v["comments"][1]["updated"] = json!("17")),
            ),
            (
                "a time after now",
                Box::new(|v| v["comments"][1]["updated"] = json!(format_ts(NOW + 301))),
            ),
            (
                "body too long",
                Box::new(|v| v["comments"][0]["body"] = json!("x".repeat(MAX_BODY_BYTES + 1))),
            ),
            (
                "bad url",
                Box::new(|v| v["comments"][0]["url"] = json!("a\u{1b}[2J")),
            ),
            (
                "bad url",
                Box::new(|v| v["comments"][0]["node_id"] = json!("x".repeat(257))),
            ),
        ];
        for (want, change) in cases {
            match load_changed(change) {
                Load::Unusable(why) => assert!(why.contains(want), "{want}: {why}"),
                other => panic!("{want}: {other:?}"),
            }
        }
        // bytes that are no JSON, an empty file, and a directory at the path
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("c.json");
        for bytes in [&b"{\"version\":1,"[..], b"", b"\xff\xfe"] {
            std::fs::write(&p, bytes).unwrap();
            assert!(matches!(load(&p, "a/b", NOW), Load::Unusable(_)));
        }
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        assert!(matches!(load(&p, "a/b", NOW), Load::Unusable(_)));
        // a link to a good copy is not followed
        #[cfg(unix)]
        {
            let good = dir.path().join("good.json");
            assert_eq!(save(&good, &copy(), NOW), Ok(true));
            let link = dir.path().join("link.json");
            std::os::unix::fs::symlink(&good, &link).unwrap();
            assert!(matches!(
                load(&good, "example-org/app", NOW),
                Load::Usable(_)
            ));
            assert_eq!(
                load(&link, "example-org/app", NOW),
                Load::Unusable("it is not a regular file".into())
            );
        }
    }

    #[test]
    fn the_reason_of_an_unusable_file_has_no_control_character() {
        // serde names an unknown field of the file in its error: here with an escape sequence
        let why = match load_changed(|v| v["\u{1b}[2J\u{7}evil\nline"] = json!(1)) {
            Load::Unusable(why) => why,
            other => panic!("{other:?}"),
        };
        assert!(why.contains("evil"), "{why}");
        assert!(why.bytes().all(|b| (0x20..0x7f).contains(&b)), "{why:?}");
        assert_eq!(plain_reason("a\u{1b}b\tc\u{e9}"), "a?b?c?");
        assert_eq!(plain_reason(&"x".repeat(500)).len(), 200);
    }

    #[test]
    fn a_repo_name_that_is_no_plain_name_gets_no_file() {
        let d = Path::new("/s");
        for bad in [
            "app", "/app", "o/", "o/../x", "o/.git", "o.x/app", "o/a b", "o/a/b",
        ] {
            assert_eq!(path_of(d, bad), None, "{bad}");
        }
        assert_eq!(
            path_of(d, "My-Org/my_app.rs"),
            Some(PathBuf::from("/s/feed/my-org.my_app.rs.json"))
        );
    }

    #[test]
    fn the_copy_of_the_later_full_read_stays() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("feed").join("c.json");
        let full = FeedCopy {
            full_at: NOW - 100,
            read_at: NOW - 100,
            comments: vec![comment(9, NOW - 4000)],
            ..copy()
        };
        assert_eq!(save(&p, &full, NOW), Ok(true));
        // a command that started from the older full read writes later: the file stays
        assert_eq!(save(&p, &copy(), NOW), Ok(false));
        assert_eq!(load(&p, "Example-Org/App", NOW), Load::Usable(full.clone()));
        // a later read of the same full read replaces it
        let later = FeedCopy {
            read_at: NOW - 10,
            ..full
        };
        assert_eq!(save(&p, &later, NOW), Ok(true));
        assert_eq!(load(&p, "Example-Org/App", NOW), Load::Usable(later));
        // a file with a read time in the future is not a later read: `load` refuses it, and
        // a save writes over it (else every read would be a full read until that time)
        let mut ahead: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        (ahead["full_at"], ahead["read_at"]) = (json!(NOW + 86_400), json!(NOW + 86_400));
        std::fs::write(&p, ahead.to_string()).unwrap();
        assert_eq!(
            load(&p, "Example-Org/App", NOW),
            Load::Unusable("bad read times".into())
        );
        assert_eq!(save(&p, &copy(), NOW), Ok(true));
        assert_eq!(load(&p, "Example-Org/App", NOW), Load::Usable(copy()));
        // inside the allowed clock difference it is a later read, and it stays
        (ahead["full_at"], ahead["read_at"]) = (json!(NOW + 200), json!(NOW + 200));
        std::fs::write(&p, ahead.to_string()).unwrap();
        assert_eq!(save(&p, &copy(), NOW), Ok(false));
        // a damaged file never stops a write
        std::fs::write(&p, b"{").unwrap();
        assert_eq!(save(&p, &copy(), NOW), Ok(true));
        assert_eq!(load(&p, "Example-Org/App", NOW), Load::Usable(copy()));
    }
}
