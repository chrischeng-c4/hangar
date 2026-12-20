# The names of the macOS channels, their install folders and their temporary names. Sourced by
# bundle-app.sh, package-dmg.sh, create-signing-identity.sh and hive-preview. It only sets variables.
# Every value here is one that another program or a user can see: a change is a change of the
# installed names. tests/bundle_names.rs pins them.

# The two channels. Each has its own app, bundle identifier and program.
NAMES_MAIN_APP="Hangar"
NAMES_MAIN_APP_ID="com.faberline.hangar"
NAMES_MAIN_PROGRAM="hangar"
# The name that cargo gives the binary. Both channels install a copy of it under their program name.
NAMES_BUILT_PROGRAM="hangar"
NAMES_PREVIEW_APP="Hangar Preview"
NAMES_PREVIEW_APP_ID="com.faberline.hangar.preview"
NAMES_PREVIEW_PROGRAM="hangar-preview"

# Rush, which the main channel installs beside the app, and its fixed code identifier.
NAMES_RUSH_PROGRAM="rush"
NAMES_RUSH_SIGN_IDENTIFIER="com.faberline.rush"
NAMES_RUSH_SHA_FILE="rush.sha"
NAMES_RUSH_PREVIOUS_FILE="rush.previous"

# The code-signing identity that the scripts use when the keychain has it.
NAMES_SIGN_IDENTITY="Hangar Local Signing"

# The install folders. Both channels use the same two.
NAMES_APPS_DIR="$HOME/Applications"
NAMES_BIN_DIR="$HOME/.local/bin"

# The fetched Rush copies, and the markers and refs that the script puts in them.
NAMES_CACHE_DIR="$HOME/Library/Caches/hangar"
NAMES_RUSH_MARKER="hangar-made"
NAMES_RUSH_REF="refs/hangar"

# The build folders outside the checkouts: the root, and the prefix of the Rush folder.
NAMES_TARGET_ROOT="/tmp/cargo-target"
NAMES_RUSH_TARGET_PREFIX="rush-for-"

# Temporary files and folders. The templates are given to mktemp.
NAMES_WORK_TMP="/tmp/hangar-bundle.XXXXXX"
NAMES_SIGNING_TMP="/tmp/hangar-signing.XXXXXX"
NAMES_PROGRAM_TMP=".hangar.tmp."
NAMES_IMAGE_TMP=".hangar-image.XXXXXXXX"
NAMES_DMG_WORK="Hangar.dmg"

# The folder of the hive preview, in the temporary folder and in Application Support.
NAMES_HIVE="hangar-hive"
