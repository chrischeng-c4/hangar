#!/bin/bash
# Do only documents change in this pull request? See docs/ci.md.
# Usage: ci-files.sh                  in the checkout of the merge that GitHub
#                                     makes, with the whole history
#        ci-files.sh --read-by-code   print the documents that count as code
# It takes EVENT, BASE_REF and HEAD_SHA from the environment and prints
# documents=yes or documents=no. With any doubt the answer is "no", with the
# reason on stderr, and everything runs. It does not fail then: the tests that
# run are the check.
set -uo pipefail
export LC_ALL=C

# Files in docs/ and design/ that the code or a test reads.
# tests/ci_runs.rs fails when one is missing here.
read_by_code=(
    docs/agent-context.md
    docs/agent-guide.md
    docs/agent-pipeline.md
    docs/rename.md
)

if [[ "${1:-}" == "--read-by-code" ]]; then
    printf '%s\n' "${read_by_code[@]}"
    exit 0
fi

everything() {
    printf 'everything runs: %s\n' "$1" >&2
    echo "documents=no"
    exit 0
}

# Folders and files that begin with a letter, a digit or `_`, so no hidden file:
# docs/.gitattributes changes how git writes the files beside it.
name='[A-Za-z0-9_][A-Za-z0-9._ -]*'
document="^(docs|design)/($name/)*$name\$"

is_document() {
    local known
    [[ "$1" =~ $document ]] || return 1
    # On macOS a name that differs only in case is the same file.
    shopt -s nocasematch
    for known in "${read_by_code[@]}"; do
        if [[ "$1" == "$known" || "$1" == "$known"/* ]]; then
            shopt -u nocasematch
            return 1
        fi
    done
    shopt -u nocasematch
}

[[ "${EVENT:-}" == "pull_request" ]] || everything "this is no pull request"
# A check belongs to a commit. A pull request into another branch can change its
# base to main later, and would bring a green gate along.
[[ "${BASE_REF:-}" == "main" ]] || everything "the base is not main"
sha='^[0-9a-f]{40}$'
[[ "${HEAD_SHA:-}" =~ $sha ]] || everything "the commit is not known"

# The base is the first parent of the merge that is checked out. The one that the
# event names can be older than a commit of main that the branch took over.
parents="$(git rev-list --parents -n 1 HEAD)" || everything "git does not know the merge"
read -r _ base head more <<<"$parents"
[[ "$base" =~ $sha && "$head" == "$HEAD_SHA" && -z "$more" ]] ||
    everything "this is not the merge of the pull request"

bases="$(git merge-base --all "$base" "$head")" || everything "there is no merge base"
[[ "$bases" =~ $sha ]] || everything "there is not exactly one merge base"

list="$(mktemp)" || everything "there is no temporary file"
trap 'rm -f "$list"' EXIT

# Each side is a regular file or not there: no link and no submodule.
regular='^:(000000|100644|100755) (000000|100644|100755) '

# Goes on only when nothing but documents differs between two commits.
only_documents() {
    local entry file
    # Without renames, a file that moves is a deleted file and a new one.
    git diff-tree -r -z --raw --no-renames --ignore-submodules=none "$1" "$2" >"$list" ||
        everything "git does not say which files change"
    count=0
    while IFS= read -r -d '' entry; do
        IFS= read -r -d '' file || everything "the list of git is not complete"
        is_document "$file" || everything "$(printf '%q is not only a document' "$file")"
        [[ "$entry" =~ $regular ]] || everything "$(printf '%q is not a regular file' "$file")"
        count=$((count + 1))
    done <"$list"
    [[ "$count" -gt 0 ]] || everything "no file changes"
}

# What the merge changes on main. When main has moved a document into the code,
# the merge brings the change of the branch there.
only_documents "$base" HEAD
# What the pull request changes.
only_documents "$bases" "$head"

echo "only documents change: $count" >&2
echo "documents=yes"
