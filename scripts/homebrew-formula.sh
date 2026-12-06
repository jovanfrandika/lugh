#!/usr/bin/env bash
# Usage: scripts/homebrew-formula.sh <tag> <dir-with-sha256-files>
# Prints the Homebrew formula for the given release.
set -euo pipefail
tag="$1"; dir="$2"
sha() { awk '{print $1}' "$dir/lugh-$tag-$1.tar.gz.sha256"; }
base="https://github.com/jovanfrandika/lugh/releases/download/$tag"
cat <<RUBY
class Lugh < Formula
  desc "LinkedIn from the terminal: multiple accounts, jobs, resume, profile, messages"
  homepage "https://github.com/jovanfrandika/lugh"
  license "MIT"

  on_macos do
    on_arm do
      url "$base/lugh-$tag-aarch64-apple-darwin.tar.gz"
      sha256 "$(sha aarch64-apple-darwin)"
    end
    on_intel do
      url "$base/lugh-$tag-x86_64-apple-darwin.tar.gz"
      sha256 "$(sha x86_64-apple-darwin)"
    end
  end

  on_linux do
    on_arm do
      url "$base/lugh-$tag-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "$(sha aarch64-unknown-linux-gnu)"
    end
    on_intel do
      url "$base/lugh-$tag-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "$(sha x86_64-unknown-linux-gnu)"
    end
  end

  def install
    bin.install "lugh"
  end

  def caveats
    <<~EOS
      Job search works right away. For everything else, sign in a profile:
        lugh profile add <name>
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/lugh --version")
  end
end
RUBY
