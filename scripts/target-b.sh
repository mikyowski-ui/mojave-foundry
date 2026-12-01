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
#                       [--v2 | --v3] [--conf FILE] [--before-root DIR]
#                       [--skip-interact] [--skip-sheets]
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
#   --v2               the second pass (see "The v2 pass" below): the
#                      definitions of scripts/tb/variants-v2.conf (the two
#                      single-map layers only), out root out/target-b-v2,
#                      before root out/target-b
#   --v3               the third pass (see "The v3 pass" below): the v2 pass
#                      over scripts/tb/variants-v3.conf (Megaton, the Mart and
#                      Rivet City), out root out/target-b-v3, before root
#                      out/target-b-v2
#   --conf FILE        the definitions file (default scripts/tb/variants.conf;
#                      --v2 sets variants-v2.conf, --v3 variants-v3.conf)
#   --before-root DIR  --v2, --v3: where the previous pass's builds are
#                      (default out/target-b, with --v3 out/target-b-v2); the
#                      "before" column of the sheets
#   --skip-interact    --v2, --v3: no scripted interaction scenarios
#   --skip-sheets      --v2, --v3: no before/after frames and sheets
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
# The v2 pass (--v2), from the exact committed tree, builds only the variants
# of variants-v2.conf (mart-target-b and megaton-target-b-single; single-map
# Target B is the standard, the split layer is no longer built) into
# <out-root>/<variant>, and after the engine checks and the frame-time check
# runs every scenario of scripts/tb/scenarios/ through scripts/tb/interact.py
# (PASS/FAIL per step, <variant>/tb-interact/, tb-interact.json). Then
# scripts/tb/v2.py takes the before/after frames of the `shot` lines (the
# interaction harness teleports the player behind the wall, counter or shelf
# of the fade rows) and writes <out-root>/megaton-fade-and-gate.png and
# <out-root>/mart-fade-kerb-protectron.png (columns: the previous pass's
# build in <before-root>/<variant>, this run's), and summary.md carries the
# commit (`git rev-parse`, tracked-file `git status`, converter binary age
# against the commit time: tb-provenance.json), build timings, FID budget,
# chunk statistics, routes, interaction report, engine results, scripted
# interaction results, the frame-time table and the play commands.
#
#   scripts/target-b.sh --v2                    # the whole pass
#   scripts/target-b.sh --v2 --only mart-target-b --skip-engine
#   scripts/target-b.sh --v2 --dry-run          # print every command
#
# The v3 pass (--v3) is the v2 pass over three layers: megaton-target-b-single,
# mart-target-b and rivet-city-b, into out/target-b-v3, with out/target-b-v2 as
# the "before" root. Rivet City has no earlier build: its sheet has one column,
# and its warm base is out/target-b-v3/work-rivet (a Target B build made by hand
# for the layer; a missing base builds cold, from nothing, which takes long).
# It writes megaton-v3.png, mart-v3.png and rivet-city-v3.png (rows: the `shot`
# lines of variants-v3.conf) and summary.md: the v2 summary and, per layer, the
# floor mode and structure filter lines of map-report.md, the under-floor tiles
# against the cap, the interaction report counts and the play commands of all
# three layers (the classic static camera). The summary's provenance line is
# computed when the summary is written; after committing, rewrite only that line:
#
#   scripts/target-b.sh --v3                        # the whole pass
#   scripts/target-b.sh --v3 --only rivet-city-b    # one layer
#   scripts/target-b.sh --v3 --dry-run              # print every command
#   python3 -I scripts/tb/summarise.py --refresh-provenance --root out/target-b-v3
#
# Install paths: the environment, else the git-ignored gate.env at the repo
# root (one KEY=value per line, no quoting needed):
#   FO3_DIR    a Fallout 3 install (required, except with --dry-run)
#   F2_DIR     a Fallout 2 install (required)
#   TB_ENGINE  a vault-platform executable that draws backdrops (the Wave 2A
#              engine); default target/engine-wave2a5/target/release/vault-platform.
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
out_root_given=0
engine_arg=
conf_arg=
before_root=out/target-b
before_given=0
v2=0
v3=0
skip_interact=0
skip_sheets=0

