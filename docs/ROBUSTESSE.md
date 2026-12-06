# Performances et robustesse

Garde-fous du noyau et de l'interface, à relire avant de toucher au réseau, aux caches ou à la lecture. Vue d'ensemble : `README.md`.

- Agents HTTP partagés (pool de connexions réutilisées) avec un délai global `REQUEST_TIMEOUT` sur les pages/API (`bandcamp/http.rs`). Les flux audio n'ont **pas de plafond global** (un morceau long doit pouvoir durer) mais des timeouts de connexion (`STREAM_CONNECT_TIMEOUT`) et d'inactivité par lecture (`STREAM_IO_TIMEOUT`) : un flux bloqué échoue vite, un flux lent mais vivant réussit.
- **Anti-429** : limitation de débit côté client (intervalle minimal `MIN_REQ_INTERVAL` entre deux requêtes vers bandcamp.com) et retries automatiques sur HTTP 429/503 sur les pages, API JSON et formulaires. Après un **429**, l'appli attend au moins `RATE_LIMIT_WAIT` (davantage si `Retry-After` l'exige, plafonné à `RETRY_AFTER_MAX_429_SECS`), affiche un message dans l'interface (« Bandcamp limite les requêtes, nouvelle tentative dans N min ») et abandonne après `MAX_429_RETRIES` nouvelles tentatives. Après un 503 : `Retry-After` plafonné à `RETRY_AFTER_MAX_503_SECS`, sinon backoff 2^n, `MAX_503_RETRIES` tentatives max. Pendant une pause, **toutes** les requêtes bandcamp.com sont suspendues : Bandcamp limite aussi le volume (≈100 pages HTML d'affilée avant 429, mesuré), cette pause laisse le compteur se remplir au lieu d'enchaîner les échecs. Le pré-téléchargement hors-ligne (arrière-plan, après synchro) est allégé et espacé (`DEFAULT_PREFETCH_MAX` éléments par liste, pause `bulk_pause` entre chaque, voir `library.rs`) pour ne pas saturer.
- **Le thread audio ne fait jamais de réseau ni de lecture de fichier.** Cliquer une piste dont les octets ne sont pas déjà en mémoire
  (pré-téléchargés) lance son chargement dans un fil à part (`src/requests.rs`, testé sans carte son) : pause, volume, arrêt et déplacement
  restent réactifs pendant le chargement, y compris pendant une attente « Bandcamp limite les requêtes ». La lecture en cours continue
  jusqu'à ce que la nouvelle piste soit prête ; une nouvelle demande, un arrêt ou une nouvelle file abandonnent la demande en attente (son
  résultat, à son arrivée, est ignoré). Les pistes locales (même sur un NAS) passent par le même chargement : une piste locale non
  pré-téléchargée démarre donc avec un très court délai.
- Si le téléchargement d'une piste échoue (URL signée expirée…), la lecture en cours n'est pas interrompue. Si l'album est téléchargé, la piste est lue depuis le disque ; sinon l'appli relit la page
  d'origine de la piste (une seule fois) pour obtenir une adresse fraîche, avec ton cookie si tu es connecté. Si cela échoue aussi, la
  piste est **sautée** (signalée) et la suivante est essayée : le saut fonctionne dans tous les modes (normal, aléatoire, répétition).
- Infos d'album mises en cache sur disque (`~/.cache/bandoxyde/albums/`, fraîcheur `FRESH_SECS` dans `infocache.rs`, entrées périmées rafraîchies en arrière-plan ; au plus `MAX_BACKGROUND_LOADS` chargements à la fois, les autres sont abandonnés) : en lecture de playlist, l'en-tête reprend les infos de l'album de la piste **instantanément** dès la deuxième lecture.
- La piste suivante est pré-téléchargée en arrière-plan (`MAX_PREFETCH_TRIES` tentatives max par piste dans `player/prefetch.rs`, un seul téléchargement à la fois par piste). Les octets
  sont repérés par l'**identité de la piste** (son flux ou son fichier), jamais par sa position dans la file : changer d'album ne peut donc pas
  faire jouer la piste d'un autre album. Les infos d'album des pistes à venir sont pré-chargées dans le même cache, sans bloquer l'interface.
  Demander une piste que le pré-téléchargement est en train de charger **attend ce téléchargement** (au plus `PREFETCH_WAIT`) au lieu d'en
  lancer un second ; un fil de pré-téléchargement qui panique lève quand même sa réservation. **Répéter le morceau** et un clic sur la ligne
  jouée relancent la piste depuis la mémoire, sans la retélécharger.
