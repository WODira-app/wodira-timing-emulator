#!/usr/bin/env bash
# Usage: packaging/package.sh <asset> <rust-target>
# Writes the portable archive and the native installer for one platform to dist/.
set -euo pipefail
umask 022

asset=$1
target=$2
bin=wodira-timing-emulator
name="$bin-$asset"
stage="dist/stage/$name"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
exe=$bin
[[ $asset == windows-* ]] && exe=$bin.exe

mkdir -p "$stage"
cp "target/$target/release/$exe" LICENSE-MIT LICENSE-APACHE README.md "$stage/"
cp -r crates/wodira-timing-emulator/scenarios "$stage/"

case $asset in
  windows-*)
    (cd dist/stage && 7z a "../$name.zip" "$name" >/dev/null)
    iscc="/c/Program Files (x86)/Inno Setup 6/ISCC.exe"
    [[ -x $iscc ]] || choco install innosetup -y --no-progress
    # MSYS would rewrite the /D options as paths.
    MSYS_NO_PATHCONV=1 "$iscc" /Qp "/DVersion=$version" "/DStageDir=$(cygpath -w "$PWD/$stage")" \
      "/DOutputDir=$(cygpath -w "$PWD/dist")" packaging/windows.iss
    ;;
  *)
    tar -C dist/stage -czf "dist/$name.tar.gz" "$name"
    root="dist/root-$asset"
    prefix=usr
    [[ $asset == macos-* ]] && prefix=usr/local
    mkdir -p "$root/$prefix/bin" "$root/$prefix/share/$bin"
    install -m 755 "$stage/$bin" "$root/$prefix/bin/$bin"
    cp -r "$stage"/{LICENSE-MIT,LICENSE-APACHE,README.md,scenarios} "$root/$prefix/share/$bin/"
    if [[ $asset == macos-* ]]; then
      pkgbuild --root "$root" --identifier "app.wodira.$bin" --version "$version" \
        --install-location / "dist/$name.pkg"
    else
      arch=amd64
      [[ $asset == linux-arm64 ]] && arch=arm64
      mkdir -p "$root/DEBIAN"
      cat > "$root/DEBIAN/control" <<CONTROL
Package: $bin
Version: $version
Architecture: $arch
Maintainer: WODira <WODira-app@users.noreply.github.com>
Section: utils
Priority: optional
Homepage: https://github.com/WODira-app/$bin
Description: Race emulator for sports timing
 Simulates participants crossing timing mats and emits the reads over real
 timing equipment protocols.
CONTROL
      dpkg-deb --root-owner-group --build "$root" "dist/$name.deb"

      # AppImage: the same files plus the desktop entry and icon the format requires.
      appdir="dist/$bin.AppDir"
      mkdir -p "$appdir"
      cp -r "$root/usr" "$appdir/"
      cp packaging/icon.svg "$appdir/$bin.svg"
      ln -s "usr/bin/$bin" "$appdir/AppRun"
      cat > "$appdir/$bin.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=WODira Timing Emulator
Exec=$bin
Icon=$bin
Terminal=true
Categories=Utility;
DESKTOP
      machine=$(uname -m)
      curl -fsSL -o dist/appimagetool \
        "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-$machine.AppImage"
      chmod +x dist/appimagetool
      ARCH=$machine APPIMAGE_EXTRACT_AND_RUN=1 dist/appimagetool --no-appstream "$appdir" "dist/$name.AppImage"
      rm dist/appimagetool
    fi
    ;;
esac