while [ "$#" -gt 0 ]; do
    case "$1" in
        --only) [ "$#" -ge 2 ] || { echo "error: --only needs a name" >&2; exit 2; }; only+=("$2"); shift 2 ;;
        --skip-engine) skip_engine=1; shift ;;
        --skip-frame-time) skip_ft=1; shift ;;
        --base) [ "$#" -ge 2 ] || { echo "error: --base needs a directory" >&2; exit 2; }; base_override=$2; shift 2 ;;
        --force) force=1; shift ;;
        --dry-run) dry=1; shift ;;
        --quick) quick=1; shift ;;
        --out-root) [ "$#" -ge 2 ] || { echo "error: --out-root needs a directory" >&2; exit 2; }; out_root=$2; out_root_given=1; shift 2 ;;
        --v2) v2=1; shift ;;
        --v3) v3=1; v2=1; shift ;;
        --conf) [ "$#" -ge 2 ] || { echo "error: --conf needs a file" >&2; exit 2; }; conf_arg=$2; shift 2 ;;
        --before-root) [ "$#" -ge 2 ] || { echo "error: --before-root needs a directory" >&2; exit 2; }; before_root=$2; before_given=1; shift 2 ;;
        --skip-interact) skip_interact=1; shift ;;
        --skip-sheets) skip_sheets=1; shift ;;
        --engine) [ "$#" -ge 2 ] || { echo "error: --engine needs a file" >&2; exit 2; }; engine_arg=$2; shift 2 ;;
        -h | --help) sed -n '2,113p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "error: unknown option $1 (try --help)" >&2; exit 2 ;;
    esac
done

if [ "$v3" = 1 ]; then
    [ -n "$conf_arg" ] || conf_arg=scripts/tb/variants-v3.conf
    [ "$out_root_given" = 1 ] || out_root=out/target-b-v3
    [ "$before_given" = 1 ] || before_root=out/target-b-v2
elif [ "$v2" = 1 ]; then
    [ -n "$conf_arg" ] || conf_arg=scripts/tb/variants-v2.conf
    [ "$out_root_given" = 1 ] || out_root=out/target-b-v2
fi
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

conf_words=()
if [ -n "$conf_arg" ]; then
    conf_arg=$(abs "$conf_arg")
    conf_words=(--conf "$conf_arg")
fi
AB_BIN=$(abs "${AB_BIN:-target/debug/mojave-convert}")
out_root=$(abs "$out_root")
before_root=$(abs "$before_root")
ENGINE=$(abs "${engine_arg:-${TB_ENGINE:-target/engine-wave2a5/target/release/vault-platform}}")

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

variants=$(python3 -I "$TB/tbconf.py" variants ${conf_words[@]+"${conf_words[@]}"})

selected() {
    [ "${#only[@]}" -eq 0 ] && return 0
    local name
    for name in "${only[@]}"; do [ "$name" = "$1" ] && return 0; done
    return 1
}
for name in ${only[@]+"${only[@]}"}; do
    printf '%s\n' "$variants" | cut -f1 | grep -qx -- "$name" || { echo "error: no variant named $name in ${conf_arg:-scripts/tb/variants.conf}" >&2; exit 2; }
done

if [ "$dry" = 0 ]; then
    mkdir -p "$out_root"
    mkdir "$out_root/.lock" 2> /dev/null || { echo "error: ${out_root#"$ROOT"/}/.lock exists: another run is going (remove it if not)" >&2; exit 1; }
    trap 'rmdir "$out_root/.lock" 2> /dev/null || true' EXIT
fi

now() { date +%s.%N; }

# v2: what this run is built from, taken before anything is built.
if [ "$v2" = 1 ] && [ "$v3" = 0 ]; then
    run python3 -I "$TB/v2.py" provenance --out "$out_root/tb-provenance.json" --converter "$AB_BIN"
fi

v3_words=()
if [ "$v3" = 1 ]; then v3_words=(--v3 --converter "$AB_BIN"); fi
ft_flags=()
if [ "$quick" = 1 ]; then ft_flags=(--cuts 2 --reps 1 --paths reference); fi

