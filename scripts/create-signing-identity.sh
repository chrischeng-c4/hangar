#!/usr/bin/env bash
set -euo pipefail

# One-time setup: create a self-signed code-signing identity in the login keychain, so that
# scripts/bundle-app.sh can sign Hangar.app and rush with a stable identity. macOS then keeps the
# privacy grants (TCC) across rebuilds.
#
# Usage:
#   create-signing-identity.sh          Create the identity (run once, by hand)
#
# Environment:
#   HANGAR_SIGN_IDENTITY  Identity name (default: "Hangar Local Signing"); must match bundle-app.sh.
#
# The script does not run during a normal install. It writes the key and the certificate only to a
# temporary folder, which is removed at the end. The key stays in the login keychain. Nothing is
# written to the repo. macOS may ask for the login password when the certificate is trusted.

NAME="${HANGAR_SIGN_IDENTITY:-Hangar Local Signing}"
KEYCHAIN="$HOME/Library/Keychains/login.keychain-db"

if [[ ! -f "$KEYCHAIN" ]]; then
    KEYCHAIN="$HOME/Library/Keychains/login.keychain"
fi

if security find-identity -v -p codesigning 2>/dev/null | grep -F -q "\"$NAME\""; then
    echo "==> The code-signing identity \"$NAME\" is already in the keychain. Nothing to do."
    exit 0
fi

WORK="$(mktemp -d /tmp/hangar-signing.XXXXXX)"
cleanup() {
    rm -rf "$WORK"
}
trap cleanup EXIT

PASS="$(openssl rand -hex 16)"

# The extensions make the certificate usable for code signing: codeSigning EKU and digitalSignature.
cat > "$WORK/openssl.cnf" << CNF
[req]
distinguished_name = dn
x509_extensions = v3_codesign
prompt = no

[dn]
CN = $NAME

[v3_codesign]
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF

echo "==> Creating the self-signed certificate \"$NAME\" (valid for 10 years)..."
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
    -config "$WORK/openssl.cnf" \
    -keyout "$WORK/key.pem" -out "$WORK/cert.pem"
openssl pkcs12 -export -inkey "$WORK/key.pem" -in "$WORK/cert.pem" \
    -out "$WORK/identity.p12" -passout "pass:$PASS" -name "$NAME"

echo "==> Importing into $KEYCHAIN (codesign may use the key without asking)..."
security import "$WORK/identity.p12" -k "$KEYCHAIN" -P "$PASS" -T /usr/bin/codesign

echo "==> Trusting the certificate for code signing (macOS may ask for the login password)..."
security add-trusted-cert -r trustRoot -p codeSign -k "$KEYCHAIN" "$WORK/cert.pem"

if security find-identity -v -p codesigning 2>/dev/null | grep -F -q "\"$NAME\""; then
    echo "==> Done. The identity \"$NAME\" is ready. Run ./scripts/bundle-app.sh --print-sign-identity to check."
else
    echo "error: \"$NAME\" is still not listed by security find-identity -v -p codesigning." >&2
    echo "Open Keychain Access, find the certificate \"$NAME\", and set Code Signing to Always Trust." >&2
    exit 1
fi
