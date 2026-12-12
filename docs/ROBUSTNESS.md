# Performance and robustness

Safeguards of the core and the interface, to reread before touching the network, the caches or playback. Overview: `README.md`.

- Shared HTTP agents (pool of reused connections) with a global `REQUEST_TIMEOUT` deadline on pages/APIs (`bandcamp/http.rs`). Audio streams have **no global cap** (a long track must be allowed to last) but connection timeouts (`STREAM_CONNECT_TIMEOUT`) and per-read inactivity timeouts (`STREAM_IO_TIMEOUT`): a stuck stream fails fast, a slow but live stream succeeds.
- **Anti-429**: client-side rate limiting (minimum interval `MIN_REQ_INTERVAL` between two requests to bandcamp.com) and automatic retries on HTTP 429/503 for pages, JSON APIs and forms. After a **429**, the app waits at least `RATE_LIMIT_WAIT` (more if `Retry-After` demands it, capped at `RETRY_AFTER_MAX_429_SECS`), shows a message in the interface (“Bandcamp is limiting requests, retrying in N min”) and gives up after `MAX_429_RETRIES` new attempts. After a 503: `Retry-After` capped at `RETRY_AFTER_MAX_503_SECS`, otherwise 2^n backoff, `MAX_503_RETRIES` attempts at most. During a pause, **all** bandcamp.com requests are suspended: Bandcamp also limits volume (≈100 HTML pages in a row before a 429, measured), and this pause lets the counter refill instead of chaining failures. The offline pre-download (background, after sync) is lightened and spaced out (`DEFAULT_PREFETCH_MAX` items per list, `bulk_pause` pause between each, see `library.rs`) so as not to saturate.
- **The audio thread never does network or file reads.** Clicking a track whose bytes are not already in memory
  (pre-downloaded) starts its loading in a separate thread (`src/requests.rs`, tested without a sound card): pause, volume, stop and seek
  stay responsive during the load, including during a “Bandcamp is limiting requests” wait. The current playback continues
  until the new track is ready; a new request, a stop or a new queue abandons the pending request (its
  result, when it arrives, is ignored). Local tracks (even on a NAS) go through the same loading: a local track that was not
  pre-downloaded therefore starts with a very short delay.
- **No sound output at launch** (sound server not started yet): the person is told, the audio thread stays alive and opens the player again at
  each next command (`audio_thread`), so that the application does not have to be restarted.
- If a track's download fails (expired signed URL…), the current playback is not interrupted. If the album is downloaded, the track is played from disk; otherwise the app rereads the track's
  original page (once) to get a fresh address, with your cookie if you are logged in. If that fails too, the
  track is **skipped** (reported) and the next one is tried: skipping works in every mode (normal, shuffle, repeat).
- Album infos cached on disk (`~/.cache/bandoxyde/albums/`, freshness `FRESH_SECS` in `infocache.rs`, stale entries refreshed in the background; at most `MAX_BACKGROUND_LOADS` loads at a time, the others are dropped): when playing a playlist, the header picks up the track's album info **instantly** from the second playback on.
- The next track is pre-downloaded in the background (`MAX_PREFETCH_TRIES` attempts at most per track in `player/prefetch.rs`, a single download at a time per track). The bytes
  are identified by the **track's identity** (its stream or its file), never by its position in the queue: changing album therefore cannot
  make the track of another album play. The album infos of upcoming tracks are pre-loaded into the same cache, without blocking the interface.
  Requesting a track that the pre-download is currently loading **waits for that download** (at most `PREFETCH_WAIT`) instead of
  starting a second one; a pre-download thread that panics still releases its reservation. **Repeating the track** and a click on the playing
  row restart the track from memory, without downloading it again.
- **Gapless playback**: within `GAPLESS_AHEAD_SECS` (`player/playback.rs`) of the end of a track, the next one (already pre-downloaded) is appended to the same rodio sink — no gap between tracks when their format is identical to the output (the usual case: mp3 44.1 kHz stereo). Otherwise (different frequency/channels), it falls back to the usual sink replacement. Can be disabled with the environment variable `BANDOXYDE_NOGAPLESS=1`.
- Playing a local playlist: the pages of its entries are reloaded in bounded parallel (`LOAD_THREADS` threads, `offline_playlists/resolve.rs`).
- Capped disk caches: covers `MAX_COVER_FILES` files in `covers.rs` (eviction of the **least recently used**: each read from the cache refreshes the file's date), album infos `MAX_ENTRIES` in `infocache.rs` (eviction of the oldest). Housekeeping only happens every `EVICT_EVERY` writes, a value from `fsutil.rs` (and on the first one of each launch): the cap may be exceeded by at most `EVICT_EVERY − 1` files between two housekeepings. Textures in memory: `MAX_TEXTURES`.
- Atomic writes (unique tmp + rename) in 0600; those of the person's data (playlists, download index, settings) are also durable (`fsync`), and an unreadable `index.json` or `config.json` is set aside (`<name>.corrupt-<date>`) before being rewritten, instead of being overwritten (unreadable local playlists are never rewritten: an error is shown); covers are only cached if the bytes look like an image (JPEG/PNG/GIF/WebP magic), and a failed cover can be retried later. A cover download thread that panicked despite everything (`catch_unwind` around `covers::fetch`, in `cover_cache.rs`) returns an ordinary failure: it does not die and the row does not stay “loading”.
- **Remote addresses over https only** (`is_https`, `bandcamp/http.rs`): an artist page cannot impose an `http://` stream, a local-network address or another scheme. A stream that is not over https is dropped at parsing (the track is treated as “without a stream”, the
  best quality over https is kept), `download` refuses the rest, and the addresses of the account lists (`Item.url`) as well as the
  “Open on Bandcamp” entry of the menus only accept https. **Local covers** (`file://`, downloaded albums): only read from the
  known download folders (symbolic links resolved), ordinary files of less than `MAX_COVER_BYTES` (`covers.rs`) that
  look like an image: a modified `album.json` (shared folder, NAS) cannot make another file be read. Remote covers are
  read with the same cap (`bandcamp::download_capped`), not with that of an audio stream, and so is the `cover.jpg` saved with a downloaded
  album (`covers::download_image`: capped, refused if it is not an image). **Local tracks**: same guards (`fsutil::read_file_in`: known download
  folders, symbolic links resolved, ordinary file, never a pipe or `/dev/zero`), with `MAX_DOWNLOAD_BYTES` as the cap
  (a downloaded mp3 must stay playable); the `album.json` itself is read with a cap (`MAX_ALBUM_JSON_BYTES`, `offline/paths.rs`), and so is the download index `index.json` (`MAX_INDEX_BYTES`, `offline/index.rs`): too large or not an ordinary file, it reads as an empty index, and a modification is refused instead of overwriting it.
- HTTP redirects followed by hand (the cookie is never sent outside bandcamp.com); a relative redirect address (`/x`, `x`, `//host/x`) is resolved against the original page. The audio and cover streams follow them by hand too (`get_stream`, no cookie): every address, not only the first, must be https, so an answer that leads to `http://` is refused.
- An unreadable or hand-edited disk cache never crashes the app (clean fallback).
- Release: `lto`, `strip`, `opt-level = 3`, `codegen-units = 1`.
