import "server-only";

import { fetchLatestReleaseDownloads, type LatestReleaseDownloads } from "./github-releases";
import { getPublishedLatestDownloads } from "./data/releases";
import { selectDownloadCatalog } from "./releases";

/** Prefer the latest GitHub Release; fall back to the published admin catalog if GitHub has no release. */
export async function fetchDownloadCatalog(): Promise<LatestReleaseDownloads> {
  const github = await fetchLatestReleaseDownloads();
  if (github.version) return github;
  const published = await getPublishedLatestDownloads();
  return selectDownloadCatalog(github, published);
}
