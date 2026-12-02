import { afterEach, describe, expect, it, vi } from "vitest";
import { fetchLatestReleaseDownloads, mapReleaseAssets, parseGithubRelease, primaryDownloadHref, releaseUrl } from "./github-releases";

describe("mapReleaseAssets", () => {
  it("picks preferred installers per platform and architecture", () => {
    const assets = mapReleaseAssets([
      { name: "Runory_0.1.0_x64-setup.exe", browser_download_url: "https://example.com/win.exe" },
      { name: "Runory_0.1.0_x64_en-US.msi", browser_download_url: "https://example.com/win.msi" },
      { name: "Runory_0.1.0_aarch64.dmg", browser_download_url: "https://example.com/mac-arm.dmg" },
      { name: "Runory_0.1.0_x64.dmg", browser_download_url: "https://example.com/mac-x64.dmg" },
      { name: "Runory_0.1.0_amd64.AppImage", browser_download_url: "https://example.com/linux.AppImage" },
      { name: "Runory_0.1.0_amd64.deb", browser_download_url: "https://example.com/linux.deb" },
      { name: "Runory_0.1.0_x64.msi.sig", browser_download_url: "https://example.com/ignore.sig" },
      { name: "latest.json", browser_download_url: "https://example.com/latest.json" },
    ]);

    expect(assets).toEqual([
      expect.objectContaining({ id: "windows", href: "https://example.com/win.msi", format: ".msi", direct: true }),
      expect.objectContaining({ id: "macos-apple", href: "https://example.com/mac-arm.dmg", direct: true }),
      expect.objectContaining({ id: "macos-intel", href: "https://example.com/mac-x64.dmg", direct: true }),
      expect.objectContaining({ id: "linux", href: "https://example.com/linux.AppImage", format: ".AppImage", direct: true }),
    ]);
  });

  it("falls back to the releases page when assets are missing", () => {
    const assets = mapReleaseAssets([]);
    expect(assets.every(asset => asset.href === releaseUrl && asset.direct === false)).toBe(true);
  });
});

describe("primaryDownloadHref", () => {
  it("prefers Apple Silicon for macOS", () => {
    const downloads = {
      version: "v0.1.0",
      releasePageUrl: releaseUrl,
      assets: mapReleaseAssets([
        { name: "Runory_0.1.0_x64.dmg", browser_download_url: "https://example.com/mac-x64.dmg" },
        { name: "Runory_0.1.0_aarch64.dmg", browser_download_url: "https://example.com/mac-arm.dmg" },
      ]),
    };
    expect(primaryDownloadHref(downloads, "macos")).toBe("https://example.com/mac-arm.dmg");
  });
});

describe("parseGithubRelease & fetchLatestReleaseDownloads", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("extracts version and html_url from a GitHub release", () => {
    const parsed = parseGithubRelease({
      tag_name: "v0.1.2",
      html_url: "https://github.com/ofirefish/runory/releases/tag/v0.1.2",
      assets: [{ name: "Runory_0.1.2_x64_en-US.msi", browser_download_url: "https://example.com/0.1.2.msi" }],
    });
    expect(parsed.version).toBe("v0.1.2");
    expect(parsed.releasePageUrl).toBe("https://github.com/ofirefish/runory/releases/tag/v0.1.2");
    expect(parsed.assets.find(asset => asset.id === "windows")?.href).toBe("https://example.com/0.1.2.msi");
  });

  it("falls back to the newest published prerelease when /releases/latest returns 404", async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(new Response("Not Found", { status: 404 }))
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify([
            { tag_name: "v0.2.0-draft", draft: true, assets: [] },
            {
              tag_name: "v0.1.2-rc.1",
              draft: false,
              prerelease: true,
              html_url: "https://github.com/ofirefish/runory/releases/tag/v0.1.2-rc.1",
              assets: [{ name: "Runory_0.1.2_x64.msi", browser_download_url: "https://example.com/rc.msi" }],
            },
          ]),
          { status: 200, headers: { "Content-Type": "application/json" } },
        ),
      );
    vi.stubGlobal("fetch", fetchMock);

    const result = await fetchLatestReleaseDownloads();
    expect(result.version).toBe("v0.1.2-rc.1");
    expect(result.releasePageUrl).toBe("https://github.com/ofirefish/runory/releases/tag/v0.1.2-rc.1");
    expect(result.assets.find(asset => asset.id === "windows")?.href).toBe("https://example.com/rc.msi");
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });
});
