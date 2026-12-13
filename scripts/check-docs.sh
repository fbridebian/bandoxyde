#!/usr/bin/env bash
# Documentation ↔ code consistency, WITHOUT compiling (a few seconds, no dependency beyond bash, grep and sed).
#
#   bash scripts/check-docs.sh
#
# Checks:
#   1. every UPPERCASE name quoted between backticks in the docs exists in the code (`const`, `static` or environment variable);
#   2. every `.rs` module is cited in `ARCHITECTURE.md`;
#   3. the subcommands of `USAGE` (src/main.rs) and those of the README are the same;
#   4. no French left in the code or the docs (the whole project is in English);
#   5. (warning only) no `.rs` file exceeds MAX_RS_LINES lines (excluding `tests.rs`): a file that is too long gets split.
# Exit code 0: everything agrees; 1: at least one discrepancy (printed). The “⚠” warnings do not change the exit code.
set -u
cd "$(dirname "$0")/.." || exit 2

DOCS=(README.md CLAUDE.md ARCHITECTURE.md THREADS.md)
[ -d docs ] && DOCS+=(docs/*.md)
status=0
problem() {
  echo "✗ $1"
  status=1
}

# Uppercase words that are not project constants (HTTP methods, formats, file names…).
IGNORED=" GET POST HEAD JSON HTML URL HTTP HTTPS TODO README LICENSE PATH NAME "

# Threshold of the section 5 warning (lines per `.rs` file). Value quoted nowhere else: see CLAUDE.md, “Conventions”.
MAX_RS_LINES=600

# 1. Quoted constants ------------------------------------------------------------------------------------------------------------
names=$(grep -ohE '`[A-Z][A-Z0-9_]{3,}`' "${DOCS[@]}" | tr -d '`' | sort -u)
for n in $names; do
  case "$IGNORED" in *" $n "*) continue ;; esac
  if grep -rqE "(const|static)( mut)? $n\b" src; then continue; fi
  if grep -rqF "\"$n\"" src; then continue; fi # environment variable (`BANDOXYDE_DEBUG`…)
  problem "“$n” is quoted in the docs but does not exist in src/ (constant renamed or removed?)"
done

# 2. Modules cited in ARCHITECTURE.md ---------------------------------------------------------------------------------------------
while IFS= read -r f; do
  base=$(basename "$f")
  case "$base" in mod.rs | tests.rs) continue ;; esac
  stem=${base%.rs}
  if ! grep -qE "\`([^\`]*/)?$stem(\.rs|/)" ARCHITECTURE.md; then
    problem "$f is not described in ARCHITECTURE.md (add it, see the rule at the top of that file)"
  fi
done < <(find src -name '*.rs' | sort)

# 3. Subcommands of the terminal client ---------------------------------------------------------------------------------------------
usage=$(sed -n '/^const USAGE/,/";$/p' src/main.rs | grep -oE '^  bandoxyde [a-z][a-z-]*( |$)' | awk '{print $2}' | sort -u)
readme=$(grep -oE '^    bandoxyde [a-z][a-z-]*( |$)' README.md | awk '{print $2}' | sort -u)
for c in $usage; do
  echo "$readme" | grep -qx "$c" || problem "subcommand “$c” is in USAGE (src/main.rs) but not in the README list"
done
for c in $readme; do
  echo "$usage" | grep -qx "$c" || problem "subcommand “$c” is in the README but not in USAGE (src/main.rs)"
done

# 4. Language: no French left ---------------------------------------------------------------------------------------------------------
if hits=$(grep -rnwE '(les|des|une|est|pour|dans|avec|sont|nous|vous|cette|aussi|mais|donc|chaque|tapez|cliquez|utilisez|votre|vos|donne|donnent|voir|droits|reste|bilan|lus|ecriture|fichier|fichiers|dossier|dossiers|erreur|erreurs|beaucoup|relu|sortie|contenu|initiale|du|aux|qui|que|sur|pas|elle|ils|ces|ses|alors|ainsi|depuis|chez|leurs)' \
  src "${DOCS[@]}" scripts data 2>/dev/null | grep -v 'scripts/check-docs.sh'); then
  echo "$hits" | while IFS= read -r l; do echo "✗ French text: $l"; done
  status=1
fi
# French contraction (an article or a pronoun glued to the next word with an apostrophe) in a comment, or in a document. The same text
# in a string of the code can be test data (a title with accents, for instance): only the comments are looked at there.
contraction="\\b(l|d|qu|j|n|s|c|m|t)'[a-zàâçéèêëîïôûù]"
if hits=$({ grep -rnE "(//|^[[:space:]]*#).*${contraction}" src scripts data 2>/dev/null; grep -nE "${contraction}" "${DOCS[@]}"; } | grep -v 'scripts/check-docs.sh'); then
  echo "$hits" | while IFS= read -r l; do echo "✗ French contraction: $l"; done
  status=1
fi
# French typography in a comment (a space before a colon or a semicolon): English writes “word: word”.
if hits=$(grep -rnE '^[[:space:]]*//[!/]?.*[[:alnum:]`)] [:;]([[:space:]]|$)' src); then
  echo "$hits" | while IFS= read -r l; do echo "✗ French spacing before a colon or semicolon: $l"; done
  status=1
fi

# 5. File size (warning: does not fail) ---------------------------------------------------------------------------------------
while IFS= read -r f; do
  lines=$(wc -l <"$f")
  if [ "$lines" -gt "$MAX_RS_LINES" ]; then
    echo "⚠ $f is $lines lines long (more than $MAX_RS_LINES): to be split into submodules (see CLAUDE.md, “Conventions”)"
  fi
done < <(find src -name '*.rs' -not -name tests.rs | sort)

[ "$status" -eq 0 ] && echo "OK: the docs and the code agree."
exit "$status"
