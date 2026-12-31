# The daemon, from a release's own builds. scripts/homebrew.ts sets the version (in the URLs) and the hashes.
class Apitorrentd < Formula
  desc "BitTorrent daemon with a web interface, and the command that controls it"
  homepage "https://github.com/cinderblock/apitorrent"
  license "MIT"

  livecheck do
    url :homepage
    strategy :github_latest
  end

  on_macos do
    depends_on arch: :arm64
    on_arm do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.10/apitorrentd-v0.6.10-aarch64-apple-darwin.tar.gz"
      sha256 "3040f8b2c239d16a3c554ff42a582f5c437549ec480a26ed7f270322e5a1d461"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.10/apitorrentd-v0.6.10-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "8f9ea727e3be2a59aecc7a7b4c97b7d23f472ba8908ab523dc961cf244a25fb5"
    end
    on_intel do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.10/apitorrentd-v0.6.10-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "94cbb9f0b7a7c5e182fb1ea562d29ca0297709dc0e0f9e124b2f74fe5e286f6b"
    end
  end

  def install
    # One program under two names: called `apitorrent`, it is the command that controls a server.
    bin.install "apitorrentd"
    bin.install_symlink "apitorrentd" => "apitorrent"
  end

  def caveats
    <<~EOS
      Start the daemon with
        brew services start apitorrentd
      and create the first admin with the setup token in
        #{var}/apitorrent/setup-token
      at http://localhost:8742/setup, or in the desktop app.

      Downloads go to #{var}/apitorrent/downloads until you choose another folder.
    EOS
  end

  service do
    run opt_bin/"apitorrentd"
    environment_variables APITORRENT_DATA_DIR:          var/"apitorrent",
                          APITORRENT_DOWNLOAD_DIR:      var/"apitorrent/downloads",
                          APITORRENT_WRITE_SETUP_TOKEN: "true",
                          APITORRENT_NO_UPDATE_CHECK:   "true"
    keep_alive true
    log_path var/"log/apitorrentd.log"
    error_log_path var/"log/apitorrentd.log"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/apitorrentd --version")
    assert_match version.to_s, shell_output("#{bin}/apitorrent --version")
  end
end
