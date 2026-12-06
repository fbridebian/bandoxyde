# Interface : détail des onglets

Détail de chaque onglet de l'interface GTK. Vue d'ensemble, raccourcis et téléchargements hors ligne : `README.md`.

- **Lecteur** : infos de l'album (pochette, titre, artiste, date de sortie, nombre de pistes et durée, tags, lien vers la page
  Bandcamp, bloc « À propos » repliable avec les crédits) puis file d'attente. Il n'y a pas de champ d'URL dans l'interface : un album se
  lance depuis un autre onglet (Collection, Souhaits, Playlists, Téléchargés, Explorer) ou avec la recherche de l'en-tête ; tant que la liste est
  vide (ou que la recherche dans la file ne trouve rien), la page l'indique. Une adresse Bandcamp se lance en CLI (`bandoxyde <url>`).
  Champ de recherche au-dessus de la file (filtre les lignes, insensible à la casse et aux accents). À sa droite : « Enregistrer la file comme
  playlist locale » (même popover que le « + » de l'en-tête ; une entrée par album de la file, sans doublon) et « Vider la file » (arrête la lecture).
  La piste en cours est surlignée et la liste défile pour la garder visible.
  Boutons dans l'en-tête, dans cet ordre : « ♥ » (ajouter l'album ou le morceau aux **souhaits Bandcamp**, ou l'en **retirer** en
  recliquant dessus ; compte connecté requis — voir ci-dessous), « + » (ajouter l'album à une playlist locale), téléchargement mp3
  (dans le dossier de téléchargement, voir « Hors ligne » du `README.md` ; une fois l'album téléchargé, le bouton devient une coche
  en couleur d'accent et son info-bulle indique le dossier). Le **nom de l'artiste est cliquable** : cela ouvre
  l'onglet Explorer avec la liste de ses albums.
  Tout est facultatif : un champ absent de la page est simplement omis. La pochette est aussi affichée dans la barre du bas
  et transmise à MPRIS (applet du bureau).
  - **Ajout aux souhaits (♥)** : l'appli relit la page avec ta session (elle porte les identifiants de l'élément et un jeton « crumb »),
    puis envoie la même requête que le bouton cœur du site (`POST https://bandcamp.com/collect_item_cb`). Si l'élément est déjà dans
    tes souhaits ou ta collection (listes de l'appli), rien n'est envoyé ; sinon un message confirme l'ajout et l'onglet Souhaits se
    met à jour. Ce point d'accès **n'est pas documenté officiellement** : il peut changer. En cas d'échec, le message affiche la
    réponse de Bandcamp (début du corps) ; les pages sur un **domaine personnalisé** d'artiste ne sont pas gérées (le cookie n'y est
    jamais envoyé).
  - **Retrait des souhaits (♥ plein)** : si l'album est déjà dans tes souhaits, le ♥ s'affiche plein (couleur d'accent) et un clic l'en
    retire (`POST https://bandcamp.com/uncollect_item_cb`, avec son propre crumb lu dans la page). L'élément disparaît aussitôt de
    l'onglet Souhaits et du cache disque. Même réserve : point d'accès non documenté.
  - **Album déjà possédé** : si l'album affiché est dans ta collection (et pas dans tes souhaits), le ♥ n'apparaît pas (les souhaits
    servent à lister des albums à acheter) ; une icône non cliquable, celle de l'onglet Collection, prend sa place, avec l'info-bulle
    « Déjà dans ta collection ». Elle suit le chargement de la collection (qui peut arriver après l'album).
- **Playlists** : **toutes** les playlists dans une même liste, **locales** d'abord (sans connexion), puis celles du compte **privées et
  publiques** (visibles une fois connecté ; badge « privée »/« publique », « Charger plus » pour la pagination). Un **sélecteur « Toutes | Locales | En ligne »** (sous la recherche) choisit les sources affichées ; le choix est
  mémorisé dans `config.json`. Sans compte connecté, la liste montre les playlists locales et un bouton « Se connecter ».
  La recherche porte sur le nom des playlists des sources affichées.
  Chaque playlist **se déplie** (flèche) : une playlist du compte liste ses pistes (titre, artiste, durée, pochette), lues sur la page de la
  playlist au premier dépliage seulement, puis gardées jusqu'au rechargement de la liste ; en cas d'échec, un clic sur la ligne d'erreur réessaie.
  Une playlist locale liste ses entrées avec pochette (celle de sa première entrée pour la playlist) ; les playlists ouvertes le restent
  après une modification.
  Le bouton ⤓ d'une playlist (locale ou du compte) **télécharge les albums de ses pistes** (voir « Hors ligne » du `README.md`).
  Boutons d'une **playlist locale** : ⤓ (télécharger ses albums), 🗑 (la supprimer), ✏ (la renommer), ↑/↓ (la déplacer d'un cran) ; sur une
  de ses **entrées** : 🗑 (la retirer), ↑/↓ (la déplacer). Le bouton « + » de la barre du haut **crée une playlist locale** (champ dans un
  popover). En CLI : `local move <nom> <url|n°> <haut|bas>` et `local move-pl <nom> <haut|bas>`. Pour ajouter quelque chose : bouton « + » dans
  l'en-tête de l'album chargé (ajoute l'**album**) ou « + » dans la barre du bas (ajoute le **morceau** en cours) → popover pour choisir la
  playlist ou en créer une. Stockage : `~/.config/bandoxyde/local_playlists.json` (droits 0600). Les entrées sont des URL de pages
  Bandcamp : à la lecture, chaque page est rechargée (les URL de flux signées expirent), la piste garde son album d'origine pour l'en-tête.
  Un clic sur une playlist (ou sur l'une de ses pistes ou entrées) charge la playlist dans le lecteur : l'en-tête affiche d'abord la playlist (pochette,
  titre, nombre de pistes, durée), puis **dès qu'une piste démarre, il reprend les infos complètes
  de son album** (pochette, date de sortie, tags, « À propos », crédits, lien Bandcamp) — les mêmes
  qu'en lecture d'album direct ; la file d'attente reste celle de la playlist. La barre du bas
  montre la pochette propre à chaque piste et « artiste — album » du morceau en cours, et la
  pochette de la piste est aussi envoyée à MPRIS.
- **Téléchargés** : sans connexion. Les albums téléchargés par l'appli (dossier configuré et dossier par défaut), rangés **par artiste** :
  une ligne dépliable par artiste (albums, pistes et **place prise sur le disque**), ses albums dessous (pistes et taille). Un clic sur un album
  le charge depuis le disque et le lit, sans réseau ; le bouton ▶ d'un artiste lit **tous ses albums téléchargés** à la suite. Chaque artiste
  affiche la **pochette de son premier album** (`cover.jpg` du dossier), chaque album la sienne (chargée au premier dépliage de l'artiste).
  Seuls les albums des deux dossiers connus de l'appli sont listés.
  - En tête de page : le **dossier de téléchargement** (chemin courant ; 📂 l'ouvre dans le gestionnaire de fichiers, « Changer… » ouvre le même
    sélecteur que l'entrée du menu principal), puis un champ de filtre (artistes et titres ; accents/casse ignorés, mots dans n'importe quel ordre ;
    il déplie les artistes trouvés) et l'**ordre des artistes** : « A → Z » ou « Dernier téléchargé » (l'artiste dont un album a été téléchargé le
    plus récemment d'abord, ses albums du plus récent au plus ancien). Le choix est mémorisé dans `config.json` (`local_sort_recent`).
  - La ligne d'état donne les totaux (« 12 artistes · 34 albums · 412 pistes · 3,2 Go ») ; avec un filtre, le nombre d'albums retenus et leur taille.
  - **Menu d'une ligne** (clic droit, ou bouton ⋮ ; la ligne ne garde que ▶ et ⋮) : *Lire* · *Ajouter à la file* (lus depuis le disque) ·
    *Ajouter à une playlist locale…* · *Ouvrir le dossier* · *Ouvrir sur Bandcamp* (adresse de la page, d'après l'index des téléchargements) ·
    *Supprimer du disque…* (album ou, sur un artiste, tous ses albums, après confirmation : mêmes garde-fous que ci-dessous, dossier de l'artiste retiré
    s'il est alors vide, un album refusé ou en échec n'empêche pas les autres et le bilan l'indique). Sur un album, la suppression est refusée si le
    dossier n'est pas dans un des dossiers de téléchargement connus ou n'a pas d'`album.json`.
  - Un album **téléchargé en partie** (certaines pistes en échec) porte la pastille **Incomplet** et affiche « 7 pistes sur 9 » ; son menu propose
    *Retélécharger* (après confirmation, comme tout retéléchargement). Le nombre de pistes attendu est enregistré dans l'index (`expected`) : un album
    téléchargé avant l'ajout de ce champ n'est jamais signalé.
  Les playlists locales ne sont pas dans cet onglet : elles se trouvent dans l'onglet **Playlists**.
- **Explorer** (sans connexion) : la **recherche globale Bandcamp** est le champ de la barre d'en-tête, visible depuis tous les onglets (albums, morceaux, artistes ;
  dès qu'on y saisit quelque chose, l'onglet Explorer passe au premier plan ; champ vidé = retour au discover ; la page n'a plus de champ de recherche propre ;
  les résultats (albums, morceaux **et artistes**) ont le même **menu contextuel** que Collection / Souhaits (clic droit ou bouton ⋮ : lire, ajouter à la file, playlist locale, ajouter aux / retirer des souhaits, télécharger, ouvrir sur Bandcamp ; sur un artiste, les actions portent sur tous ses albums, cherchés sur Bandcamp au moment du choix) ;
  chaque ligne a un bouton **▶** comme dans Collection / Souhaits (sur un artiste : lit tous ses albums, après lecture de la liste de ses sorties) ;
  une barre **Tout / Artistes / Albums / Morceaux** filtre la recherche (le genre est demandé au serveur ; dans la vue d'un artiste, filtre local
  Tout / Albums / Morceaux) ;
  un bouton **⤓** (tout à droite de la ligne Tout / Artistes / Albums / Morceaux en recherche ; de la ligne Tag / Lieu / ↻ en discover) télécharge en mp3 les albums et morceaux affichés (filtre Tout / Albums / Morceaux
  compris, artistes exclus : leurs albums se téléchargent par le menu de leur ligne), avec la même confirmation, le même bandeau et le même
  bilan que les autres téléchargements en lot (voir « Hors ligne » du `README.md`) ;
  debounce `SEARCH_DEBOUNCE` (`wiring/explorer.rs`) ; **un clic sur un artiste affiche la liste de ses sorties** (albums + singles, grille `#music-grid`
  de sa page `/music`, ou repli par recherche filtrée sur le nom du band si la page redirige)) ;
  sinon discover avec filtres
  tri (nouveautés, best-sellers) / tag(s) (champ libre : un genre s'y saisit comme un tag) / **lieu** / **période** et « Charger plus ».
  Le discover utilise l'API de la page bandcamp.com/discover (`discover_web`, pagination par curseur), avec
  l'ancienne API (`discover/2/get`) en repli si elle échoue. Dans l'interface, il n'y a pas de menu de genre : les tags (genres compris) se saisissent dans le champ « Tags : ambient, drone… »
  (plusieurs séparés par des virgules, ex. `dark ambient, drone`) ; le client terminal garde l'argument `[genre]`, envoyé avec les tags.
  **Lieu** : en tapant une ville dans le champ « Lieu… », des suggestions apparaissent (recherche de lieux de
  Bandcamp) ; en choisir une filtre **côté serveur** par son identifiant GeoNames. Entrée sans choix de suggestion
  filtre sur le texte, côté client (champ `location` de chaque résultat). Sans `discover_web`, le filtre par
  suggestion n'est pas disponible (l'ancienne API ne sait pas filtrer par lieu) : une erreur s'affiche.
  **Période** : filtrée côté client sur la date de sortie de chaque résultat ; quand un filtre côté client est
  actif, l'appli balaie automatiquement jusqu'à `MAX_AUTO_PAGES` pages (`explorer/mod.rs`) pour afficher des résultats significatifs.
  Le **nom de l'artiste est cliquable dans l'en-tête du lecteur** : cela ouvre l'onglet Explorer avec la liste
  de ses albums. Un clic sur un résultat le charge dans le lecteur (hors ligne s'il a déjà été téléchargé).
- **Flux** (connexion requise, lecture seule) : l'équivalent de la page « Flux » du site, dans l'ordre où Bandcamp le donne : les **nouvelles sorties**
  des artistes et labels que tu suis et les **suggestions** (« suggéré dans la catégorie … » : la catégorie, le tag de la rubrique (« drone ») ou à défaut son genre, est indiquée sous le titre quand Bandcamp la donne).
  Comme dans Collection et Souhaits, une barre de recherche filtre les histoires lues (titre, artiste, catégorie ; accents et casse ignorés,
  mots dans n'importe quel ordre) et le bouton de filtres ouvre les champs **Tag** et **Lieu**, combinés avec la recherche. Les tags (une page
  par album ou morceau) et les lieux (une page par artiste) manquants sont lus en arrière-plan, **seulement quand le champ est utilisé**, avec
  les lecteurs et le cache de Collection et Souhaits (voir plus bas) ; la barre d'état indique l'avancement, et une histoire dont le tag ou le
  lieu n'est pas encore lu n'apparaît pas tant que le champ est rempli. Une barre **Tout / Sorties / Suggestions** filtre aussi l'affichage,
  **↻** relit le flux et **Charger plus** descend vers les histoires plus anciennes (Ctrl+F et Échap valent aussi pour ces champs).
  Les lignes sont celles de l'Explorer : ▶ et clic pour lire, menu contextuel (clic droit ou ⋮) pour ajouter à la file ou à une playlist locale,
  aux souhaits, télécharger, ouvrir sur Bandcamp. Rien n'est écrit sur le compte par le flux lui-même. Il est lu à la première ouverture de l'onglet
  (pas au démarrage), puis à la demande. Les autres activités du flux (par exemple les achats d'autres fans) apparaissent sous « Autre activité »
  avec leur type brut, seulement dans « Tout ». Les types bruts reconnus (`df` : suggestion, vu dans les réponses réelles ; `nr` : nouvelle sortie, non vu)
  sont `SUGGESTION_TYPE` et `RELEASE_TYPE` (`feed.rs`). **Point d'accès non documenté** (`fan_dash_feed_updates`, celui du site) : si Bandcamp en change le
  format, le texte d'état signale les entrées non reconnues ; `bandoxyde feed --raw` affiche la réponse brute (relis-la avant de la partager : elle
  contient des informations de ton compte) pour ajuster l'analyse (`feed.rs`).
- **Collection** et **Souhaits** : onglets visibles une fois connecté (menu en haut à gauche, entrée « Se connecter »).
  - Les listes sont gardées sur disque (`~/.cache/bandoxyde/library/`, droits 0600) : affichage instantané au lancement,
    puis seules les nouveautés sont récupérées (pages de `PAGE_SIZE`, repli automatique sur `FALLBACK_PAGE_SIZE` si Bandcamp refuse, voir `library.rs`).
  - Resynchronisation complète automatique après `COLLECTION_MAX_AGE_SECS` (collection) ou `WISHLIST_MAX_AGE_SECS` (souhaits, qui perdent des éléments
    quand on achète), voir `library.rs`, ou à la demande avec le bouton ↻.
  - Recherche sur **toute** la liste, sans tenir compte des accents ni de la casse, mots dans n'importe quel ordre.
  - **Filtres dans un popover** : la barre de Collection / Souhaits ne garde que la recherche et ↻ ; **Tag**, **Lieu** et l'**ordre des
    artistes** sont derrière le bouton entonnoir (un point s'affiche dessus tant qu'un tag ou un lieu est actif ; « Effacer tag et lieu »
    dans le popover, Entrée dans un champ le referme). Les filtres restent combinés avec la recherche. Les champs Tag et Lieu
    s'appliquent `FILTER_DEBOUNCE` après la dernière frappe (`collection/filters.rs` ; un seul refiltrage, et la lecture réseau ne démarre qu'à ce moment-là).
  - **Filtre par lieu** : champ « Lieu… » du popover (texte libre, mêmes règles : accents/casse ignorés, mots dans
    n'importe quel ordre, ex. `france`, `berlin germany`), combiné avec la recherche. Bandcamp ne donne pas le lieu dans les listes :
    il est lu sur la page de chaque artiste (une requête par artiste, espacées de `bulk_pause` (`bandcamp/http.rs`), en arrière-plan, sans cookie), **seulement
    quand le champ est utilisé** et uniquement pour les artistes de la liste filtrée, puis gardé dans `~/.cache/bandoxyde/locations.json`
    (droits 0600, supprimé à la déconnexion). Tant que la lecture n'est pas finie, la barre d'état indique « lieux lus : N/M artistes »
    et les artistes encore inconnus ne correspondent pas.
  - **Filtre par tag** : champ « Tag… » du popover (mêmes règles : accents/casse ignorés, mots dans n'importe quel ordre, ex. `ambient`,
    `drone field`), combiné avec la recherche et le lieu. Les tags ne sont pas non plus dans les listes : ils sont lus sur la page de
    chaque album (une requête par élément, espacées de `bulk_pause`, en arrière-plan, sans cookie), **seulement quand le champ est utilisé** et
    uniquement pour les éléments de la liste filtrée — c'est donc long la première fois sur une grosse collection (Bandcamp peut
    imposer des pauses, voir « Anti-429 » de `docs/ROBUSTESSE.md`). Gardés dans `~/.cache/bandoxyde/tags.json` (droits 0600, supprimé à la déconnexion) ;
    la barre d'état indique « tags lus : N/M ».
  - Liste virtualisée : seules les lignes visibles sont construites ; les pochettes ne se téléchargent que pour elles
    (cache disque `~/.cache/bandoxyde/covers`, textures en mémoire plafonnées par `MAX_TEXTURES` dans `cover_cache.rs`).
  - Rangés **par artiste**, comme les albums locaux : une ligne dépliable par artiste (pochette de son élément le plus récent,
    nombre d'éléments), ses albums dessous. Les artistes sont classés par leur **dernier achat / souhait** (le plus récent en tête),
    les éléments d'un artiste du plus récent au plus ancien. Un filtre (recherche, lieu ou tag) déplie les artistes retenus ; en
    l'effaçant, on retrouve les artistes que tu avais ouverts. Un clic sur un artiste le (dé)plie.
  - **Ordre des artistes** : menu du popover de filtres — « Dernier ajout » (par défaut, l'artiste du dernier achat / souhait
    en tête) ou « A → Z » ; choix mémorisé séparément pour Collection et Souhaits (`~/.config/bandoxyde/config.json`).
  - Le bouton ▶ d'un artiste lit **tous ses albums** à la suite, dans l'ordre affiché, sous son nom : chaque album vient du disque
    s'il est téléchargé, sinon de Bandcamp (une requête par album, à la cadence minimale des requêtes ; un toast signale le chargement et les
    albums qui n'ont pas pu être lus).
  - Un clic sur un album charge l'album dans le lecteur.
  - **Menu contextuel** (clic droit sur une ligne, ou bouton ⋮ à son extrémité), sans charger l'album dans le lecteur :
    - sur un **album** : *Lire* · *Ajouter à la file* (à la fin de la file en cours, sans la remplacer ni interrompre la lecture ; si la file
      est vide, l'album est chargé et lu) · *Ajouter à une playlist locale…* (le même popover que le « + » du lecteur) ·
      *Ajouter aux souhaits* / *Retirer des souhaits* (même action que le ♥ de l'en-tête ; grisé pour un album déjà dans la collection ;
      compte connecté requis) ·
      *Télécharger (mp3)* (dans le dossier de téléchargement, en arrière-plan, un seul téléchargement à la fois ; un album déjà présent
      n'est pas retéléchargé) · *Ouvrir sur Bandcamp* (navigateur par défaut) ;
    - sur un **artiste** : *Lire tous les albums* · *Ajouter à la file* (tous ses albums) · *Ajouter à une playlist locale…* (tous ses albums,
      une requête par album, à la cadence minimale des requêtes) · *Télécharger tous les albums (mp3)* (téléchargement en lot, voir « Hors ligne » du `README.md`) ·
      *Ouvrir sur Bandcamp* (page de l'artiste).
    Les pistes ajoutées sont numérotées à la suite dans l'onglet Lecteur ; en lecture aléatoire, elles rejoignent le cycle en cours
    à des places tirées au hasard.
  - **Bouton ⤓ de la barre** (Collection uniquement) : télécharge en mp3 **la liste affichée** — toute la collection si aucun filtre,
    sinon seulement les éléments retenus par la recherche, le lieu et le tag — après confirmation (nombre d'éléments), dans le
    **dossier de téléchargement**. Même mécanisme que *Télécharger tous les albums* d'un artiste (voir « Hors ligne » du `README.md`).
  - La déconnexion (menu de l'interface ou `bandoxyde logout`) supprime le cookie **et** tout ce que le compte a laissé en cache : listes,
    tags, lieux, infos d'album (`~/.cache/bandoxyde/albums/`, alimentées par le pré-téléchargement) et pochettes (`covers/`) ; les
    albums téléchargés et les playlists locales ne sont pas touchés. Une lecture de fond (tags, lieux, synchro, infos d'album, pochettes) encore en cours ne peut pas
    réécrire un cache effacé, et le pré-téléchargement hors ligne s'arrête dès la déconnexion. Si le cookie n'a pas pu être supprimé (trousseau verrouillé ou illisible…), l'interface l'indique (« Déconnecté,
    mais le cookie n'a pas pu être supprimé… ») et `bandoxyde logout` se termine en erreur au lieu d'annoncer un succès : le cookie reviendrait
    au prochain lancement.
- Le cookie n'est envoyé qu'aux domaines bandcamp.com (jamais aux domaines personnels d'artistes, redirections comprises).
  Pour les pages d'album, la meilleure qualité de flux proposée est retenue (`BANDOXYDE_DEBUG=1` l'affiche).
