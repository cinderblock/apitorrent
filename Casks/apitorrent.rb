# The desktop app. scripts/homebrew.ts sets the version and the hash.
cask "apitorrent" do
  version "0.6.10"
  sha256 "52a0fd33973389c594d2a9f02e03a4b70d73530484c92fbc5eea2e13d652bc7f"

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
