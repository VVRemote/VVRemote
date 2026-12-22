#!/usr/bin/env bash
set -euo pipefail
# Keep installation scoped to each runner's role.
case "$1" in
  native) packages=(cmake ninja-build nlohmann-json3-dev libavcodec-dev libavutil-dev libswscale-dev
                    libsdl2-dev libx11-dev libxtst-dev libxfixes-dev libxrandr-dev libxcb-xfixes0-dev libpulse-dev libpng-dev
                    xvfb xauth xclip pkg-config build-essential protobuf-compiler libprotobuf-dev) ;;
  shell) packages=(libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev pkg-config build-essential) ;;
  bundle) packages=(libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev pkg-config build-essential
                    libavcodec-dev libavutil-dev libswscale-dev libsdl2-dev libx11-dev libxtst-dev libxfixes-dev libxrandr-dev libxcb-xfixes0-dev libpulse-dev libpng-dev
                    patchelf file rpm dpkg-dev binutils) ;;
  *) exit 2 ;;
esac
sudo apt-get -o Acquire::Retries=3 update
sudo apt-get install -y --no-install-recommends "${packages[@]}"
