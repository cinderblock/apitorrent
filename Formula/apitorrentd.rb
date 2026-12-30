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
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.7/apitorrentd-v0.6.7-aarch64-apple-darwin.tar.gz"
      sha256 "d80efa8dc8e9fc2a479eaaa678910136a1a623b24697a64f75b49a184f7e7da0"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.7/apitorrentd-v0.6.7-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "62102b98a97f8aeed81f54649f9bc9341819aca7fd958ad8bc0041037e1b43b7"
    end
    on_intel do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.7/apitorrentd-v0.6.7-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "e8f7a32ceedb3c65462bac8fcb18d100ce910c0c22ae118468e07e9b0d75a32b"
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
