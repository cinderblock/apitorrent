import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import type { TorrentDetail } from "../api/generated/TorrentDetail";
import type { View } from "../state/torrents";
import { ActiveFiltersBar, hasActiveFilters } from "./ActiveFiltersBar";
import { ConfirmRemove } from "./ConfirmRemove";
import { TrackersTab } from "./DetailPane";
import { ShortcutsDialog } from "./ShortcutsDialog";
import { clearToasts, dismissToast, showToast, ToastHost } from "./Toast";

const noop = () => {};

const DEFAULT_VIEW: View = {
  filter: "all",
  label: null,
  group: null,
  tracker: null,
  search: "",
  sort: { key: "addedAt", descending: true },
};

describe("ActiveFiltersBar", () => {
  test("renders nothing when no filters are active", () => {
    expect(hasActiveFilters(DEFAULT_VIEW)).toBe(false);
    const html = renderToStaticMarkup(
      <ActiveFiltersBar
        view={DEFAULT_VIEW}
        shown={10}
        total={10}
        onClearFilter={noop}
        onClearLabel={noop}
        onClearTag={noop}
        onRemoveExcludeTag={noop}
        onInvertTag={noop}
        onClearGroup={noop}
        onClearTracker={noop}
        onClearSearch={noop}
        onClearAll={noop}
      />,
    );
    expect(html).toBe("");
  });

  test("renders chips, visible/total count, and Clear all when multiple filters are active", () => {
    const view: View = { ...DEFAULT_VIEW, filter: "downloading", label: "linux", tracker: "tracker.example", search: "iso" };
    expect(hasActiveFilters(view)).toBe(true);
    const html = renderToStaticMarkup(
      <ActiveFiltersBar
        view={view}
        shown={2}
        total={40}
        onClearFilter={noop}
        onClearLabel={noop}
        onClearTag={noop}
        onRemoveExcludeTag={noop}
        onInvertTag={noop}
        onClearGroup={noop}
        onClearTracker={noop}
        onClearSearch={noop}
        onClearAll={noop}
      />,
    );
    expect(html).toContain("Showing 2 of 40");
    expect(html).toContain("Downloading");
    expect(html).toContain("linux");
    expect(html).toContain("tracker.example");
    expect(html).toContain("iso");
    expect(html).toContain("Clear all");
  });

  test("renders exclusion chips and treats exclusion-only views as active", () => {
    const view: View = {
      ...DEFAULT_VIEW,
      excludeFilters: ["paused"],
      tags: ["hd"],
      excludeTags: ["old"],
      excludeTrackers: ["alpha.org", "beta.org"],
    };
    expect(hasActiveFilters(view)).toBe(true);
    const html = renderToStaticMarkup(
      <ActiveFiltersBar
        view={view}
        shown={8}
        total={12}
        onClearFilter={noop}
        onClearLabel={noop}
        onClearTag={noop}
        onRemoveExcludeTag={noop}
        onInvertTag={noop}
        onClearGroup={noop}
        onClearTracker={noop}
        onClearSearch={noop}
        onInvertFilter={noop}
        onInvertTracker={noop}
        onClearAll={noop}
      />,
    );
    expect(html).toContain("Showing 8 of 12");
    expect(html).toContain("filter-chip-excluded");
    expect(html).toContain("Not status:");
    expect(html).toContain("Paused");
    expect(html).toContain("Tag:</span>hd");
    expect(html).toContain("Not tag:</span>old");
    expect(html).toContain("Not tracker:");
    expect(html).toContain("alpha.org");
    expect(html).toContain("beta.org");
    expect(html).toContain("Clear all");
  });
});

describe("ConfirmRemove", () => {
  test("shows torrent names, overflow count, and total size", () => {
    const html = renderToStaticMarkup(
      <ConfirmRemove
        count={6}
        names={["A.iso", "B.iso", "C.iso", "D.iso", "E.iso", "F.iso"]}
        totalSize={5 * 1024 * 1024 * 1024}
        onConfirm={noop}
        onClose={noop}
      />,
    );
    expect(html).toContain("Remove these 6 downloads?");
    expect(html).toContain("A.iso");
    expect(html).toContain("D.iso");
    expect(html).not.toContain("E.iso");
    expect(html).toContain("…and 2 more");
    expect(html).toContain("5.00 GiB");
  });
});

describe("ShortcutsDialog", () => {
  test("hides write-only shortcuts for read-only users", () => {
    const rw = renderToStaticMarkup(<ShortcutsDialog mayWrite={true} onClose={noop} />);
    expect(rw).toContain("Pause or resume");
    expect(rw).toContain("Remove selected");

    const ro = renderToStaticMarkup(<ShortcutsDialog mayWrite={false} onClose={noop} />);
    expect(ro).not.toContain("Pause or resume");
    expect(ro).toContain("Focus torrent search");
    expect(ro).toContain("Alt+Click");
  });
});

