use super::batch::{album_message, index_note};
use super::*;

fn summary() -> BatchSummary {
    BatchSummary {
        downloaded: 12,
        skipped: 3,
        failed: 0,
        cancelled: false,
        aborted: None,
        partial: 0,
        unindexed: 0,
        failure: None,
        last_ok: None,
    }
}

#[test]
fn deduplication_keeps_order_and_first_occurrence() {
    let urls = ["b", "a", "b", "c", "a"].map(String::from).to_vec();
    assert_eq!(dedup_urls(urls), ["b", "a", "c"]);
    assert!(dedup_urls(vec![]).is_empty());
}

#[test]
fn batch_body_gives_count_subject_and_folder() {
    let body = batch_body(12, "album(s) by “X”", Path::new("/music"));
    assert!(body.starts_with("The 12 album(s) by “X” will be downloaded"));
    assert!(body.contains("(/music)") && body.contains("cancel"));
}

#[test]
fn message_when_finished() {
    assert_eq!(summary().message(), "Download finished: 12 album(s) downloaded, 3 already present.");
}

#[test]
fn message_omits_empty_parts() {
    let s = BatchSummary { skipped: 0, ..summary() };
    assert_eq!(s.message(), "Download finished: 12 album(s) downloaded.");
}

#[test]
fn single_album_batch_reuses_the_single_album_message() {
    let one = "“T” downloaded: /x (3 mp3 track(s))";
    let s = BatchSummary { downloaded: 1, skipped: 0, last_ok: Some(one.into()), ..summary() };
    assert_eq!(s.message(), one);
    // As soon as there is something else to say (album already present, failure…), the summary takes over.
    let s = BatchSummary { skipped: 1, ..s };
    assert!(s.message().starts_with("Download finished: 1 album(s) downloaded, 1 already present"));
}

#[test]
fn all_failed_batch_does_not_say_finished() {
    let s = BatchSummary { downloaded: 0, skipped: 0, failed: 2, ..summary() };
    assert_eq!(s.message(), "Download failed: 2 failed (details in the terminal).");
    let s = BatchSummary { failed: 1, failure: Some("HTTP 404".into()), ..s };
    assert_eq!(s.message(), "Download failed: 1 failed (HTTP 404).");
}

#[test]
fn batch_with_partial_albums_or_failures_reports_the_errors() {
    let s = BatchSummary { partial: 1, ..summary() };
    let expected = "Download finished with errors: 12 album(s) downloaded, 3 already present, 1 incomplete";
    assert!(s.message().starts_with(expected));
    let s = BatchSummary { failed: 3, ..summary() };
    assert!(s.message().starts_with("Download finished with errors") && s.message().contains("3 failed"));
    let s = BatchSummary { downloaded: 0, skipped: 0, cancelled: true, ..summary() };
    assert_eq!(s.message(), "Download cancelled: 0 album(s) downloaded.");
}

#[test]
fn albums_missing_from_the_index_are_reported_but_not_counted_as_failed() {
    let s = BatchSummary { unindexed: 2, ..summary() };
    let expected = "Download finished with errors: 12 album(s) downloaded, 3 already present, 2 not added to the download index";
    assert!(s.message().starts_with(expected));
    assert!(!s.message().contains("failed"));
    // A single album keeps its own message, which carries the note.
    let one = format!("“T” downloaded: /x (3 mp3 track(s)){}", index_note("disk full"));
    let s = BatchSummary { downloaded: 1, skipped: 0, unindexed: 1, last_ok: Some(one.clone()), ..summary() };
    assert_eq!(s.message(), one);
    assert!(one.contains("not added to the download index (disk full)"));
}

#[test]
fn progress_title_without_counter_for_a_single_album() {
    assert_eq!(progress_title(1, 1, "A – B (track 2/9)"), "Download: A – B (track 2/9)");
    assert_eq!(progress_title(3, 12, "A – B"), "Download 3/12: A – B");
}

#[test]
fn album_message_says_how_many_tracks_were_obtained() {
    let dir = Path::new("/music/A/T");
    assert_eq!(album_message("T", dir, 9, 9), "“T” downloaded: /music/A/T (9 mp3 track(s))");
    let partial = "“T” partly downloaded: /music/A/T (7 of 9 track(s), details in the terminal)";
    assert_eq!(album_message("T", dir, 7, 9), partial);
}

#[test]
fn message_reports_failures_cancellation_and_abort() {
    let s = BatchSummary { failed: 2, cancelled: true, ..summary() };
    assert!(s.message().starts_with("Download cancelled"));
    assert!(s.message().contains("2 failed"));
    let s = BatchSummary { aborted: Some("HTTP 429".into()), ..summary() };
    assert!(s.message().contains("interrupted") && s.message().contains("HTTP 429"));
}
