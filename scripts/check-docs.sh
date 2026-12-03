#!/usr/bin/env bash
# Cohérence documentation ↔ code, SANS compiler (quelques secondes, aucune dépendance au-delà de bash, grep et sed).
#
#   bash scripts/check-docs.sh
#
# Vérifie :
#   1. chaque nom en MAJUSCULES cité entre accents graves dans la doc existe dans le code (`const`, `static` ou variable d'environnement) ;
#   2. chaque module `.rs` est cité dans `ARCHITECTURE.md` ;
#   3. les sous-commandes de `USAGE` (src/main.rs) et celles du README sont les mêmes ;
#   4. aucun vouvoiement dans le code ni la doc (tout le projet tutoie) ;
#   5. (avertissement seulement) aucun fichier `.rs` ne dépasse MAX_RS_LINES lignes (hors `tests.rs`) : un fichier trop long se découpe.
# Code de sortie 0 : tout est d'accord ; 1 : au moins un écart (affiché). Les avertissements « ⚠ » ne changent pas le code de sortie.
set -u
cd "$(dirname "$0")/.." || exit 2

DOCS=(README.md CLAUDE.md ARCHITECTURE.md THREADS.md)
[ -d docs ] && DOCS+=(docs/*.md)
status=0
problem() {
  echo "✗ $1"
  status=1
}

# Mots en majuscules qui ne sont pas des constantes du projet (méthodes HTTP, formats, noms de fichiers…).
IGNORED=" GET POST HEAD JSON HTML URL HTTP HTTPS TODO README LICENSE PATH "

# Seuil de l'avertissement de la section 5 (lignes par fichier `.rs`). Valeur citée nulle part ailleurs : voir CLAUDE.md, « Conventions ».
MAX_RS_LINES=600

# 1. Constantes citées ------------------------------------------------------------------------------------------------------------
names=$(grep -ohE '`[A-Z][A-Z0-9_]{3,}`' "${DOCS[@]}" | tr -d '`' | sort -u)
for n in $names; do
  case "$IGNORED" in *" $n "*) continue ;; esac
  if grep -rqE "(const|static)( mut)? $n\b" src; then continue; fi
  if grep -rqF "\"$n\"" src; then continue; fi # variable d'environnement (`BANDOXYDE_DEBUG`…)
  problem "« $n » est cité dans la doc mais n'existe pas dans src/ (constante renommée ou supprimée ?)"
done

# 2. Modules cités dans ARCHITECTURE.md ---------------------------------------------------------------------------------------------
while IFS= read -r f; do
  base=$(basename "$f")
  case "$base" in mod.rs | tests.rs) continue ;; esac
  stem=${base%.rs}
  if ! grep -qE "\`([^\`]*/)?$stem(\.rs|/)" ARCHITECTURE.md; then
    problem "$f n'est pas décrit dans ARCHITECTURE.md (ajoute-le, voir la règle en tête de ce fichier)"
  fi
done < <(find src -name '*.rs' | sort)

# 3. Sous-commandes du client terminal ---------------------------------------------------------------------------------------------
usage=$(sed -n '/^const USAGE/,/";$/p' src/main.rs | grep -oE '^  bandoxyde [a-z][a-z-]*( |$)' | awk '{print $2}' | sort -u)
readme=$(grep -oE '^    bandoxyde [a-z][a-z-]*( |$)' README.md | awk '{print $2}' | sort -u)
for c in $usage; do
  echo "$readme" | grep -qx "$c" || problem "la sous-commande « $c » est dans USAGE (src/main.rs) mais pas dans la liste du README"
done
for c in $readme; do
  echo "$usage" | grep -qx "$c" || problem "la sous-commande « $c » est dans le README mais pas dans USAGE (src/main.rs)"
done

# 4. Tutoiement ----------------------------------------------------------------------------------------------------------------------
if hits=$(grep -rnwE '(tapez|choisissez|saisissez|cliquez|utilisez|entrez|vérifiez|relancez|collez|copiez|appuyez|sélectionnez|votre|vos|vous)' \
  src "${DOCS[@]}" scripts 2>/dev/null | grep -v 'scripts/check-docs.sh'); then
  echo "$hits" | while IFS= read -r l; do echo "✗ vouvoiement : $l"; done
  status=1
fi

# 5. Taille des fichiers (avertissement : n'échoue pas) ---------------------------------------------------------------------------
while IFS= read -r f; do
  lines=$(wc -l <"$f")
  if [ "$lines" -gt "$MAX_RS_LINES" ]; then
    echo "⚠ $f fait $lines lignes (plus de $MAX_RS_LINES) : à découper en sous-modules (voir CLAUDE.md, « Conventions »)"
  fi
done < <(find src -name '*.rs' -not -name tests.rs | sort)

[ "$status" -eq 0 ] && echo "OK : la doc et le code sont d'accord."
exit "$status"
