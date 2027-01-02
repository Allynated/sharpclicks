#!/usr/bin/env bash
set -euo pipefail

docker run --rm --platform linux/arm64 \
  -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
  -e APPIMAGE_EXTRACT_AND_RUN=1 \
  -v "$PWD":/src -w /src \
  ubuntu:20.04 bash -c '
    set -euo pipefail
    export DEBIAN_FRONTEND=noninteractive

    apt-get update
    apt-get install -y curl wget file build-essential pkg-config cmake \
      libx11-dev libxext-dev libxft-dev libxinerama-dev libxcursor-dev \
      libxrender-dev libxfixes-dev libpango1.0-dev libfontconfig1-dev \
      libcairo2-dev libxtst-dev libxdo-dev libxkbcommon-dev libxcb1-dev \
      libgl1-mesa-dev

    curl https://sh.rustup.rs -sSf | sh -s -- -y
    . "$HOME/.cargo/env"
    cargo build --release --target-dir target-appimage-aarch64

    mkdir -p /tools
    cd /tools
    wget -q https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-aarch64.AppImage
    wget -q -O linuxdeploy-plugin-appimage https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-aarch64.AppImage
    chmod +x linuxdeploy-aarch64.AppImage linuxdeploy-plugin-appimage
    export PATH=/tools:$PATH

    cd /src
    rm -rf AppDir-aarch64
    linuxdeploy-aarch64.AppImage --appdir AppDir-aarch64 \
      --executable target-appimage-aarch64/release/sharpclicks \
      --desktop-file sharpclicks.desktop \
      --icon-file icons/sharpclicks.png \
      --output appimage

    chown -R "$HOST_UID:$HOST_GID" AppDir-aarch64 target-appimage-aarch64 ./*.AppImage
  '
