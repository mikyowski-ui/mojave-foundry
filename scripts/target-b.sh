#!/usr/bin/env bash
# Target B comparison: builds the variants of scripts/tb/variants.conf one
# after another (Target A as today, Target B as painted backdrops), checks
# them in the engine, photographs the same world spots in each, measures the
# frame time of a scripted walk, and writes the side-by-side sheets and a
# summary.
#
#   scripts/target-b.sh [--only NAME]... [--skip-engine] [--skip-frame-time]
#                       [--base DIR] [--force] [--dry-run] [--out-root DIR]
#                       [--engine FILE] [--quick]
#
#   --only NAME        build only this variant (repeatable); default: all
#   --skip-engine      no engine check, no frames, no frame-time (build,
#                      sheets of what exists, summary only)
#   --skip-frame-time  everything but the frame-time check
#   --base DIR         the warm output directory to copy instead of the
#                      variant's group's (variants.conf `base=`; default
#                      out/fix3/megaton and out/fix3/mart); applies to every
#                      selected variant, so use it with --only
#   --force            rebuild a variant whose directory holds a finished marker
#   --dry-run          print every command, run nothing
#   --out-root DIR     where the variants go (default out/target-b); the
#                      sheets target-b-megaton.png and target-b-mart.png and
#                      summary.md are written there too
#   --engine FILE      the vault-platform to use (see below)
#   --quick            frame-time: 2 cuts, 1 repetition, one render path
#
# Per variant (never two at once):
#   1. copy the warm base into <out-root>/<variant>: cache/ hard-linked
#      (cp -al; the converter's cache store never rewrites an entry in place),
#      everything else copied. The copy's map stage key (cache/map.key and
#      cache/map.summary) is unlinked in the copy, so that the map stage is
#      rebuilt in every variant (the times then compare) while the base keeps
#      its own. Old engine-check, saves and shots are left out.
#   2. mojave-convert all --standalone --fo3 .. --f2 .. --slice <layer>
#      --jobs 2 --timings --out <dir>; wall time into <dir>/tb-built, the
#      log into <dir>/tb-build.log. A failed build (Target B is refused with
#      "not wired" until the pipeline reads its options) is recorded in
#      <dir>/tb-failed and the next variant goes on.
#   3. unless --skip-engine: scripts/layer-check.sh (every map loads, script
#      refusals, plain and chaos autoplay), then the viewpoint frames
#      (scripts/tb/abwrap.py take-shots.py, the readability comparison's
#      frame taker over the Target B viewpoints), then scripts/tb/frame-time.py
#      (a scripted walk replayed headless on the reference and the instanced
#      render path: wall time per tick, fallback and atlas diagnostics).
#   4. the finished marker <dir>/tb-done. A variant with one is skipped
#      unless --force.
# Then <out-root>/target-b-<group>.png per group and <out-root>/summary.md.
# A variant that was not built, or has no frames, is skipped with a message:
# the sheets and the summary say what is missing.
#
# Install paths: the environment, else the git-ignored gate.env at the repo
# root (one KEY=value per line, no quoting needed):
#   FO3_DIR    a Fallout 3 install (required, except with --dry-run)
#   F2_DIR     a Fallout 2 install (required)
#   TB_ENGINE  a vault-platform executable that draws backdrops (the Wave 2A
#              engine); default target/engine-wave2a/target/release/vault-platform.
#              gate.env's ENGINE is NOT used: it may name an older engine
#   AB_BIN     the mojave-convert to use (default target/debug/mojave-convert)
set -euo pipefail

ROOT="$(builtin cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TB="$ROOT/scripts/tb"

only=()
skip_engine=0
skip_ft=0
base_override=
force=0
dry=0
quick=0
out_root=out/target-b
engine_arg=

while [ "$#" -gt 0 ]; do
    case "$1" in
        --only) [ "$#" -ge 2 ] || { echo "error: --only needs a name" >&2; exit 2; }; only+=("$2"); shift 2 ;;
        --skip-engine) skip_engine=1; shift ;;
        --skip-frame-time) skip_ft=1; shift ;;
        --base) [ "$#" -ge 2 ] || { echo "error: --base needs a directory" >&2; exit 2; }; base_override=$2; shift 2 ;;
        --force) force=1; shift ;;
        --dry-run) dry=1; shift ;;
        --quick) quick=1; shift ;;
        --out-root) [ "$#" -ge 2 ] || { echo "error: --out-root needs a directory" >&2; exit 2; }; out_root=$2; shift 2 ;;
        --engine) [ "$#" -ge 2 ] || { echo "error: --engine needs a file" >&2; exit 2; }; engine_arg=$2; shift 2 ;;
        -h | --help) sed -n '2,60p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "error: unknown option $1 (try --help)" >&2; exit 2 ;;
    esac
done