describe("ToastHost", () => {
  test("displays and dismisses toasts", () => {
    clearToasts();
    expect(renderToStaticMarkup(<ToastHost />)).toBe("");
    const id = showToast("Copied magnet link", "ok", 0);
    const html = renderToStaticMarkup(<ToastHost />);
    expect(html).toContain("Copied magnet link");
    expect(html).toContain("toast-ok");
    dismissToast(id);
    expect(renderToStaticMarkup(<ToastHost />)).toBe("");
  });
});

function sampleDetail(trackerStatus: TorrentDetail["trackerStatus"], isPrivate = false): TorrentDetail {
  return {
    originalName: null, topFolderClash: null,
    summary: {
      id: "abc",
      space: 1,
      name: "Test.iso",
      state: "downloading",
      size: 1024,
      progress: 0.5,
      downloadRate: 0,
      uploadRate: 0,
      downloadLimit: 0,
      uploadLimit: 0,
      downloaded: 512,
      uploaded: 0,
      seedingSecs: 0,
      libraryBytes: 0,
      peers: 1,
      seeds: 1,
      savePath: "/data",
      label: null,
      tags: [],
      group: null,
      queuePosition: 0,
      forced: false,
      addedAt: 0,
      completedAt: null,
      importedAt: null,
      error: null,
      infoHashV1: "a".repeat(40),
      infoHashV2: null,
      piecesTotal: 10,
      piecesHave: 5,
      private: isPrivate,
      trackers: trackerStatus.map((t) => t.url),
      trackerSeeds: null,
      trackerLeechers: null,
      waitingIn: null,
      leftoverIn: null, root: null, unfinishedDir: null, lowSpaceOn: null, reservation: null, allSkipped: false, certificateProblem: null, network: "internet",
      supersededBy: null,
      supersededByUpdate: false,
    },
    files: [],
    trackers: trackerStatus.length ? [trackerStatus.map((t) => t.url)] : [],
    webSeeds: [],
    comment: null,
    createdBy: null,
    creationDate: null,
    pieceLength: 16384,
    magnet: "magnet:?xt=urn:btih:" + "a".repeat(40),
    unwantedPolicy: "hold",
    limits: { downloadRate: 0, uploadRate: 0, maxConnections: null, uploadSlots: null },
    naming: "portable",
    peers: [],
    countriesFrom: null,
    trackerStatus,
    seedLimits: null,
    effectiveSeedLimits: { ratio: 0, seedMinutes: 0, idleMinutes: 0, action: "pause" },
    seedingSecs: 0,
    idleSecs: 0,
    seedLimitReached: false,
    libraryBytes: 0,
    fileOrder: null,
    effectiveFileOrder: { by: "off" },
    moveCompleted: null,
    unpack: null,
    effectiveUnpack: { enabled: false, to: "" },
    archives: [],
    effectiveMoveCompleted: { enabled: false, to: "", when: "wholeTorrent", rules: [] },
    firstLast: false,
    superSeed: false, ssl: null,
  };
}

describe("TrackersTab", () => {
  test("renders structured tracker table with host, scheme, status badges, and swarm counts", () => {
    const detail = sampleDetail(
      [
        {
          url: "http://tracker.example.org/announce/passkey123",
          tier: 0,
          peers: null,
          seeders: null,
          leechers: null,
          error: "tracker reported failure: torrent not on whitelist",
          warning: null,
          notes: [],
          nextAnnounceAt: null,
          unused: false,
        },
        {
          url: "udp://backup.example.org:6969/announce",
          tier: 1,
          peers: 14,
          seeders: 12,
          leechers: 3,
          error: null,
          warning: "slow announce",
          notes: [],
          nextAnnounceAt: Date.UTC(2026, 11, 19, 21, 51),
          unused: false,
        },
      ],
      true,
    );
    const html = renderToStaticMarkup(<TrackersTab detail={detail} id="abc" mayEdit={true} refetch={noop} />);
    expect(html).toContain("trackers-table");
    expect(html).not.toContain('class="files"');
    expect(html).toContain("2 trackers");
    expect(html).toContain("2 tiers");
    expect(html).toContain("1 working");
    expect(html).toContain("1 error");
    expect(html).toContain("2026-12-19 21:51Z");
    expect(html).toContain("Private");
    expect(html).toContain("tracker.example.org");
    expect(html).toContain("backup.example.org");
    expect(html).toContain(":6969");
    expect(html).toContain("tracker reported failure: torrent not on whitelist");
    expect(html).toContain("12");
    expect(html).toContain("seeds");
    expect(html).toContain("slow announce");
    expect(html).toContain("Edit trackers");
  });

  test("renders clean empty state when no trackers exist", () => {
    const html = renderToStaticMarkup(<TrackersTab detail={sampleDetail([])} id="abc" mayEdit={false} refetch={noop} />);
    expect(html).toContain("trackers-empty");
    expect(html).toContain("No trackers.");
    expect(html).not.toContain("Edit trackers");
  });
});