groups_touched=()
failed=()
while IFS=$'\t' read -r name group layer base target args; do
    [ -n "$name" ] || continue
    selected "$name" || continue
    dir="$out_root/$name"
    [ -n "$base_override" ] && base=$base_override
    # base "-": no warm base (a cold build); with --v3 a base that is not
    # there is built cold too.
    cold=0
    if [ "$base" = "-" ]; then
        cold=1
    else
        base=$(abs "$base")
        if [ "$v3" = 1 ] && [ ! -d "$base" ]; then
            echo "note: $name: base ${base#"$ROOT"/} is not there: a cold build (every stage runs)" >&2
            cold=1
        fi
    fi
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
        if [ "$cold" = 0 ] && [ ! -d "$base" ] && [ "$dry" = 0 ]; then
            echo "warning: $name: base ${base#"$ROOT"/} is not a directory (run the plain conversion there first): skipped" >&2
            failed+=("$name (no base)")
            continue
        fi
        run rm -rf "$dir"
        run mkdir -p "$dir"
        if [ "$cold" = 1 ]; then
            say "$name: no warm base: a cold build"
        elif [ "$dry" = 1 ]; then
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
        stages=build,engine
        if [ "$v2" = 0 ]; then
            run python3 -I "$TB/abwrap.py" take-shots.py --variant "$name" --dir "$dir" --converter "$AB_BIN" --engine "$ENGINE" --f2 "$F2_DIR" || failed+=("$name (frames)")
            stages=build,engine,shots
        fi
        if [ "$skip_ft" = 0 ]; then
            run python3 -I "$TB/frame-time.py" run ${conf_words[@]+"${conf_words[@]}"} --variant "$name" --dir "$dir" --converter "$AB_BIN" --engine "$ENGINE" --f2 "$F2_DIR" ${ft_flags[@]+"${ft_flags[@]}"} || failed+=("$name (frame-time)")
            stages=$stages,frame-time
        fi
        if [ "$v2" = 1 ] && [ "$skip_interact" = 0 ]; then
            run python3 -I "$TB/v2.py" scenarios --root "$out_root" --only "$name" --converter "$AB_BIN" --engine "$ENGINE" || failed+=("$name (scripted interaction)")
            stages=$stages,interact
        fi
    fi

    # 4. The marker; tb-done holds the wall time the summary reads.
    if [ "$dry" = 0 ]; then
        { cat "$dir/tb-built"; echo "stages=$stages"; } > "$dir/tb-done"
    fi
done <<< "$variants"

# Sheets and summary.
if [ "$v2" = 1 ]; then
    if [ "$skip_engine" = 0 ] && [ "$skip_sheets" = 0 ]; then
        only_words=()
        for name in ${only[@]+"${only[@]}"}; do only_words+=(--only "$name"); done
        run python3 -I "$TB/v2.py" shots ${conf_words[@]+"${conf_words[@]}"} --root "$out_root" --before-root "$before_root" --converter "$AB_BIN" --engine "$ENGINE" ${only_words[@]+"${only_words[@]}"} || failed+=("before/after frames")
        run python3 -I "$TB/v2.py" sheets ${conf_words[@]+"${conf_words[@]}"} --root "$out_root" --converter "$AB_BIN" || failed+=("before/after sheets")
    fi
    if [ "$dry" = 0 ]; then
        python3 -I "$TB/summarise.py" --conf "$conf_arg" --v2 ${v3_words[@]+"${v3_words[@]}"} --before-root "$before_root" --root "$out_root" --engine "$ENGINE" --f2 "$F2_DIR"
    else
        printf '+ python3 -I %q --conf %q --v2' "$TB/summarise.py" "$conf_arg"
        printf ' %q' ${v3_words[@]+"${v3_words[@]}"} --before-root "$before_root" --root "$out_root" --engine "$ENGINE" --f2 "$F2_DIR"
        printf '\n'
    fi
else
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

fi

if [ "${#failed[@]}" -gt 0 ]; then
    echo "failed: ${failed[*]}" >&2
    exit 1
fi
echo "done: ${out_root#"$ROOT"/}"
