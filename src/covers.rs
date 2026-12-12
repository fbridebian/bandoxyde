//! Download of covers, with a disk cache (`~/.cache/bandoxyde/covers`),
//! capped: beyond MAX_COVER_FILES entries, the least recently used are deleted
//! (each read from the cache updates the modification date: it is an LRU).

use crate::bandcamp;
use crate::fsutil::{cache_base, evict_oldest, file_url_path, read_file_in, save_private, stable_hash, EvictCounter, EVICT_EVERY};
use anyhow::{bail, Result};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Maximum number of covers kept on disk (~200 KB per cover).
const MAX_COVER_FILES: usize = 1500;

/// Maximum size of a cover, local (`file://`, read from disk) or remote (https): beyond it, it is refused without being loaded
/// entirely. Much lower than the cap of an audio stream (`MAX_DOWNLOAD_BYTES`, `bandcamp/http.rs`): a cover weighs a few
/// hundred KB.
const MAX_COVER_BYTES: u64 = 16 << 20;

/// Folder housekeeping: only once every `EVICT_EVERY` writes (it lists the whole folder).
static EVICT: EvictCounter = EvictCounter::new(EVICT_EVERY);

/// True if the bytes look like an image — avoids caching an HTML error page
/// in place of a cover (which would stay broken until eviction). Bytes that come from elsewhere (remote response,
/// damaged cache, file from a shared folder) can be very short: `get(8..12)` returns `None` under 12 bytes, without panicking.
fn looks_like_image(b: &[u8]) -> bool {
    b.len() > 8
        && (b.starts_with(&[0xFF, 0xD8, 0xFF])
            || b.starts_with(b"\x89PNG")
            || b.starts_with(b"GIF8")
            || (b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP".as_slice())))
}

fn cache_dir() -> Option<PathBuf> {
    Some(cache_base()?.join("bandoxyde").join("covers"))
}

fn cache_path(url: &str) -> Option<PathBuf> {
    Some(cache_dir()?.join(format!("{:016x}", stable_hash(url))))
}

/// Deletes all the cached covers (at logout: they show what the collection and the wishlist contain).
pub fn clear() {
    if let Some(d) = cache_dir() {
        let _ = fs::remove_dir_all(d);
    }
}

/// Reads a cover from the cache and, if it really is an image, marks it “used just now” (modification
/// date): housekeeping deletes the oldest, so a cover that is displayed regularly survives.
/// `None` if missing or corrupt. A single open (read + write); if the write is refused,
/// we read anyway, without touching the date (back to FIFO behavior for this file).
fn read_cached(p: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let touch = match fs::OpenOptions::new().read(true).write(true).open(p) {
        Ok(mut f) => {
            f.read_to_end(&mut bytes).ok()?;
            Some(f)
        }
        Err(_) => {
            bytes = fs::read(p).ok()?;
            None
        }
    };
    if !looks_like_image(&bytes) {
        return None;
    }
    if let Some(f) = touch {
        let _ = f.set_modified(SystemTime::now()); // optional: an error must not make the read fail
    }
    Some(bytes)
}

/// True if the cover is already on disk (or local).
pub fn is_cached(url: &str) -> bool {
    if url.starts_with("file://") {
        return true; // read directly, no cache needed
    }
    cache_path(url).is_some_and(|p| p.exists())
}

/// Reads the local cover `path` (the path of a `file://` address, see `fsutil::file_url_path`), under three conditions: the file, once symbolic links are
/// resolved, is in one of the `roots` folders (the `album.json` of a shared folder or a NAS may designate any path);
/// it is an ordinary file (neither `/dev/zero` nor a pipe); it does not exceed `max` bytes and looks like an image. The first two
/// conditions and the cap are those of `fsutil::read_file_in`, which the reading of local tracks (`player/prefetch.rs`) also applies.
fn read_local_in(path: impl AsRef<Path>, roots: &[PathBuf], max: u64) -> Result<Vec<u8>> {
    let bytes = read_file_in(path.as_ref(), roots, max, "local cover")?;
    if !looks_like_image(&bytes) {
        bail!("local cover refused: not an image");
    }
    Ok(bytes)
}

/// The bytes of a cover if they look like an image, an error otherwise (an HTML error page is not a cover).
fn image_or_err(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if !looks_like_image(&bytes) {
        bail!("not an image");
    }
    Ok(bytes)
}

/// Downloads the cover `url` (https only) without using or filling the cache: capped by `MAX_COVER_BYTES` and refused if it is not an
/// image. For the `cover.jpg` saved with a downloaded album (`offline/download.rs`), which has the same guards as the cache.
pub(crate) fn download_image(url: &str) -> Result<Vec<u8>> {
    image_or_err(bandcamp::download_capped(url, MAX_COVER_BYTES)?)
}

/// Bytes of the cover `url`: local file (`file://`, in the download folders only, see `read_local_in`) or
/// https address (any other address is refused), with a disk cache; a cover missing or corrupt in the cache is downloaded again.
pub fn fetch(url: &str) -> Result<Vec<u8>> {
    // Cover of an album downloaded for offline use: local file.
    if let Some(p) = file_url_path(url) {
        return read_local_in(p, &crate::offline::offline_roots(), MAX_COVER_BYTES);
    }
    if !bandcamp::is_https(url) {
        bail!("insecure cover URL");
    }
    let path = cache_path(url);
    // Missing or corrupt (write interrupted earlier, error page…): it is (re)downloaded.
    if let Some(bytes) = path.as_deref().and_then(read_cached) {
        return Ok(bytes);
    }
    let generation = crate::library::generation(); // logout during the download: the cache is not rewritten
    let bytes = bandcamp::download_capped(url, MAX_COVER_BYTES)?;
    if looks_like_image(&bytes) {
        if let Some(p) = &path {
            if let Some(dir) = p.parent() {
                let _ = crate::library::write_if_current(generation, || {
                    let _ = save_private(p, &bytes); // the cache is optional; the missing folder is created as 0700
                    if EVICT.tick() {
                        evict_oldest(dir, MAX_COVER_FILES); // exceeded by at most EVICT_EVERY − 1 files between two housekeepings
                    }
                    Ok(())
                });
            }
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Empty temporary folder specific to a test.
    fn test_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bandoxyde-test-covers-local-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    const JPEG: &[u8] = b"\xFF\xD8\xFF\xE0xxxxxxxxxxxx";

    #[test]
    fn only_an_image_is_kept_as_a_cover() {
        assert_eq!(image_or_err(b"\xFF\xD8\xFF\xE0xxxxxxx".to_vec()).unwrap().len(), 11);
        assert!(image_or_err(b"<html>error page</html>".to_vec()).is_err());
        assert!(image_or_err(vec![]).is_err());
    }

    #[test]
    fn local_cover_in_a_root_is_read() {
        let root = test_dir("inside");
        let album = root.join("Artist").join("Album");
        fs::create_dir_all(&album).unwrap();
        fs::write(album.join("cover.jpg"), JPEG).unwrap();
        let got = read_local_in(album.join("cover.jpg").to_str().unwrap(), std::slice::from_ref(&root), 1024).unwrap();
        assert_eq!(got, JPEG);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn local_cover_address_with_spaces_and_accents_read() {
        let root = test_dir("encoded");
        let album = root.join("Artist é").join("An album #1 100%");
        fs::create_dir_all(&album).unwrap();
        fs::write(album.join("cover.jpg"), JPEG).unwrap();
        let url = crate::fsutil::file_url(&album.join("cover.jpg"));
        assert!(!url.contains(' ') && !url.contains('#'), "{url}");
        let path = file_url_path(&url).unwrap();
        assert_eq!(read_local_in(path, std::slice::from_ref(&root), 1024).unwrap(), JPEG);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn local_cover_outside_the_roots_or_via_symlink_refused() {
        let (root, other) = (test_dir("root"), test_dir("other"));
        fs::write(other.join("secret.jpg"), JPEG).unwrap();
        let roots = [root.clone()];
        let outside = other.join("secret.jpg");
        assert!(read_local_in(outside.to_str().unwrap(), &roots, 1024).is_err(), "file outside the known folders");
        // A symbolic link placed in the album and pointing outside does not bypass the rule.
        std::os::unix::fs::symlink(&outside, root.join("cover.jpg")).unwrap();
        assert!(read_local_in(root.join("cover.jpg").to_str().unwrap(), &roots, 1024).is_err(), "symbolic link to the outside");
        // Neither does `..`.
        let sneaky = root.join("..").join(other.file_name().unwrap()).join("secret.jpg");
        assert!(read_local_in(sneaky.to_str().unwrap(), &roots, 1024).is_err(), "path with `..`");
        // A file that does not exist is an error, not a panic.
        assert!(read_local_in(root.join("absent.jpg").to_str().unwrap(), &roots, 1024).is_err());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&other);
    }

    #[test]
    fn local_cover_must_be_a_small_ordinary_image() {
        let root = test_dir("limits");
        let roots = [root.clone()];
        let big = root.join("big.jpg");
        fs::write(&big, [JPEG, &[0u8; 100]].concat()).unwrap();
        let e = read_local_in(big.to_str().unwrap(), &roots, 64).unwrap_err();
        assert!(format!("{e:#}").contains("too large"), "{e:#}");
        assert!(read_local_in(big.to_str().unwrap(), &roots, 1024).is_ok(), "under the cap, it passes");
        let html = root.join("page.jpg");
        fs::write(&html, b"<html>not an image</html>").unwrap();
        assert!(read_local_in(html.to_str().unwrap(), &roots, 1024).is_err(), "content that is not an image");
        let dir = root.join("folder.jpg");
        fs::create_dir_all(&dir).unwrap();
        assert!(read_local_in(dir.to_str().unwrap(), &roots, 1024).is_err(), "a folder is not an ordinary file");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn image_magic_bytes() {
        assert!(looks_like_image(b"\xFF\xD8\xFF\xE0xxxxxxx"));
        assert!(looks_like_image(b"\x89PNG\r\n\x1a\nxxxxx"));
        assert!(looks_like_image(b"RIFF\x00\x00\x00\x00WEBPxxxx"));
        assert!(!looks_like_image(b"<html>oops</html>"));
        assert!(!looks_like_image(b"\xFF\xD8"));
    }

    #[test]
    fn bytes_too_short_for_a_webp_do_not_panic() {
        // `RIFF` padded with zeros, from 4 to 11 bytes in all: from 9 to 11 bytes, the `8..12` slice did not exist and panicked.
        for len in 4..12 {
            let mut b = b"RIFF".to_vec();
            b.resize(len, 0);
            assert!(!looks_like_image(&b), "{len} bytes");
        }
        assert!(!looks_like_image(b"RIFF\x00\x00\x00\x00WEB")); // 11 octets
        assert!(!looks_like_image(b"RIFF\x00\x00\x00\x00WAVEfmt ")); // a RIFF that is not WebP
        assert!(looks_like_image(b"RIFF\x00\x00\x00\x00WEBP")); // 12 bytes: the shortest recognized WebP
    }

    #[test]
    fn cache_read_refreshes_the_date_and_drops_corrupt_files() {
        use std::time::Duration;
        let d = std::env::temp_dir().join(format!("bandoxyde-test-covers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let aged = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let mtime = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
        let mk = |name: &str, bytes: &[u8]| {
            let p = d.join(name);
            fs::write(&p, bytes).unwrap();
            fs::File::options().write(true).open(&p).unwrap().set_modified(aged).unwrap();
            p
        };

        let ok = mk("ok", b"\xFF\xD8\xFF\xE0xxxxxxxx");
        assert_eq!(read_cached(&ok).as_deref(), Some(&b"\xFF\xD8\xFF\xE0xxxxxxxx"[..]));
        assert!(mtime(&ok) > aged, "a successful read makes the file younger");

        let html = mk("html", b"<html>error</html>");
        assert!(read_cached(&html).is_none());
        assert_eq!(mtime(&html), aged, "a corrupt entry is not made younger");
        assert!(read_cached(&d.join("absent")).is_none());

        // LRU: the re-read cover survives housekeeping, the most recent one not re-read goes before it.
        let relue = mk("a-reread", b"\xFF\xD8\xFF\xE0xxxxxxxx");
        let other = d.join("b-other");
        fs::write(&other, b"\xFF\xD8\xFF\xE0xxxxxxxx").unwrap();
        fs::File::options().write(true).open(&other).unwrap().set_modified(aged + Duration::from_secs(10)).unwrap();
        assert!(read_cached(&relue).is_some());
        evict_oldest(&d, 2); // 4 files: ok (re-read), html, a-reread (re-read), b-other → 2 remain
        assert!(ok.exists() && relue.exists());
        assert!(!other.exists() && !html.exists());
        let _ = fs::remove_dir_all(&d);
    }
}
