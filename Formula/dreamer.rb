class Dreamer < Formula
  desc "Distills coding-agent transcripts into versioned Markdown memory"
  homepage "https://github.com/mafigit/dreamer"
  url "https://github.com/mafigit/dreamer/archive/refs/tags/v0.4.0.tar.gz"
  sha256 "1296deeedec980971c799750863d731c5daaa6fcca92dfec3c9020672e0cf8b5"
  license "Apache-2.0"
  head "https://github.com/mafigit/dreamer.git", branch: "main"

  depends_on "rust" => :build

  def install
    system "cargo", "install", *std_cargo_args
  end

  test do
    assert_match "dreamer #{version}", shell_output("#{bin}/dreamer --version")
    # Without a marked folder nothing is read.
    assert_match "0 of 0", shell_output("#{bin}/dreamer scan 2>&1")
  end
end
