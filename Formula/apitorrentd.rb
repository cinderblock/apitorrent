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
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.5/apitorrentd-v0.6.5-aarch64-apple-darwin.tar.gz"
      sha256 "e8d0d6d7ad7a83b7c3ef6e72499e127057c12dba7fd0ca5591732d0b08953ee3"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.5/apitorrentd-v0.6.5-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "64b26a45a63c5017ddc260501786f9e6ff9ea5e6f7eccd390580d817ff2eb5e1"
    end
    on_intel do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.5/apitorrentd-v0.6.5-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "4bcc065e2debb20224daff3900d3be7b7a409290f45f7e7a8e86414fde7b7d42"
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
