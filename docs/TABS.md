# Interface: tab details

Detail of each tab of the GTK interface. Overview, shortcuts and offline downloads: `README.md`.

- **Player**: album info (cover, title, artist, release date, number of tracks and duration, tags, link to the Bandcamp page,
  collapsible “About” block with the credits) then the queue. There is no URL field in the interface: an album is
  started from another tab (Collection, Wishlist, Playlists, Downloads, Explorer) or with the header search; as long as the list is
  empty (or the queue search finds nothing), the page says so. A Bandcamp address is started from the CLI (`bandoxyde <url>`).
  Search field above the queue (filters the rows, case- and accent-insensitive). To its right: “Save the queue as
  a local playlist” (same popover as the header's “+”; one entry per album in the queue, without duplicates) and “Clear the queue” (stops playback).
  The current track is highlighted and the list scrolls to keep it visible.
  Buttons in the header, in this order: “♥” (add the album or track to the **Bandcamp wishlist**, or **remove** it from it by
  clicking again; logged-in account required — see below), “+” (add the album to a local playlist), mp3 download
  (into the download folder, see “Offline” in `README.md`; once the album is downloaded, the button becomes a check mark
  in the accent color and its tooltip shows the folder). The **artist name is clickable**: it opens
  the Explorer tab with the list of their albums.
  Everything is optional: a field missing from the page is simply omitted. The cover is also shown in the bottom bar
  and sent to MPRIS (desktop applet).
  - **Adding to the wishlist (♥)**: the app rereads the page with your session (it carries the item's identifiers and a “crumb” token),
    then sends the same request as the site's heart button (`POST https://bandcamp.com/collect_item_cb`). If the item is already in
    your wishlist or your collection (the app's lists), nothing is sent; otherwise a message confirms the addition and the Wishlist tab
    updates. This endpoint **is not officially documented**: it may change. On failure, the message shows
    Bandcamp's response (start of the body); pages on an artist's **custom domain** are not handled (the cookie is never
    sent there).
  - **Removing from the wishlist (filled ♥)**: if the album is already in your wishlist, the ♥ is shown filled (accent color) and a click
    removes it (`POST https://bandcamp.com/uncollect_item_cb`, with its own crumb read from the page). The item immediately disappears from
    the Wishlist tab and from the disk cache. Same caveat: undocumented endpoint.
  - **Album already owned**: if the displayed album is in your collection (and not in your wishlist), the ♥ does not appear (the wishlist
    is for listing albums to buy); a non-clickable icon, the Collection tab's, takes its place, with the tooltip
    “Already in your collection”. It follows the loading of the collection (which may arrive after the album).
- **Playlists**: **all** the playlists in a single list, **local** ones first (no login needed), then those of the account, **private and
  public** (visible once logged in; “private”/“public” badge, “Load more” for pagination). An **“All | Local | Online” selector** (under the search) chooses the displayed sources; the choice is
  remembered in `config.json`. Without a connected account, the list shows the local playlists and a “Log in” button.
  The search applies to the names of the playlists of the displayed sources.
  Each playlist **expands** (arrow): an account playlist lists its tracks (title, artist, duration, cover), read from the playlist's page on the
  first expansion only, then kept until the list is reloaded; on failure, a click on the error row retries.
  A local playlist lists its entries with covers (its first entry's cover for the playlist); open playlists stay open
  after a modification.
  A playlist's ⤓ button (local or account) **downloads the albums of its tracks** (see “Offline” in `README.md`).
  Buttons of a **local playlist**: ⤓ (download its albums), 🗑 (delete it), ✏ (rename it), ↑/↓ (move it one step); on one
  of its **entries**: 🗑 (remove it), ↑/↓ (move it). The “+” button of the top bar **creates a local playlist** (field in a
  popover). In the CLI: `local move <name> <url|n> <up|down>` and `local move-pl <name> <up|down>`. To add something: “+” button in the
  loaded album's header (adds the **album**) or “+” in the bottom bar (adds the current **track**) → popover to choose the
  playlist or create one. Storage: `~/.config/bandoxyde/local_playlists.json` (0600 permissions). Entries are Bandcamp page
  URLs: on playback, each page is reloaded (signed stream URLs expire), and the track keeps its original album for the header.
  A click on a playlist (or on one of its tracks or entries) loads the playlist into the player: the header first shows the playlist (cover,
  title, number of tracks, duration), then **as soon as a track starts, it picks up the full info
  of its album** (cover, release date, tags, “About”, credits, Bandcamp link) — the same
  as when playing an album directly; the queue stays the playlist's. The bottom bar
  shows each track's own cover and the current track's “artist — album”, and the
  track's cover is also sent to MPRIS.
- **Downloads**: no login needed. The albums downloaded by the app (configured folder and default folder), arranged **by artist**:
  one expandable row per artist (albums, tracks and **space taken on disk**), their albums below (tracks and size). A click on an album
  loads it from disk and plays it, without network; an artist's ▶ button plays **all their downloaded albums** in a row. Each artist
  shows the **cover of their first album** (the folder's `cover.jpg`), each album its own (loaded on the artist's first expansion).
  Only the albums of the app's two known folders are listed.
  - At the top of the page: the **download folder** (current path; 📂 opens it in the file manager, “Change…” opens the same
    chooser as the main menu entry), then a filter field (artists and titles; accents/case ignored, words in any order;
    it expands the artists found) and the **artist order**: “A → Z” or “Last downloaded” (the artist with an album downloaded most
    recently first, their albums from newest to oldest). The choice is remembered in `config.json` (`local_sort_recent`).
  - The status line gives the totals (“12 artists · 34 albums · 412 tracks · 3.2 GB”); with a filter, the number of albums kept and their size.
  - **Row menu** (right click, or ⋮ button; the row only keeps ▶ and ⋮): *Play* · *Add to the queue* (read from disk) ·
    *Add to a local playlist…* · *Open the folder* · *Open on Bandcamp* (page address, from the download index) ·
    *Delete from disk…* (album or, on an artist, all their albums, after confirmation: same safeguards as below, the artist's folder removed
    if it is then empty, a refused or failed album does not prevent the others and the summary says so). On an album, deletion is refused if the
    folder is not in one of the known download folders or has no `album.json`.
  - A **partly downloaded** album (some tracks failed) carries the **Incomplete** badge and shows “7 tracks of 9”; its menu offers
    *Download again* (after confirmation, like any re-download). The expected track count is recorded in the index (`expected`): an album
    downloaded before this field was added is never flagged.
  Local playlists are not in this tab: they are in the **Playlists** tab.
- **Explorer** (no login needed): the **global Bandcamp search** is the field in the header bar, visible from every tab (albums, tracks, artists;
  as soon as something is typed there, the Explorer tab comes to the front; emptied field = back to discover; the page no longer has its own search field;
  the results (albums, tracks **and artists**) have the same **context menu** as Collection / Wishlist (right click or ⋮ button: play, add to the queue, local playlist, add to / remove from the wishlist, download, open on Bandcamp; on an artist, the actions apply to all their albums, looked up on Bandcamp when chosen);
  each row has a **▶** button like in Collection / Wishlist (on an artist: plays all their albums, after reading the list of their releases);
  an **All / Artists / Albums / Tracks** bar filters the search (the kind is requested from the server; in an artist's view, a local
  All / Albums / Tracks filter);
  a **⤓** button (far right of the All / Artists / Albums / Tracks row in search; of the Tag / Location / ↻ row in discover) downloads the displayed albums and tracks as mp3 (All / Albums / Tracks filter
  included, artists excluded: their albums are downloaded from their row's menu), with the same confirmation, the same banner and the same
  summary as the other batch downloads (see “Offline” in `README.md`);
  debounce `SEARCH_DEBOUNCE` (`wiring/explorer.rs`); **a click on an artist shows the list of their releases** (albums + singles, `#music-grid` grid
  of their `/music` page, or fallback by a search filtered on the band name if the page redirects));
  otherwise discover with filters
  sort (new, best sellers) / tag(s) (free field: a genre is typed there like a tag) / **location** / **period**; “Load more” is under the list, as in the Feed.
  Discover uses the API of the bandcamp.com/discover page (`discover_web`, cursor pagination), with
  the old API (`discover/2/get`) as a fallback if it fails. In the interface, there is no genre menu: tags (genres included) are typed in the “Tags: ambient, drone…” field
  (several separated by commas, e.g. `dark ambient, drone`); the terminal client keeps the `[genre]` argument, sent along with the tags.
  **Location**: when typing a city in the “Location…” field, suggestions appear (Bandcamp's place search);
  choosing one filters **server-side** by its GeoNames identifier. Enter without choosing a suggestion
  filters on the text, client-side (the `location` field of each result). Without `discover_web`, the filter by
  suggestion is not available (the old API cannot filter by location): an error is shown.
  **Period**: filtered client-side on each result's release date; when a client-side filter is
  active, the app automatically sweeps up to `MAX_AUTO_PAGES` pages (`explorer/mod.rs`) to show meaningful results.
  The **artist name is clickable in the player header**: it opens the Explorer tab with the list
  of their albums. A click on a result loads it into the player (offline if it has already been downloaded).
- **Feed** (login required, read-only): the equivalent of the site's “Feed” page, in the order Bandcamp gives it: the **new releases**
  of the artists and labels you follow and the **suggestions** (“suggested in the category …”: the category, the section's tag (“drone”) or failing that its genre, is shown under the title when Bandcamp gives it).
  As in Collection and Wishlist, a search bar filters the stories read (title, artist, category; accents and case ignored,
  words in any order) and the filter button opens the **Tag** and **Location** fields, combined with the search. The missing tags (one page
  per album or track) and locations (one page per artist) are read in the background, **only when the field is used**, with
  the readers and the cache of Collection and Wishlist (see below); the status bar shows the progress, and a story whose tag or
  location is not yet read does not appear as long as the field is filled in. An **All / Releases / Suggestions** bar also filters the display (the status text gives the number of stories read and, between parentheses, how many of each kind: “42 feed item(s) (30 releases, 12 suggestions)”, or “8 of 42 …” when a filter narrows the list),
  **↻** rereads the feed and **Load more** goes down to the older stories (Ctrl+F and Esc also apply to these fields).
  The rows are the Explorer's: ▶ and click to play, context menu (right click or ⋮) to add to the queue or to a local playlist,
  to the wishlist, download, open on Bandcamp. Nothing is written to the account by the feed itself. It is read on the tab's first opening
  (not at startup), then on demand. The feed's other activities (for example other fans' purchases) appear under “Other activity”
  with their raw type, only in “All”. The recognized raw types (`df`: suggestion, seen in real responses; `nr`: new release, not seen)
  are `SUGGESTION_TYPE` and `RELEASE_TYPE` (`feed.rs`). **Undocumented endpoint** (`fan_dash_feed_updates`, the site's own): if Bandcamp changes its
  format, the status text reports the unrecognized entries; `bandoxyde feed --raw` shows the raw response (reread it before sharing it: it
  contains information about your account) to adjust the parsing (`feed.rs`).
- **Collection** and **Wishlist**: tabs visible once logged in (menu at the top left, “Log in” entry).
  - The lists are kept on disk (`~/.cache/bandoxyde/library/`, 0600 permissions): instant display at launch,
    then only the new items are fetched (pages of `PAGE_SIZE`, automatic fallback to `FALLBACK_PAGE_SIZE` if Bandcamp refuses, see `library.rs`).
  - Automatic full resynchronization after `COLLECTION_MAX_AGE_SECS` (collection) or `WISHLIST_MAX_AGE_SECS` (wishlist, which loses items
    when you buy them), see `library.rs`, or on demand with the ↻ button.
  - Search over the **whole** list, ignoring accents and case, words in any order.
  - **Filters in a popover**: the Collection / Wishlist bar only keeps the search and ↻; **Tag**, **Location** and the **artist
    order** are behind the funnel button (a dot appears on it as long as a tag or a location is active; “Clear tag and location”
    in the popover, Enter in a field closes it). The filters stay combined with the search. The Tag and Location fields
    apply `FILTER_DEBOUNCE` after the last keystroke (`collection/filters.rs`; a single refiltering, and the network read only starts then).
  - **Location filter**: “Location…” field of the popover (free text, same rules: accents/case ignored, words in
    any order, e.g. `france`, `berlin germany`), combined with the search. Bandcamp does not give the location in the lists:
    it is read from each artist's page (one request per artist, spaced by `bulk_pause` (`bandcamp/http.rs`), in the background, without a cookie), **only
    when the field is used** and only for the artists of the filtered list, then kept in `~/.cache/bandoxyde/locations.json`
    (0600 permissions, deleted at logout). As long as the read is not finished, the status bar shows “locations read: N/M artists”
    and the artists still unknown do not match.
  - **Tag filter**: “Tag…” field of the popover (same rules: accents/case ignored, words in any order, e.g. `ambient`,
    `drone field`), combined with the search and the location. Tags are not in the lists either: they are read from each
    album's page (one request per item, spaced by `bulk_pause`, in the background, without a cookie), **only when the field is used** and
    only for the items of the filtered list — so it is long the first time on a big collection (Bandcamp may
    impose pauses, see “Anti-429” in `docs/ROBUSTNESS.md`). Kept in `~/.cache/bandoxyde/tags.json` (0600 permissions, deleted at logout);
    the status bar shows “tags read: N/M”.
  - Virtualized list: only the visible rows are built; covers are only downloaded for them
    (disk cache `~/.cache/bandoxyde/covers`, in-memory textures capped by `MAX_TEXTURES` in `cover_cache.rs`).
  - Arranged **by artist**, like the local albums: one expandable row per artist (cover of their most recent item,
    number of items), their albums below. Artists are ranked by their **last purchase / wish** (most recent first),
    an artist's items from newest to oldest. A filter (search, location or tag) expands the artists kept; when
    cleared, you get back the artists you had opened. A click on an artist expands / collapses it.
  - **Artist order**: menu of the filter popover — “Last added” (the default, the artist of the last purchase / wish
    first) or “A → Z”; choice remembered separately for Collection and Wishlist (`~/.config/bandoxyde/config.json`).
  - An artist's ▶ button plays **all their albums** in a row, in the displayed order, under their name: each album comes from disk
    if it is downloaded, otherwise from Bandcamp (one request per album, at the minimum request pacing; a toast reports the loading and the
    albums that could not be read).
  - A click on an album loads the album into the player.
  - **Context menu** (right click on a row, or ⋮ button at its end), without loading the album into the player:
    - on an **album**: *Play* · *Add to the queue* (at the end of the current queue, without replacing it or interrupting playback; if the queue
      is empty, the album is loaded and played) · *Add to a local playlist…* (the same popover as the player's “+”) ·
      *Add to the wishlist* / *Remove from the wishlist* (same action as the header's ♥; greyed out for an album already in the collection;
      logged-in account required) ·
      *Download (mp3)* (into the download folder, in the background, one download at a time; an album that is already present
      is not downloaded again) · *Open on Bandcamp* (default browser);
    - on an **artist**: *Play all the albums* · *Add to the queue* (all their albums) · *Add to a local playlist…* (all their albums,
      one request per album, at the minimum request pacing) · *Download all the albums (mp3)* (batch download, see “Offline” in `README.md`) ·
      *Open on Bandcamp* (the artist's page).
    The added tracks are numbered in sequence in the Player tab; in shuffle, they join the current cycle
    at randomly drawn places.
  - **⤓ button of the bar** (Collection only): downloads **the displayed list** as mp3 — the whole collection if there is no filter,
    otherwise only the items kept by the search, the location and the tag — after confirmation (number of items), into the
    **download folder**. Same mechanism as an artist's *Download all the albums* (see “Offline” in `README.md`).
  - Logging out (interface menu or `bandoxyde logout`) deletes the cookie **and** everything the account left in cache: lists,
    tags, locations, album infos (`~/.cache/bandoxyde/albums/`, fed by the pre-download) and covers (`covers/`); the
    downloaded albums and local playlists are not touched. A background read (tags, locations, sync, album infos, covers) still in progress cannot
    rewrite an erased cache, and the offline pre-download stops as soon as you log out. If the cookie could not be deleted (locked or unreadable keyring…), the interface says so (“Logged out,
    but the cookie could not be deleted…”) and `bandoxyde logout` ends with an error instead of announcing a success: the cookie would come back
    at the next launch.
- The cookie is only sent to bandcamp.com domains (never to artists' custom domains, redirects included).
  For album pages, the best stream quality offered is kept (`BANDOXYDE_DEBUG=1` shows it).
