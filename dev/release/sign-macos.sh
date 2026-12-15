#!/usr/bin/env bash
# Sign the release binary, or build the notarized installer from the final archive.
set -euo pipefail
umask 077

action="${1:?sign or notarize}"
artifact="${2:?binary or tarball}"
base="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
stage="$(mktemp -d "$base/litek8s-signing.XXXXXXXX")"
keychain="$stage/signing.keychain-db"
cleanup() {
    security delete-keychain "$keychain" >/dev/null 2>&1 || true
    rm -rf "$stage"
}
trap cleanup EXIT

: "${MACOS_SIGNING_P12:?Developer ID certificate bundle is required}"
: "${MACOS_SIGNING_PASSWORD:?Developer ID certificate bundle password is required}"
: "${MACOS_APPLICATION_IDENTITY:?Developer ID Application signing identity is required}"
case "$MACOS_APPLICATION_IDENTITY" in
    'Developer ID Application: '*) ;;
    *) echo "Expected a Developer ID Application signing identity" >&2; exit 1 ;;
esac
printf '%s' "$MACOS_SIGNING_P12" | base64 -D > "$stage/signing.p12"
password="$(openssl rand -hex 32)"
security create-keychain -p "$password" "$keychain"
security unlock-keychain -p "$password" "$keychain"
security import "$stage/signing.p12" -k "$keychain" -P "$MACOS_SIGNING_PASSWORD" -T /usr/bin/codesign -T /usr/bin/pkgbuild
security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" >/dev/null

case "$action" in
    sign)
        codesign --force --keychain "$keychain" --sign "$MACOS_APPLICATION_IDENTITY" \
            --options runtime --timestamp --entitlements dev/release/entitlements.plist "$artifact"
        codesign --verify --strict --verbose "$artifact"
        codesign -d --entitlements - "$artifact" 2>&1 | grep -q com.apple.security.virtualization
        codesign --force --keychain "$keychain" --sign "$MACOS_APPLICATION_IDENTITY" \
            --options runtime --timestamp "$artifact-ui"
        codesign --verify --strict --verbose "$artifact-ui"
        "$artifact-ui" --version
        "$artifact" --version
        ;;
    notarize)
        : "${MACOS_INSTALLER_IDENTITY:?Developer ID Installer signing identity is required}"
        : "${MACOS_NOTARY_KEY:?Notary API key is required}"
        : "${MACOS_NOTARY_KEY_ID:?Notary API key ID is required}"
        : "${MACOS_NOTARY_ISSUER:?Notary API issuer ID is required}"
        case "$MACOS_INSTALLER_IDENTITY" in
            'Developer ID Installer: '*) ;;
            *) echo "Expected a Developer ID Installer signing identity" >&2; exit 1 ;;
        esac
        printf '%s' "$MACOS_NOTARY_KEY" | base64 -D > "$stage/AuthKey.p8"
        mkdir "$stage/payload"
        tar -xzf "$artifact" -C "$stage/payload" --strip-components=1
        mkdir -p "$stage/payload/share/litek8s"
        for file in LICENSE NOTICE THIRD-PARTY.md README.md; do
            mv "$stage/payload/$file" "$stage/payload/share/litek8s/$file"
        done
        codesign --verify --strict --verbose "$stage/payload/bin/litek8s"
        codesign --verify --strict --verbose "$stage/payload/bin/litek8s-ui"
        pkg="${artifact%.tar.gz}.pkg"
        pkgbuild --root "$stage/payload" --install-location /usr/local \
            --identifier com.litek8s.install --version "${3:?numeric package version required}" \
            --keychain "$keychain" --sign "$MACOS_INSTALLER_IDENTITY" --timestamp "$pkg"
        result="$stage/notarization.json"
        xcrun notarytool submit "$pkg" --key "$stage/AuthKey.p8" \
            --key-id "$MACOS_NOTARY_KEY_ID" --issuer "$MACOS_NOTARY_ISSUER" \
            --output-format json --wait > "$result"
        jq -e '.status == "Accepted"' "$result" >/dev/null
        xcrun stapler staple "$pkg"
        xcrun stapler validate "$pkg"
        pkgutil --check-signature "$pkg"
        spctl --assess --type install --verbose "$pkg"
        ;;
    *)
        echo "Expected sign or notarize" >&2
        exit 2
        ;;
esac