- **Lecture gapless** : à moins de `GAPLESS_AHEAD_SECS` (`player/playback.rs`) de la fin d'une piste, la suivante (déjà pré-téléchargée) est ajoutée à la suite dans le même sink rodio — aucun blanc entre les pistes quand leur format est identique à la sortie (cas général : mp3 44,1 kHz stéréo). Sinon (fréquence/canaux différents), repli sur le remplacement de sink habituel. Désactivable avec la variable d'environnement `BANDOXYDE_NOGAPLESS=1`.
- Lecture d'une playlist locale : les pages de ses entrées sont rechargées en parallèle borné (`LOAD_THREADS` threads, `offline_playlists/resolve.rs`).
- Caches disque plafonnés : pochettes `MAX_COVER_FILES` fichiers dans `covers.rs` (éviction des **moins récemment utilisées** : chaque lecture depuis le cache rafraîchit la date du fichier), infos d'album `MAX_ENTRIES` dans `infocache.rs` (éviction des plus anciennes). Le ménage ne se fait que toutes les `EVICT_EVERY` écritures, valeur de `fsutil.rs` (et à la première de chaque lancement) : le plafond peut être dépassé de `EVICT_EVERY − 1` fichiers au plus entre deux ménages. Textures en mémoire : `MAX_TEXTURES`.
- Écritures atomiques (tmp unique + rename) en 0600 ; celles des données de la personne (playlists, index des téléchargements, réglages) sont en plus durables (`fsync`), et un `index.json` ou un `config.json` illisible est mis de côté (`<nom>.corrupt-<date>`) avant d'être réécrit, au lieu d'être écrasé (les playlists locales illisibles ne sont jamais réécrites : erreur affichée) ; les pochettes ne sont mises en cache que si les octets ressemblent à une image (magic JPEG/PNG/GIF/WebP), et une pochette en échec peut être réessayée plus tard. Un fil de téléchargement de pochettes qui paniquerait malgré tout (`catch_unwind` autour de `covers::fetch`, dans `cover_cache.rs`) rend un échec ordinaire : il ne meurt pas et la ligne ne reste pas « en chargement ».
- **Adresses distantes en https seulement** (`is_https`, `bandcamp/http.rs`) : une page d'artiste ne peut pas imposer un flux `http://`, une adresse
  du réseau local ou un autre schéma. Un flux qui n'est pas en https est écarté à l'analyse (le morceau est traité comme « sans flux », la
  meilleure qualité en https est retenue), `download` refuse le reste, et les adresses des listes du compte (`Item.url`) comme l'entrée
  « Ouvrir sur Bandcamp » des menus n'acceptent que du https. **Pochettes locales** (`file://`, albums téléchargés) : lues seulement dans les
  dossiers de téléchargement connus (liens symboliques résolus), fichiers ordinaires de moins de `MAX_COVER_BYTES` (`covers.rs`) qui
  ressemblent à une image : un `album.json` modifié (dossier partagé, NAS) ne peut pas faire lire un autre fichier. Les pochettes distantes sont
  lues avec le même plafond (`bandcamp::download_capped`), pas avec celui d'un flux audio. **Pistes locales** : mêmes gardes (`fsutil::read_file_in` : dossiers
  de téléchargement connus, liens symboliques résolus, fichier ordinaire, jamais un tube ni `/dev/zero`), avec pour plafond `MAX_DOWNLOAD_BYTES`
  (un mp3 téléchargé doit rester lisible) ; l'`album.json` lui-même est lu avec un plafond (`MAX_ALBUM_JSON_BYTES`, `offline/paths.rs`).
- Redirections HTTP suivies à la main (le cookie n'est jamais envoyé hors de bandcamp.com) ; une adresse de redirection relative (`/x`, `x`, `//hote/x`) est résolue par rapport à la page d'origine.
- Un cache disque illisible ou édité à la main ne fait jamais planter l'appli (repli propre).
- Release : `lto`, `strip`, `opt-level = 3`, `codegen-units = 1`.
