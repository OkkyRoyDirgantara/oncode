#!/bin/sh
# Some GitHub Ubuntu 26.04 runners (image 20261207) start with an empty
# /etc/apt/sources.list.d/ubuntu.sources: apt then sees only Microsoft's repository and no Ubuntu
# package can be installed (https://github.com/actions/runner-images/issues/15501).
# On such a runner this writes Ubuntu's default sources; on any other runner it does nothing.
# Remove it once that image is fixed.
set -eu

sources=/etc/apt/sources.list.d/ubuntu.sources
if grep -qs '^URIs:' "$sources" || grep -qs '^deb ' /etc/apt/sources.list; then
  exit 0
fi

. /etc/os-release
echo "::warning::$sources has no Ubuntu sources; writing the defaults for $VERSION_CODENAME (actions/runner-images#15501)"
sudo tee "$sources" >/dev/null <<EOF
Types: deb
URIs: http://archive.ubuntu.com/ubuntu/
Suites: $VERSION_CODENAME $VERSION_CODENAME-updates $VERSION_CODENAME-backports
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg

Types: deb
URIs: http://security.ubuntu.com/ubuntu/
Suites: $VERSION_CODENAME-security
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
EOF