# Local defaults from gate.env; a variable already set in the environment wins.
if [ -f "$ROOT/gate.env" ]; then
    while IFS='=' read -r key value || [ -n "$key" ]; do
        case "$key" in
            FO3_DIR | F2_DIR | TB_ENGINE | AB_BIN)
                if [ -z "${!key:-}" ]; then
                    value="${value%\"}"
                    value="${value#\"}"
                    export "$key=$value"
                fi
                ;;
        esac
    done < "$ROOT/gate.env"
fi

abs() { case "$1" in /*) printf '%s' "$1" ;; *) printf '%s/%s' "$ROOT" "$1" ;; esac; }

AB_BIN=$(abs "${AB_BIN:-target/debug/mojave-convert}")
out_root=$(abs "$out_root")
ENGINE=$(abs "${engine_arg:-${TB_ENGINE:-target/engine-wave2a/target/release/vault-platform}}")

if [ "$dry" = 0 ]; then
    [ -n "${FO3_DIR:-}" ] || { echo "error: FO3_DIR is not set: put a FO3_DIR=<Fallout 3 install> line in gate.env (git-ignored) or export it" >&2; exit 1; }
    [ -d "$FO3_DIR" ] || { echo "error: FO3_DIR is not a directory" >&2; exit 1; }
    [ -n "${F2_DIR:-}" ] && [ -d "$F2_DIR" ] || { echo "error: F2_DIR is not set or not a directory (gate.env or the environment)" >&2; exit 1; }
    [ -x "$AB_BIN" ] || { echo "error: ${AB_BIN#"$ROOT"/} is not an executable: build mojave-convert or set AB_BIN" >&2; exit 1; }
    if [ "$skip_engine" = 0 ]; then
        [ -x "$ENGINE" ] || { echo "error: the engine ${ENGINE#"$ROOT"/} is not an executable: build the Wave 2A engine, set TB_ENGINE or pass --engine (or --skip-engine)" >&2; exit 1; }
    fi
fi
FO3_DIR=${FO3_DIR:-<FO3_DIR>}
F2_DIR=${F2_DIR:-<F2_DIR>}

# Print and run, or only print.
run() {
    if [ "$dry" = 1 ]; then
        printf '+'
        printf ' %q' "$@"
        printf '\n'
    else
        "$@"
    fi
}
say() { printf '== %s\n' "$*"; }

variants=$(python3 -I "$TB/tbconf.py" variants)

selected() {
    [ "${#only[@]}" -eq 0 ] && return 0
    local name
    for name in "${only[@]}"; do [ "$name" = "$1" ] && return 0; done
    return 1
}
for name in ${only[@]+"${only[@]}"}; do
    printf '%s\n' "$variants" | cut -f1 | grep -qx -- "$name" || { echo "error: no variant named $name in scripts/tb/variants.conf" >&2; exit 2; }
done

if [ "$dry" = 0 ]; then
    mkdir -p "$out_root"
    mkdir "$out_root/.lock" 2> /dev/null || { echo "error: ${out_root#"$ROOT"/}/.lock exists: another run is going (remove it if not)" >&2; exit 1; }
    trap 'rmdir "$out_root/.lock" 2> /dev/null || true' EXIT
fi

now() { date +%s.%N; }

ft_flags=()
if [ "$quick" = 1 ]; then ft_flags=(--cuts 2 --reps 1 --paths reference); fi

groups_touched=()
failed=()
while IFS=$'\t' read -r name group layer base target args; do
    [ -n "$name" ] || continue
    selected "$name" || continue
    dir="$out_root/$name"
    [ -n "$base_override" ] && base=$base_override
    base=$(abs "$base")
    layer_file=$(abs "$layer")
    groups_touched+=("$group")
    extra=()
    if [ "$args" != "-" ]; then for word in $args; do extra+=("$word"); done; fi

    # Done already?
    if [ -f "$dir/tb-done" ] && [ "$force" = 0 ]; then
        if [ "$skip_engine" = 1 ] || grep -q 'stages=.*engine' "$dir/tb-done"; then
            say "$name: finished (tb-done), skipped; --force rebuilds"
            continue
        fi
    fi
    if [ ! -f "$layer_file" ]; then
        echo "warning: $name: layer file $layer is not there: skipped" >&2
        failed+=("$name (no layer file)")
        continue
    fi

    say "$name (target $target): ${dir#"$ROOT"/}"

    # 1. The warm copy. A half-made copy (no tb-copied) is thrown away.
    if [ "$force" = 1 ] || [ ! -f "$dir/tb-copied" ]; then
        if [ ! -d "$base" ] && [ "$dry" = 0 ]; then
            echo "warning: $name: base ${base#"$ROOT"/} is not a directory (run the plain conversion there first): skipped" >&2
            failed+=("$name (no base)")
            continue
        fi
        run rm -rf "$dir"
        run mkdir -p "$dir"
        if [ "$dry" = 1 ]; then
            printf '+ copy %q into %q (cache/ hard-linked, map key unlinked)\n' "$base" "$dir"
        else
            for entry in "$base"/*; do
                item=$(basename "$entry")
                case "$item" in
                    engine-check | saves | shots | walkthrough | ab-* | tb-* | load_order.toml) continue ;;
                    cache) cp -al "$entry" "$dir/$item" ;;
                    *) cp -r "$entry" "$dir/$item" ;;
                esac
            done
            # A hard-linked key file would be rewritten in the base's own
            # inode: unlink the copy's, so that the map stage rebuilds here.
            rm -f "$dir/cache/map.key" "$dir/cache/map.summary"
        fi
        run touch "$dir/tb-copied"
        run rm -f "$dir/tb-built" "$dir/tb-done" "$dir/tb-failed"
    fi

    # 2. The conversion.
    if [ ! -f "$dir/tb-built" ] || [ "$force" = 1 ]; then
        convert=("$AB_BIN" all --standalone --fo3 "$FO3_DIR" --f2 "$F2_DIR" --slice "$layer_file" --jobs 2 --timings --out "$dir" ${extra[@]+"${extra[@]}"})
        if [ "$dry" = 1 ]; then
            printf '+'
            printf ' %q' "${convert[@]}"
            printf ' > %q 2>&1\n' "$dir/tb-build.log"
        else
            rm -f "$dir/tb-failed"
            start=$(now)
            if "${convert[@]}" > "$dir/tb-build.log" 2>&1; then
                end=$(now)
                wall=$(awk -v a="$start" -v b="$end" 'BEGIN { printf "%.1f", b - a }')
                {
                    echo "wall_s=$wall"
                    echo "layer=$layer"
                    echo "command=mojave-convert all --standalone --fo3 <FO3_DIR> --f2 <F2_DIR> --slice $layer --jobs 2 --timings --out <dir> ${extra[*]-}"
                } > "$dir/tb-built"
                echo "built in $wall s"
            else
                echo "error: conversion of $name failed; see ${dir#"$ROOT"/}/tb-build.log" >&2
                tail -n 15 "$dir/tb-build.log" | sed "s|$ROOT/||g" >&2
                tail -n 3 "$dir/tb-build.log" | sed "s|$ROOT/||g" > "$dir/tb-failed"
                failed+=("$name (build)")
                continue
            fi
        fi
    fi

    # 3. Engine checks, frames and the frame-time check.
    stages=build
    if [ "$skip_engine" = 0 ]; then
        run "$ROOT/scripts/layer-check.sh" "$ENGINE" "$F2_DIR" "$dir" 2000 "$AB_BIN" > /dev/null || true
        run python3 -I "$TB/abwrap.py" take-shots.py --variant "$name" --dir "$dir" --converter "$AB_BIN" --engine "$ENGINE" --f2 "$F2_DIR" || failed+=("$name (frames)")
        stages=build,engine,shots
        if [ "$skip_ft" = 0 ]; then
            run python3 -I "$TB/frame-time.py" run --variant "$name" --dir "$dir" --converter "$AB_BIN" --engine "$ENGINE" --f2 "$F2_DIR" ${ft_flags[@]+"${ft_flags[@]}"} || failed+=("$name (frame-time)")
            stages=build,engine,shots,frame-time
        fi
    fi

    # 4. The marker; tb-done holds the wall time the summary reads.
    if [ "$dry" = 0 ]; then
        { cat "$dir/tb-built"; echo "stages=$stages"; } > "$dir/tb-done"
    fi
done <<< "$variants"

# Sheets and summary, over every variant that has frames.
for group in $(printf '%s\n' ${groups_touched[@]+"${groups_touched[@]}"} | sort -u); do
    if [ "$dry" = 0 ] && ! compgen -G "$out_root/*/ab-shots" > /dev/null; then
        echo "no frames under ${out_root#"$ROOT"/}: no sheet for $group"
        continue
    fi
    run python3 -I "$TB/abwrap.py" make-sheet.py --group "$group" --root "$out_root" --converter "$AB_BIN" \
        --output "$out_root/target-b-$group.png" --title "Target B: $group (columns: variants, rows: the same spots; [fade check] rows put the player behind a tall wall or shelf)" || failed+=("sheet $group")
done
if [ "$dry" = 0 ]; then
    python3 -I "$TB/summarise.py" --root "$out_root" --engine "$ENGINE" --f2 "$F2_DIR"
else
    printf '+ python3 -I %q --root %q --engine %q --f2 %q\n' "$TB/summarise.py" "$out_root" "$ENGINE" "$F2_DIR"
fi

if [ "${#failed[@]}" -gt 0 ]; then
    echo "failed: ${failed[*]}" >&2
    exit 1
fi
echo "done: ${out_root#"$ROOT"/}"
