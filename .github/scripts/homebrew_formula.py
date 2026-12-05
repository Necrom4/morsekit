#!/usr/bin/env python3
"""Generate a Homebrew formula from the four release archives."""

import hashlib
import re
import sys
from pathlib import Path


def main():
    tag, directory = sys.argv[1:]
    if not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
        raise ValueError(f"Expected a stable version tag, got {tag!r}")

    archives = {
        "mac_arm": "morsekit_Darwin_arm64.tar.gz",
        "mac_intel": "morsekit_Darwin_x86_64.tar.gz",
        "linux_arm": "morsekit_Linux_arm64.tar.gz",
        "linux_intel": "morsekit_Linux_x86_64.tar.gz",
    }
    base = f"https://github.com/Necrom4/morsekit/releases/download/{tag}"
    entries = {}
    for platform, name in archives.items():
        digest = hashlib.sha256((Path(directory) / name).read_bytes()).hexdigest()
        entries[platform] = f'url "{base}/{name}"\n      sha256 "{digest}"'

    print(f'''class Morsekit < Formula
  desc "Terminal Morse code keyer with live translation"
  homepage "https://github.com/Necrom4/morsekit"
  version "{tag[1:]}"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      {entries["mac_arm"]}
    else
      {entries["mac_intel"]}
    end
  end

  on_linux do
    depends_on "alsa-lib"
    depends_on "patchelf" => :build

    if Hardware::CPU.arm?
      {entries["linux_arm"]}
    else
      {entries["linux_intel"]}
    end
  end

  def install
    bin.install "morsekit"
    if OS.linux?
      system "patchelf", "--add-rpath", Formula["alsa-lib"].opt_lib, bin/"morsekit"
    end
  end

  test do
    assert_match version.to_s, shell_output("#{{bin}}/morsekit --version")
  end
end''')


if __name__ == "__main__":
    main()
