# The desktop app. scripts/homebrew.ts sets the version and the hash.
cask "apitorrent" do
  version "0.4.0"
  sha256 "4d55485177e0e616317632b088797b9ee5fdc347314048c5ca5c7fef6e6670a2"

  url "https://github.com/cinderblock/apitorrent/releases/download/v#{version}/apitorrent_#{version}_aarch64.dmg"
  name "apitorrent"
  desc "BitTorrent client that runs here or controls a server"
  homepage "https://github.com/cinderblock/apitorrent"

  livecheck do
    url :url
    strategy :github_latest
  end

  auto_updates true
  depends_on arch: :arm64

  app "apitorrent.app"

  zap trash: [
    "~/Library/Application Support/io.github.cinderblock.apitorrent",
    "~/Library/Caches/io.github.cinderblock.apitorrent",
    "~/Library/WebKit/io.github.cinderblock.apitorrent",
  ]

  caveats <<~EOS
    apitorrent isn't signed with an Apple certificate yet. If macOS blocks it the first
    time, allow it in System Settings → Privacy & Security, with "Open Anyway".
  EOS
end
