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
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.4.0/apitorrentd-v0.4.0-aarch64-apple-darwin.tar.gz"
      sha256 "57cd11174ff85df5cee29927a902bf4e050dea5a02d14f6916e905613e269bf8"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.4.0/apitorrentd-v0.4.0-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "a46dd01ff2d405f45f93a7cd7919e629fc81e112dfd76f4dcd83e5b08f07a14d"
    end
    on_intel do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.4.0/apitorrentd-v0.4.0-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "5b8cb78b6662b5cdf879b1fc7ecc8d3fc93f9abcc90d8a7221b5664832796336"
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
