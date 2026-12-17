//! The wake-failing line (spec/events#stale-work, docs/guides/liveness.md): the wake wrapper of a
//! scheduled agent writes it into the `Doing` field of the agent's own item after the second
//! failed wake in a row, and it writes no heartbeat while the wakes fail.
//!
//! The one shape, exactly:
//! `wake failing: <n> in a row since <since>, last <last> exit <rc>`, with `<n>` >= 2, `<since>`
//! and `<last>` in UTC (`2026-12-17T13:53:00Z`), `<since>` not after `<last>`, and `<rc>` from 0
//! to 255. Any other value is not a wake-failing line: the reader guesses nothing.
//!
//! The line counts only when `<last>` is not older than the `Heartbeat` value of the item (or
//! the item has no readable heartbeat): a heartbeat after the line says that the agent runs
//! again, and the line is only not cleared yet ([`counting`]).
//!
//! `Doing` is a field that the agent writes itself, so the text is not trusted: the shown text
//! is made from the parsed numbers, and [`clean_cut`] takes out control characters and cuts it to
//! [`MAX_SHOWN`] characters. Everything here is pure.

use serde_json::{Value, json};

/// The fewest failed wakes in a row that the wake wrapper reports (`FAILING_FROM` of the wake).
pub const FAILING_FROM: u32 = 2;
/// The longest text that `status`, the event and the refusal show of the line.
pub const MAX_SHOWN: usize = 160;

const PREFIX: &str = "wake failing: ";

/// One parsed wake-failing line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WakeFailing {
    /// Failed wakes in a row.
    pub n: u32,
    /// The first failed wake of the streak (Unix seconds).
    pub since: i64,
    /// The latest failed wake (Unix seconds).
    pub last: i64,
    /// The exit code of the latest failed wake.
    pub rc: u8,
}

