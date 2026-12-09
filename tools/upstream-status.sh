#!/usr/bin/env bash
set -euo pipefail

fail() {
    printf 'upstream-status: %s\n' "$1" >&2
    exit 1
}

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd -- "$repo"

integrated=
exceptions=()
[[ -f upstream.lock ]] || fail "upstream.lock is missing"
while IFS= read -r line || [[ -n $line ]]; do
    read -r field value description <<< "${line%$'\r'}"
    case $field in
        ''|\#*) ;;
        commit)
            [[ -z $integrated && -z $description && $value =~ ^[0-9a-f]{40}$ ]] ||
                fail "upstream.lock must contain exactly one full commit SHA"
            integrated=$value
            ;;
        exception)
            [[ $value =~ ^[0-9a-f]{40}$ && $description =~ ^(reverted|compatibility)\ [^[:space:]] ]] ||
                fail "invalid exception in upstream.lock"
            exceptions+=("$value $description")
            ;;
        *) fail "unrecognized record in upstream.lock" ;;
    esac
done < upstream.lock
[[ -n $integrated ]] || fail "upstream.lock has no integrated commit"

official_url=https://gitlab.com/horizon-rust/horizon.git
remote=upstream
if ! fetch_url=$(git remote get-url --all "$remote" 2>/dev/null); then
    remote=$official_url
    fetch_url=$(git ls-remote --get-url "$remote")
fi
[[ $fetch_url == "$official_url" ]] ||
    fail "the upstream fetch URL must be $official_url"

tracking_ref=refs/remotes/upstream/main
git fetch --quiet --no-tags --no-prune --no-prune-tags --no-recurse-submodules \
    --no-write-fetch-head --refmap= "$remote" "+refs/heads/main:$tracking_ref" ||
    fail "could not refresh main from GitLab"
official_head=$(git rev-parse --verify "${tracking_ref}^{commit}")
printf 'Official GitLab main: %s\nLast integrated SHA:  %s\n' "$official_head" "$integrated"
printf 'Recorded exceptions:\n'
if [[ -n ${exceptions[0]:-} ]]; then
    printf '  %s\n' "${exceptions[@]}"
else
    printf '  none\n'
fi

[[ $(git rev-parse --is-shallow-repository) == false ]] ||
    fail "cannot count commits in a shallow clone"
[[ $(git --no-replace-objects cat-file -t "$integrated" 2>/dev/null) == commit ]] ||
    fail "cannot count commits because the recorded SHA is unavailable"
if git --no-replace-objects merge-base --is-ancestor "$integrated" "$official_head"; then
    count=$(git --no-replace-objects rev-list --count "$integrated..$official_head")
elif [[ $? == 1 ]]; then
    fail "cannot count commits because GitLab main no longer descends from the recorded SHA"
else
    fail "could not verify the official commit ancestry"
fi
git --no-replace-objects merge-base --is-ancestor "$integrated" HEAD ||
    fail "cannot report integration status because the recorded SHA is outside this checkout's history"
printf 'Upstream commits since integration: %s\n' "$count"
