#!/usr/bin/env bash
# The client uses its own Tier 3 std and opens the renderer on the selected GPU.
set -euo pipefail
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
source_tree=${WIN7_DIAGNOSTIC_SOURCE:-$repo}
toolchain=${WIN7_TOOLCHAIN:-nightly-2026-11-11}
# dx9-dev packages carry opt-in instrumentation and log it by default. The same
# EXE supports HORIZON_D3D9_LOG_STATS=0 for an instrumentation-overhead pair.
default_dev=0
build_branch=${GITHUB_HEAD_REF:-${GITHUB_REF_NAME:-$(git -C "$repo" branch --show-current)}}
if [[ $build_branch == dx9-dev ]]; then default_dev=1; fi
dev_build=${WIN7_D3D9_DEV:-$default_dev}
metadata_features=horizon-game/win7-wgpu,horizon-game/audio
game_features=win7-wgpu,audio
case "$dev_build" in
    1)
        metadata_features+=,horizon-game/legacy-d3d9-dev
        game_features+=,legacy-d3d9-dev
        ;;
    0) ;;
    *) echo 'WIN7_D3D9_DEV must be 0 or 1.' >&2; exit 2 ;;
esac
cargo_profile=()
if [[ $source_tree != "$repo" ]]; then
    # The upstream tree has the release profile. Supply the fork's legacy settings for this probe.
    cargo_profile=(--config 'profile.legacy.inherits="release"'
        --config 'profile.legacy.lto="thin"' --config 'profile.legacy.codegen-units=1'
        --config 'profile.legacy.strip="debuginfo"' --config 'profile.legacy.panic="abort"')
    metadata_features=horizon-game/audio
    game_features=audio
fi
architecture=${WIN7_ARCH:-x64}
case "$architecture" in
    x64)
        target=x86_64-win7-windows-gnu
        prefix=x86_64-w64-mingw32
        import_package=windows_x86_64_gnu
        cpu_flags='-C target-cpu=x86-64 -C target-feature=+sse3,+crt-static'
        default_work="$repo/work/win7-client"
        ;;
    x86)
        target=i686-win7-windows-gnu
        prefix=i686-w64-mingw32
        import_package=windows_i686_gnu
        cpu_flags='-C target-cpu=pentium4 -C target-feature=+sse3,+crt-static -C link-arg=-Wl,--large-address-aware'
        default_work="$repo/work/win7-client-x86"
        ;;
    *) echo 'WIN7_ARCH must be x64 or x86.' >&2; exit 2 ;;
esac
work=${WIN7_BUILD_ROOT:-"$default_work"}
mkdir -p "$work"
work=$(cd -- "$work" && pwd)
export CARGO_HOME=${CARGO_HOME:-"$work/cargo"}
export RUSTUP_HOME=${RUSTUP_HOME:-"$work/rustup"}
export PATH="$CARGO_HOME/bin:$PATH"
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$work/target"}
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
cross=${WIN7_CROSS_ROOT:-"$work/cross"}
export PATH="$cross/usr/bin:$PATH"
cc=${WIN7_CC:-"$cross/usr/bin/$prefix-gcc-posix"}
command -v rustup >/dev/null || { echo 'Install rustup first (use the work-local CARGO_HOME and RUSTUP_HOME).' >&2; exit 1; }
[[ -x "$cc" ]] || { echo "Run tools/bootstrap_win7_cross.sh '$cross' '$architecture' first (or set WIN7_CC)." >&2; exit 1; }
rustup toolchain install "$toolchain" --profile minimal --component rust-src
if [[ -n ${WIN7_LLVM_LIBRARY_PATH:-} ]]; then
    export LD_LIBRARY_PATH="$WIN7_LLVM_LIBRARY_PATH${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    printf 'LLVM scheduler backport: https://github.com/llvm/llvm-project/pull/233506\n'
