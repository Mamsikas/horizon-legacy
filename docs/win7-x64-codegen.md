# Win7 x64 compiler memory failure

The x64 build exhausts memory in LLVM's X86 SelectionDAG instruction scheduler during
native code emission. The failed jobs reach this pass while the final `horizon-client`
rustc invocation emits ThinLTO modules. The native linker has yet to start. ThinLTO
provides the optimized input to the scheduler. The scheduler is where the allocation grows.

## Working and failing builds

| Source and conditions | Result |
| --- | --- |
| Pre-sync `a13af4956`, Rust `nightly-2026-11-11`, one codegen unit, ThinLTO, Win7 x64, SSE3 | [Built and ran on N455/GMA3150](https://github.com/Mamsikas/horizon-legacy/actions/runs/46637214987) |
| December 2 sync with the original LLVM scheduler | [LLVM `SmallVector` requested capacity 4,294,967,296](https://github.com/Mamsikas/horizon-legacy/actions/runs/46882878567/job/143466282732) |
| Fork synced through `03ce1483`, same Rust nightly and Win7 x64 profile | [The compiler reached about 12 GiB RSS and 23 GiB swapped before it was killed](https://github.com/Mamsikas/horizon-legacy/actions/runs/47847741314/job/146731475300) |
| Pristine `03ce1483`, same nightly, Win7 x64 target, flags and profile, upstream `audio` feature | [The same scheduler grew a `SmallVector<long>` and the compiler was killed](https://github.com/Mamsikas/horizon-legacy/actions/runs/47850099834/job/146736212871) |
| Pristine `03ce1483`, upstream Windows x64 Cargo command, Rust 1.99.1, LLVM 23.1.1, native MSVC | All four executables built in 38m 58s and passed the PE x64 check. The highest sampled working set for `horizon_official/bin` was 5,696 MiB. [Windows control](https://github.com/Mamsikas/horizon-legacy/actions/runs/47894039011/job/146891676774) |
| Fork synced through `03ce1483`, Win7 x86, normal scheduler | [Package and import audit passed](https://github.com/Mamsikas/horizon-legacy/actions/runs/47823372225/job/146682246263) |

The pre-sync and failing fork builds use the same compiler date and x64 CPU baseline.
The sync changed the code the scheduler receives. The pristine build shows that the
failure can occur with upstream's renderer and without DX9. The Win64 calling convention
is relevant because some arguments go on the stack, changing how call sequences and CPU
flags constrain instruction order. The source cut is the upstream range after `10b9f347`
and through `8c402229`, where the first failing sync has already been reproduced. The
individual Horizon function and introducing commit remain to be isolated.

The upstream Windows control uses the published `cargo build --release --locked`
command with `horizon-official`, `horizon-ctl`, `horizon-prepare` and `horizon-server`.
Its build uses the default features, the release profile and
`RUSTFLAGS="-C target-feature=+crt-static"`. Both tests use ThinLTO.
The result distinguishes the published build configuration from the Win7 GNU
configuration. The compiler version, target and program entry point vary together.
[Published Windows recipe](https://gitlab.com/horizon-rust/horizon/-/blob/03ce1483e9f7fd56db24827e2dd3457ebd4e93ee/.github/workflows/game-build.yml)

## Matching the LLVM report

[LLVM #233209](https://github.com/llvm/llvm-project/issues/233209) describes two concurrent
scheduling conflicts. A Win64 call needs a boolean on the stack, with the compare's
`EFLAGS` live across setup of that call frame. Floating-point lowering can introduce a
second call sequence while the first frame is open. The scheduler's last-resort path
treats the synthetic `CallResource` for the second conflict as a physical register. The
out-of-range register-class lookup leads to runaway allocation in the affected LLVM
build. [LLVM PR #233506](https://github.com/llvm/llvm-project/pull/233506) proposes handling
the physical-register conflict first, so the scheduler can finish the open call sequence.

The PR's small LLVM IR regression test failed for both Win64 GNU and MSVC under `llc`
with SSE3 and a 1 GiB address-space limit. It succeeded for x86-64 Linux. This was true
with `nightly-2026-11-11` (LLVM 23.1.5) and `nightly-2026-12-07` (LLVM 23.1.7).
In the pinned November build, the Win64 GNU test and the pristine Horizon CI sample
both reached offset `0x9e3ac5e` inside `ScheduleDAGRRList::Schedule()` in the same LLVM
binary. The offset is relative to the library mapping and can be recovered from the
`CodeGenAndEmitDAG` frame after accounting for ASLR. The fork's stack sample reached
`0x9e3a9a2` in the same function. The matching pristine sample and regression test give
a specific compiler defect to verify against the patched library.

## Compiler fix and verification

The manual `llvm_scheduler_backport` run builds the pinned nightly's exact LLVM source
with the proposed fix, checks the patch's IR using the ordinary scheduler, and compiles
the synced game under the same 12 GiB build RAM limit with build swap disabled. Rustc,
ThinLTO, `opt-level=3`, the SSE3 baseline, the Win7 GNU target, and the PE audits stay in
use. The older `linearize` plus `MachineScheduler` configuration took a different code
generation path. It produced packages, but both its pre-sync and synced EXEs exited
with `0xc0000005` before logging on the Atom. This test keeps SelectionDAG scheduling and
changes its recovery only when the first interference involves `CallResource`.

The first backport run reached the LLVM loader check. The stock `llc` required
`__cxa_pure_virtual@LLVM_23.1` from the replacement library. The host build now
uses Rust's Linux distribution linker flags for the shared LLVM, and the check
requires both the versioned symbol and a successful Win64 codegen test.
[First backport run](https://github.com/Mamsikas/horizon-legacy/actions/runs/47886785006/job/146865907947) · [x86 CI run](https://github.com/Mamsikas/horizon-legacy/actions/runs/47886814088)

The sync candidate on `dx9-dev` integrates the GitLab game tree through `077db1f3`.
The fork launcher subtree remains outside this client sync, as in the previous merge.
Use the Win7 x64 package's hash and revision when recording a native Atom N455 startup
check. A successful build and PE import audit establish the package and its static
Windows API requirements. Startup and Direct3D 9 device selection on GMA3150 require
the native machine.
