# Horizon upstream

Fetch the official `main` from `https://gitlab.com/horizon-rust/horizon.git` as
`upstream`. Publish fork changes to `origin` at
`https://github.com/Mamsikas/horizon-legacy.git`. The historical
`rdbtCVS/horizon` GitHub copy predates the GitLab move. [Official main](https://gitlab.com/horizon-rust/horizon/-/tree/main)

## Last integration

On 2026-11-22, merge `9f9bfb9a6034ce0b0714f30b71e8f0a057bd2db1` completed the
integration through `10b9f3472770ed9307e3d92a509d753f94a03a42`.
[Integration merge](https://github.com/Mamsikas/horizon-legacy/commit/9f9bfb9a6034ce0b0714f30b71e8f0a057bd2db1)

The later merge `d61ff382159c47911429e0b57eff18539a8167b0` brought in
`8c402229c92778294e2a729623355f8427372a3c`. After the Win7 x64 LLVM failure and
the separate startup failure with the scheduler workaround, rollback
`3df635fa4acc79af335ee2ac91d8e76f4fd865a0` restored the pre-sync client source
and compiler settings. The old merge remains in the history of both fork
branches. The later selective port of the mesh job queue change
(`96d758bf2518b7cc4b55530908146eff2da6df7b` upstream,
`f849475d793e9715ce4b4250311e9683860106f8` here) leaves the full integration
point at `10b9f347`. [Win7 investigation](docs/legacy-d3d9-perf.md#rolled-back-upstream-sync-and-cold-mesh-comparison)

## GitLab migration

GitLab preserved the old checkpoint's SHA and ancestry. Its first-parent chain
places `02c0be68d7680b50f656a95751aa145375e2fc05` directly after
`8c402229c92778294e2a729623355f8427372a3c`. On 2026-12-07, official `main` at
`03ce1483e9f7fd56db24827e2dd3457ebd4e93ee` had 660 commits beyond that
checkpoint and 1,449 beyond `10b9f347`, the integration recorded at the time.
[Migration boundary](https://gitlab.com/horizon-rust/horizon/-/commit/02c0be68d7680b50f656a95751aa145375e2fc05)

Restore the reverted content from the earlier sync before merging newer
upstream history. An ordinary merge starts at the reachable checkpoint and
would otherwise omit the changes removed by the source rollback.

The `dx9-dev` client candidate reaches `077db1f3e07c3df24c3e29ecb957d1e1d5e49b4d`.
The launcher subtree stays on the fork's version. The last validated integration
in `upstream.lock` remains the reference for the status tool during validation.
[Draft PR #10](https://github.com/Mamsikas/horizon-legacy/pull/10) · [Win7 x64 compiler investigation](docs/win7-x64-codegen.md)

## Check for updates

On Windows, run this in Git Bash. It also works with Bash on Linux and macOS.

```sh
bash tools/upstream-status.sh
```

The script refreshes the official `main` and counts commits reachable from it
after the SHA in `upstream.lock`. Selective ports still count until their
containing range is integrated. The script gives an error when the history
cannot be compared, including when GitLab `main` no longer descends from the
recorded commit. A fresh clone can use the official URL without configuring the
remote. If an `upstream` remote exists, its fetch URL must match the official one.

Update `upstream.lock` and the date above after validating an integration. Use
one `commit SHA` line with the full integrated SHA. Record deliberate reverts and
required compatibility patches as `exception SHA reverted DESCRIPTION` or
`exception SHA compatibility DESCRIPTION`, with the upstream SHA and a reference
to the fork change in the description. For a future merge, account for any
rolled-back ranges that Git already considers reachable.

## Licensing

Upstream changed its license on 2026-11-15. Code merged before the change
remains available under MIT. Later upstream code comes under LGPL-3.0-or-later.
The fork already contains the same root license and accompanying GPL and MIT
texts as GitLab `main`. Keep the applicable notices and licensing terms with
the corresponding source and Win7 distributions. [License change](https://gitlab.com/horizon-rust/horizon/-/commit/fb1135c6020b09ba8d4645bd70b0a94a405f8ad1)
