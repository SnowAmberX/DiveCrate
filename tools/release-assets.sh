#!/usr/bin/env bash
set -euo pipefail

mode=${1:-}
tag=${2:-}
if [[ $# -lt 3 || ! $tag =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
    printf 'Usage: %s {verify|draft} TAG ASSET_DIRECTORY [SOURCE_COMMIT]\n' "$0" >&2
    exit 2
fi
cd -- "$3"

version=${tag#v}
packages=("DiveCrate-$version-win-x64.zip")
files=()
shopt -s nullglob dotglob
entries=(*)
if [[ ${#entries[@]} != 2 ]]; then
    printf 'Expected exactly two release files.\n' >&2
    exit 1
fi
for package in "${packages[@]}"; do
    checksum="$package.sha256"
    if [[ ! -s $package || -L $package || ! -f $package || ! -f $checksum || -L $checksum ]]; then
        printf 'Missing or invalid release files for %s.\n' "$package" >&2
        exit 1
    fi
    digest=$(sha256sum --binary -- "$package" | cut -d ' ' -f1)
    if ! printf '%s  %s\n' "$digest" "$package" | diff -u - <(sed 's/\r$//' "$checksum"); then
        printf 'SHA-256 mismatch for %s.\n' "$package" >&2
        exit 1
    fi
    files+=("$package" "$checksum")
    printf 'Verified %s\n' "$package"
done

if [[ $mode == verify && $# == 3 ]]; then exit 0; fi
if [[ $mode != draft || $# != 4 || $GITHUB_EVENT_NAME != push ||
      $GITHUB_REF != "refs/tags/$tag" || ! $4 =~ ^[0-9a-f]{40}$ ]]; then
    printf 'Creating a draft requires the matching tag push and resolved source commit.\n' >&2
    exit 2
fi
source_sha=$4

# Revalidate the remote tag before any release write, peeling annotated tags.
object=$(gh api "repos/$GITHUB_REPOSITORY/git/ref/tags/$tag" --jq '.object | [.type, .sha] | @tsv')
read -r object_type object_sha <<< "$object"
for _ in {1..8}; do
    if [[ $object_type != tag ]]; then break; fi
    object=$(gh api "repos/$GITHUB_REPOSITORY/git/tags/$object_sha" --jq '.object | [.type, .sha] | @tsv')
    read -r object_type object_sha <<< "$object"
done
if [[ $object_type != commit || $object_sha != "$source_sha" ]]; then
    printf 'The remote tag moved or no longer points to the tested commit.\n' >&2
    exit 1
fi

marker="<!-- DiveCrate release workflow $GITHUB_RUN_ID for $source_sha -->"
releases_for_tag() {
    gh api --paginate --slurp "repos/$GITHUB_REPOSITORY/releases?per_page=100" |
        jq -e --arg tag "$tag" '[.[][] | select(.tag_name == $tag)]'
}
owned_draft() {
    jq -e --arg marker "$marker" 'length == 1 and .[0].draft and (.[0].body | contains($marker))' >/dev/null
}

matches=$(releases_for_tag)
if [[ $(jq 'length' <<< "$matches") == 0 ]]; then
    notes=$(printf 'Windows x64 · requires .NET 10 Desktop Runtime. Verified against %s.\n\n%s\n' "$source_sha" "$marker")
    gh release create "$tag" --repo "$GITHUB_REPOSITORY" --verify-tag --draft \
        --title "DiveCrate $version" --notes "$notes"
    matches=$(releases_for_tag)
fi
if ! owned_draft <<< "$matches"; then
    printf 'An existing published release or unrelated draft already uses %s.\n' "$tag" >&2
    exit 1
fi
release_id=$(jq -er '.[0].id' <<< "$matches")
[[ $release_id =~ ^[1-9][0-9]*$ ]]

ensure_owned_draft() {
    gh api "repos/$GITHUB_REPOSITORY/releases/$release_id" |
        jq -e --arg id "$release_id" --arg tag "$tag" --arg marker "$marker" \
            '(.id | tostring) == $id and .tag_name == $tag and .draft and (.body | contains($marker))' >/dev/null
}

# Fail before uploads if the existing draft contains any unexpected or different bytes.
existing=$(gh api --paginate --slurp "repos/$GITHUB_REPOSITORY/releases/$release_id/assets?per_page=100" | jq -e 'add')
declare -A uploaded=()
while IFS=$'\t' read -r name state digest; do
    if [[ -z $name ]]; then continue; fi
    expected_file=false
    for file in "${files[@]}"; do
        if [[ $file == "$name" ]]; then expected_file=true; break; fi
    done
    if [[ $expected_file != true || $state != uploaded ]]; then
        printf 'Unexpected or incomplete existing draft asset: %s\n' "$name" >&2
        exit 1
    fi
    expected_digest=$(sha256sum -- "$name" | cut -d ' ' -f1)
    if [[ $digest != "sha256:$expected_digest" ]]; then
        printf 'Existing draft asset differs: %s\n' "$name" >&2
        exit 1
    fi
    uploaded[$name]=true
done < <(jq -r '.[] | [.name, .state, (.digest // "")] | @tsv' <<< "$existing")

for file in "${files[@]}"; do
    if [[ ${uploaded[$file]:-} == true ]]; then continue; fi
    # Use the validated release ID for the upload itself, not a second lookup by tag.
    ensure_owned_draft
    printf 'header = "Authorization: Bearer %s"\n' "$GH_TOKEN" |
        curl --disable --config - --fail-with-body --silent --show-error \
            --header 'Content-Type: application/octet-stream' --data-binary "@$file" \
            "https://uploads.github.com/repos/$GITHUB_REPOSITORY/releases/$release_id/assets?name=$file" |
        jq -e --arg file "$file" '.name == $file and .state == "uploaded"' >/dev/null
done

ensure_owned_draft
final_assets=$(gh api --paginate --slurp "repos/$GITHUB_REPOSITORY/releases/$release_id/assets?per_page=100" | jq -e 'add')
test "$(jq 'length' <<< "$final_assets")" = 2
for file in "${files[@]}"; do
    digest=$(sha256sum -- "$file" | cut -d ' ' -f1)
    jq -e --arg file "$file" --arg digest "sha256:$digest" \
        'any(.[]; .name == $file and .state == "uploaded" and .digest == $digest)' <<< "$final_assets" >/dev/null
done