fi
target_key=${target//-/_}
export "CARGO_TARGET_${target_key^^}_LINKER=$cc"
export "CC_$target_key=$cc"
export "AR_$target_key=$prefix-ar"
export WINDRES="$cross/usr/bin/$prefix-windres"
unset CARGO_ENCODED_RUSTFLAGS
# Both targets use SSE3 so the x64 client can also start on Athlon II/K10.
# Neither inherits the build host's SSSE3/SSE4/POPCNT/AVX.
export RUSTFLAGS="--cfg windows_slim_errors $cpu_flags -C panic=abort -C link-arg=-Wl,--major-subsystem-version,6 -C link-arg=-Wl,--minor-subsystem-version,1 -C link-arg=-static"
cd -- "$source_tree"
export HORIZON_D3D9_BUILD_SHA=$(git rev-parse HEAD)
export HORIZON_D3D9_BUILD_DIRTY=0
if [[ -n $(git status --porcelain -- . ':(exclude)work/') ]]; then export HORIZON_D3D9_BUILD_DIRTY=1; fi
export HORIZON_D3D9_BUILD_RUSTC=$(rustc "+$toolchain" --version)
export HORIZON_D3D9_BUILD_CC=$("$cc" --version | head -1)
if [[ ${WIN7_RUNNER_DIAGNOSTICS:-0} == 1 ]]; then
    printf 'Win7 codegen source %s, target %s, game features %s\n' \
        "$HORIZON_D3D9_BUILD_SHA" "$target" "$game_features"
    rustc "+$toolchain" -Vv
    printf 'Target flags: %s\n' "$RUSTFLAGS"
fi
# Older windows-targets build scripts do not recognize the win7 vendor. Supply their
# checksum-verified import libraries without patching the registry or the modern build.
cargo "+$toolchain" metadata --locked --format-version 1 --filter-platform "$target" \
    --no-default-features --features "$metadata_features" > "$work/cargo-metadata.json"
mapfile -t import_dirs < <(python3 - "$work/cargo-metadata.json" "$import_package" <<'PY'
import json, pathlib, sys
for package in json.loads(pathlib.Path(sys.argv[1]).read_text())['packages']:
    if package['name'] == sys.argv[2]:
        print(pathlib.Path(package['manifest_path']).parent / 'lib')
PY
)
link_args=()
for directory in "${import_dirs[@]}"; do link_args+=(-L "native=$directory"); done
# Catch Windows binding/import-library changes before spending time on game LTO.
# This ABI probe is not part of either distribution package.
if [[ $source_tree == "$repo" ]]; then
    cargo "+$toolchain" rustc --locked --profile legacy -p horizon-guest-stack --example win7_com_imports \
        --target "$target" -Z build-std=std,panic_abort -- "${link_args[@]}"
    python3 tools/check_win7_imports.py --architecture "$architecture" \
        "$CARGO_TARGET_DIR/$target/legacy/examples/win7_com_imports.exe"
fi
rustc_diagnostics=()
if [[ ${WIN7_RUNNER_DIAGNOSTICS:-0} == 1 ]]; then
    rustc_diagnostics=(-Ztime-passes)
fi
if [[ ${WIN7_COMPILER_TRACE:-0} == 1 ]]; then
    # Apply to the final rustc only. Its ThinLTO backend emits dependency CGUs too.
    rustc_diagnostics+=(-Csave-temps -Cllvm-args=-debug-pass=Executions)
fi
cargo "+$toolchain" "${cargo_profile[@]}" rustc --locked --profile legacy -p horizon-game --bin horizon-client \
    --target "$target" -Z build-std=std,panic_abort \
    --no-default-features --features "$game_features" -- "${link_args[@]}" "${rustc_diagnostics[@]}"
if [[ $source_tree != "$repo" ]]; then exit 0; fi
binary="$CARGO_TARGET_DIR/$target/legacy/horizon-client.exe"
if ! python3 tools/check_win7_imports.py --architecture "$architecture" --d3d9 --with-wgpu --json "$binary" > "$work/imports-client-win7-$architecture.json"; then
    cat "$work/imports-client-win7-$architecture.json" >&2
    exit 1
fi
out=${1:-"$work/artifacts"}
mkdir -p "$out"
out=$(cd -- "$out" && pwd)
stage="$out/package"
mkdir -p "$stage"
# Retire the previous package's external diagnostics files on an incremental build.
rm -f "$stage/horizon-ctl.exe" "$stage"/imports-control-win7-*.json
rustc "+$toolchain" -Vv > "$stage/build-info.txt"
if [[ -n ${WIN7_LLVM_LIBRARY_PATH:-} ]]; then
    printf '%s\n' 'llvm_scheduler_backport=36528dd7124d3be94c874b5cff2590718a141015' >> "$stage/build-info.txt"
fi
printf '%s\n' 'profile=legacy opt-level=3 lto=thin codegen-units=1' >> "$stage/build-info.txt"
printf '%s\n' "dev_diagnostics=$dev_build" "source_dirty=$HORIZON_D3D9_BUILD_DIRTY" >> "$stage/build-info.txt"
printf '%s\n' 'renderer_selection=wgpu-d3d9' >> "$stage/build-info.txt"
{ printf '%s\n' "$HORIZON_D3D9_BUILD_SHA" "$HORIZON_D3D9_BUILD_CC" "$target" "$RUSTFLAGS"; } >> "$stage/build-info.txt"
cp "$work/imports-client-win7-$architecture.json" "$stage/"
python3 - "$binary" "$repo/packaging/win7-client/TESTING.txt" "$out" "$architecture" <<'PY'
import hashlib, pathlib, shutil, sys, zipfile
binary, instructions, out = map(pathlib.Path, sys.argv[1:4])
architecture = sys.argv[4]
stage = out / 'package'
for source, name in [(binary, 'horizon-client.exe'), (instructions, 'TESTING.txt')]:
    shutil.copyfile(source, stage / name)
(stage / 'SHA256SUMS').write_text(''.join(
    f'{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n'
    for file in sorted(stage.iterdir()) if file.is_file() and file.name != 'SHA256SUMS'), encoding='utf-8')
archive = out / f'horizon-client-win7-{architecture}.zip'
with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED) as package:
    for file in sorted(stage.iterdir()):
        if file.is_file(): package.write(file, file.name)
(out / 'SHA256SUMS').write_text(f'{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n', encoding='utf-8')
PY
printf '%s\n' "Built $out/horizon-client-win7-$architecture.zip"
