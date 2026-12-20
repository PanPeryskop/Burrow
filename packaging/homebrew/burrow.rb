cask "burrow" do
  version "1.0.0"
  sha256 "e733ffa8f26296a00d9e39c83ebb2d2d6c4282fb10b49b7fe0b8278e0369e50d"

  url "https://github.com/PanPeryskop/Burrow/releases/download/v#{version}/Burrow-macos-arm64.dmg"
  name "Burrow"
  desc "SSH terminal, SFTP and tunnels with a built-in MCP server for AI agents"
  homepage "https://github.com/PanPeryskop/Burrow"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64

  app "Burrow.app"
  binary "#{appdir}/Burrow.app/Contents/MacOS/burrow"
end
