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
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.9/apitorrentd-v0.6.9-aarch64-apple-darwin.tar.gz"
      sha256 "a4b99db484cf780fa8ac92ff55ae6433efd1e2a29fe143b7f7d4e9fcb123e64f"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.9/apitorrentd-v0.6.9-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "7af7efbe0b052f84b2c7ec4f2ba85d82c1a9029d06dc7d870dc24996af1a50de"
    end
    on_intel do
      url "https://github.com/cinderblock/apitorrent/releases/download/v0.6.9/apitorrentd-v0.6.9-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "c1645b841912f438e16fbd9f8ab716f7115cabe51c55c94137814c0ac6534027"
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
