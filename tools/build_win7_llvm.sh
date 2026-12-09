#!/usr/bin/env bash
# Build the pinned nightly's host LLVM with the proposed SelectionDAG fix.
set -euo pipefail

toolchain=nightly-2026-11-11-x86_64-unknown-linux-gnu
llvm_commit=0a5579eb649d3634a9c30ac873300cc2944fa070
fix_commit=36528dd7124d3be94c874b5cff2590718a141015
fix_checksum=9be16f17b9a94b32c5cf9e349cd012172e18fb478a69628ac049ec5f6a24d16d
library=libLLVM.so.23.1-rust-1.102.0-nightly
work=$(realpath -m -- "${1:?usage: build_win7_llvm.sh WORK_DIRECTORY}")
mkdir -p "$work/lib"

rustup toolchain install "$toolchain" --profile minimal --component llvm-tools
rustc=$(rustup which --toolchain "$toolchain" rustc)
llc="$(dirname "$rustc")/../lib/rustlib/x86_64-unknown-linux-gnu/bin/llc"

curl -fLsS --retry 3 -o "$work/fix.patch" \
    "https://github.com/llvm/llvm-project/commit/$fix_commit.patch"
printf '%s  %s\n' "$fix_checksum" "$work/fix.patch" | sha256sum --check

if [[ ! -f "$work/lib/$library" ]]; then
    if [[ ! -d "$work/source/.git" ]]; then
        git init -q "$work/source"
    fi
    git -C "$work/source" fetch --no-tags --depth 1 https://github.com/rust-lang/llvm-project.git "$llvm_commit"
    [[ $(git -C "$work/source" rev-parse FETCH_HEAD) == "$llvm_commit" ]]
    git -C "$work/source" checkout --detach --force "$llvm_commit"
    git -C "$work/source" apply --include='*/ScheduleDAGRRList.cpp' "$work/fix.patch"

    # Match Rust's Linux shared-library linkage and include all its codegen targets.
    cmake -S "$work/source/llvm" -B "$work/build" -G Ninja \
        -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++ \
        '-DCMAKE_SHARED_LINKER_FLAGS=-Wl,-Bsymbolic -static-libstdc++' \
        -DLLVM_USE_LINKER=lld -DLLVM_PARALLEL_LINK_JOBS=1 \
        '-DLLVM_TARGETS_TO_BUILD=AArch64;AMDGPU;ARM;BPF;Hexagon;LoongArch;MSP430;Mips;NVPTX;PowerPC;RISCV;Sparc;SystemZ;WebAssembly;X86' \
        '-DLLVM_EXPERIMENTAL_TARGETS_TO_BUILD=AVR;M68k;CSKY;Xtensa' \
        -DLLVM_VERSION_SUFFIX=-rust-1.102.0-nightly \
        -DLLVM_BUILD_LLVM_DYLIB=ON -DLLVM_LINK_LLVM_DYLIB=ON \
        -DLLVM_ENABLE_ASSERTIONS=OFF -DLLVM_UNREACHABLE_OPTIMIZE=OFF \
        -DLLVM_ENABLE_ZLIB=FORCE_ON -DLLVM_ENABLE_ZSTD=OFF \
        -DLLVM_ENABLE_LIBXML2=OFF -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_BINDINGS=OFF \
        -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF
    cmake --build "$work/build" --target LLVM --parallel "$(nproc)"
    install -m 755 "$work/build/lib/$library" "$work/lib/$library"
fi

# The test comes from the patch. Select only the test's added lines so this
# also verifies a prebuilt library restored from cache.
awk '/^\+; RUN:/ { test = 1 } test && /^\+/ { print substr($0, 2) }' \
    "$work/fix.patch" > "$work/scheduler-test.ll"
grep -q '^define void @repro' "$work/scheduler-test.ll"
# Rust's distributed llc references the C++ ABI through LLVM's symbol version.
readelf --dyn-syms --wide "$work/lib/$library" | awk '
    $7 != "UND" && $8 == "__cxa_pure_virtual@@LLVM_23.1" { print $8; found = 1 }
    END {
        if (!found) {
            print "Rebuilt LLVM is missing the versioned C++ ABI symbol __cxa_pure_virtual@@LLVM_23.1" > "/dev/stderr"
            exit 1
        }
    }
'
export LD_LIBRARY_PATH="$work/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
ldd "$rustc" | grep -F "=> $work/lib/$library "
ldd "$llc" | grep -F "=> $work/lib/$library "
LD_BIND_NOW=1 "$rustc" -Vv
LD_BIND_NOW=1 "$llc" -mtriple=x86_64-pc-windows-gnu -mattr=+sse3 -O3 -filetype=obj \
    "$work/scheduler-test.ll" -o "$work/scheduler-test.o"
test -s "$work/scheduler-test.o"
printf 'Backported LLVM passed the Win64 SSE3 instruction-selection check.\n'