/// A decimal number of 1 to `max_len` ASCII digits, nothing else (no sign, no space).
fn digits<T: std::str::FromStr>(s: &str, max_len: usize) -> Option<T> {
    (!s.is_empty() && s.len() <= max_len && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

/// Parse the `Doing` value. `None` for anything that is not exactly the line.
pub fn parse(doing: &str) -> Option<WakeFailing> {
    let rest = doing.strip_prefix(PREFIX)?;
    let (n, rest) = rest.split_once(" in a row since ")?;
    let (since, rest) = rest.split_once(", last ")?;
    let (last, rc) = rest.split_once(" exit ")?;
    let n: u32 = digits(n, 9)?;
    let rc: u16 = digits(rc, 3)?;
    let since = crate::clock::parse_ts(since)?;
    let last = crate::clock::parse_ts(last)?;
    if n < FAILING_FROM || since > last {
        return None;
    }
    Some(WakeFailing {
        n,
        since,
        last,
        rc: u8::try_from(rc).ok()?,
    })
}

/// The line of an agent item that counts: `doing` parses, and its `last` is not older than the
/// `Heartbeat` value (an unreadable or missing heartbeat does not hide the line).
pub fn counting(doing: Option<&str>, heartbeat: Option<&str>) -> Option<WakeFailing> {
    let w = parse(doing?)?;
    match heartbeat.and_then(crate::clock::parse_ts) {
        Some(hb) if w.last < hb => None,
        _ => Some(w),
    }
}

/// Take out control characters and cut to [`MAX_SHOWN`] characters (with `...` at a cut).
pub fn clean_cut(s: &str) -> String {
    let clean: String = s.chars().filter(|c| !c.is_control()).collect();
    if clean.chars().count() <= MAX_SHOWN {
        return clean;
    }
    let mut out: String = clean.chars().take(MAX_SHOWN - 3).collect();
    out.push_str("...");
    out
}

impl WakeFailing {
    /// The line as `status`, the event and the refusal show it: made from the parsed values.
    pub fn text(self) -> String {
        clean_cut(&format!(
            "{PREFIX}{} in a row since {}, last {} exit {}",
            self.n,
            crate::clock::format_ts(self.since),
            crate::clock::format_ts(self.last),
            self.rc
        ))
    }

    /// The `wake_failing` object of `status --json`.
    pub fn to_json(self) -> Value {
        json!({
            "count": self.n,
            "since": crate::clock::format_ts(self.since),
            "last": crate::clock::format_ts(self.last),
            "exit": self.rc,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str =
        "wake failing: 10 in a row since 2026-12-17T12:59:39Z, last 2026-12-17T19:34:43Z exit 1";

    #[test]
    fn the_line_of_the_contract_parses_and_shows_as_it_was_written() {
        let w = parse(LINE).expect("valid line");
        assert_eq!(w.n, 10);
        assert_eq!(w.rc, 1);
        assert_eq!(crate::clock::format_ts(w.since), "2026-12-17T12:59:39Z");
        assert_eq!(crate::clock::format_ts(w.last), "2026-12-17T19:34:43Z");
        assert_eq!(w.text(), LINE);
        let v = w.to_json();
        assert_eq!(v["count"], 10);
        assert_eq!(v["exit"], 1);
        assert_eq!(v["since"], "2026-12-17T12:59:39Z");
        // the edges: 2 failed wakes, exit 0 and 255, since == last
        let e = "wake failing: 2 in a row since 2026-12-17T12:59:39Z, last 2026-12-17T12:59:39Z exit 255";
        assert_eq!(parse(e).map(|w| (w.n, w.rc)), Some((2, 255)));
        let z = e.replace("exit 255", "exit 0");
        assert_eq!(parse(&z).map(|w| w.rc), Some(0));
    }

    #[test]
    fn fewer_than_two_failed_wakes_is_not_a_line() {
        for n in ["0", "1"] {
            assert_eq!(
                parse(&LINE.replace("10 in a row", &format!("{n} in a row"))),
                None
            );
        }
        // control: 2 is the first count that counts
        assert!(parse(&LINE.replace("10 in a row", "2 in a row")).is_some());
    }

    #[test]
    fn bad_numbers_and_bad_timestamps_are_not_a_line() {
        let bad = [
            LINE.replace("12:59:39Z", "12:59:39"),
            LINE.replace("12:59:39Z", "12:59:39+01:00"),
            LINE.replace("2026-12-17T12:59:39Z", "yesterday"),
            LINE.replace("2026-12-17T19:34:43Z", "2026-13-17T19:34:43Z"),
            LINE.replace("2026-12-17T19:34:43Z", "2026-12-17T25:34:43Z"),
            // since after last
            LINE.replace("2026-12-17T12:59:39Z", "2026-12-18T12:59:39Z"),
            LINE.replace("exit 1", "exit 256"),
            LINE.replace("exit 1", "exit -1"),
            LINE.replace("exit 1", "exit +1"),
            LINE.replace("exit 1", "exit "),
            LINE.replace("10 in a row", "+10 in a row"),
            LINE.replace("10 in a row", "ten in a row"),
            LINE.replace("10 in a row", "9999999999 in a row"),
        ];
        for b in &bad {
            assert_eq!(parse(b), None, "{b}");
        }
    }

    #[test]
    fn extra_text_before_inside_or_after_the_line_is_not_a_line() {
        let bad = [
            format!(" {LINE}"),
            format!("{LINE} "),
            format!("{LINE}\n"),
            format!("{LINE}, and more"),
            format!("note: {LINE}"),
            LINE.replace("wake failing: ", "Wake failing: "),
            LINE.replace(" in a row since ", " in a row  since "),
            LINE.replace(", last ", " last "),
            "wake failing:".to_string(),
            "idle".to_string(),
            String::new(),
        ];
        for b in &bad {
            assert_eq!(parse(b), None, "{b:?}");
        }
    }

    #[test]
    fn hostile_text_is_not_a_line_and_is_cleaned_and_cut_when_shown() {
        let esc = LINE.replace("exit 1", "exit 1\u{1b}[2J");
        assert_eq!(parse(&esc), None);
        let long = format!("{LINE}{}", "x".repeat(5000));
        assert_eq!(parse(&long), None);
        // the helper itself: no control character, at most MAX_SHOWN characters
        let shown = clean_cut(&format!("a\u{1b}[31mb\rc\u{7}{}", "é".repeat(400)));
        assert!(!shown.chars().any(char::is_control), "{shown:?}");
        assert_eq!(shown.chars().count(), MAX_SHOWN);
        assert!(
            shown.starts_with("a[31mbc") && shown.ends_with("..."),
            "{shown}"
        );
        // control: a short clean text stays as it is
        assert_eq!(clean_cut("ok"), "ok");
    }

    #[test]
    fn a_line_older_than_the_heartbeat_does_not_count() {
        let w = counting(Some(LINE), None).expect("no heartbeat: counts");
        // a heartbeat at or before `last`: counts
        assert_eq!(counting(Some(LINE), Some("2026-12-17T19:34:43Z")), Some(w));
        assert_eq!(counting(Some(LINE), Some("2026-12-17T10:00:00Z")), Some(w));
        // a heartbeat after `last`: the agent runs again, the line is stale
        assert_eq!(counting(Some(LINE), Some("2026-12-17T19:34:44Z")), None);
        // an unreadable heartbeat does not hide the line; no Doing gives nothing
        assert_eq!(counting(Some(LINE), Some("soon")), Some(w));
        assert_eq!(counting(None, None), None);
        assert_eq!(counting(Some("idle"), None), None);
    }
}
