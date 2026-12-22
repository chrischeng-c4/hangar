# Sourced by bundle-app.sh and package-dmg.sh. It only defines functions.
# A program that goes into the app must not contain a path of the person who built it.

# Prints each given path in both of its spellings (/tmp and /private/tmp), one per line.
# Paths of three characters or less are left out: they would match almost anything.
path_spellings() {
    local path real
    for path in "$@"; do
        [[ ${#path} -gt 3 && -n "$path" ]] || continue
        echo "$path"
        real="$(cd "$path" 2>/dev/null && pwd -P || true)"
        [[ -n "$real" && "$real" != "$path" && ${#real} -gt 3 ]] && echo "$real"
    done
    return 0
}

# Fails, with a message, when the program $2 (named $1 in the message) contains one of the paths $3...
# The home folder is always one of them.
assert_no_builder_path() {
    local label="$1" file="$2" path
    shift 2
    while IFS= read -r path; do
        if LC_ALL=C /usr/bin/grep -aqF -- "$path" "$file"; then
            echo "error: the $label program contains the path of the home folder or the build ($path). Build it with scripts/bundle-app.sh, which maps these paths away; a program from an older build must be built again." >&2
            return 1
        fi
    done < <(path_spellings "${HOME:-}" "$@")
    return 0
}
