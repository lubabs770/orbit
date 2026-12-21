# Homebrew formula TEMPLATE: not published. See packaging/README.md.
# Fill in VERSION and SHA256 after a tagged release, then put this file in
# a tap repo (lubabs770/homebrew-orbit, as Formula/orbit.rb).
class Orbit < Formula
  desc "Modal terminal text editor where the shell and the buffer merge"
  homepage "https://github.com/lubabs770/orbit"
  url "https://github.com/lubabs770/orbit/archive/refs/tags/vVERSION.tar.gz"
  sha256 "SHA256"
  license any_of: ["MIT", "Apache-2.0"]
  head "https://github.com/lubabs770/orbit.git", branch: "main"

  depends_on "rust" => :build

  def install
    system "cargo", "install", *std_cargo_args(path: "crates/orbit")
    # orbit looks for <bin>/../share/orbit/runtime
    (share/"orbit").install "runtime"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/orbit --version")
    assert_path_exists share/"orbit/runtime/lua/init.lua"
  end
end
