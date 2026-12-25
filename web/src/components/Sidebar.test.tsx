import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import { DEFAULT_CHART_OPTIONS } from "../state/chartOptions";
import type { StateFilter } from "../state/torrents";
import { Sidebar, type SidebarSaved } from "./Sidebar";

const ZERO_COUNTS: Record<StateFilter, number> = {
  all: 3,
  active: 0,
  downloading: 0,
  seeding: 3,
  paused: 0,
  queued: 0,
  checking: 0,
  moving: 0,
  metadata: 0,
  error: 0,
};

const noop = () => {};

describe("Sidebar", () => {
  test("keeps all status categories visible even when counts drop to zero", () => {
    const html = renderToStaticMarkup(
      <Sidebar
        open={false}
        onClose={noop}
        filter="all"
        label={null}
        tracker={null}
        group={null}
        counts={ZERO_COUNTS}
        labels={[]}
        includeTags={[]}
        tags={[]}
        trackers={[]}
        groups={[]}
        onFilter={noop}
        onLabel={noop}
        onTag={noop}
        onAlsoTag={noop}
        onTracker={noop}
        onGroup={noop}
        spaceAdmin={true}
        sessionDown={[0, 1024]}
        sessionUp={[512, 2048]}
        connectionsHistory={[4, 6]}
        totalDown={1024}
        totalUp={2048}
        connections={6}
      />,
    );
    for (const name of ["All", "Active", "Downloading", "Seeding", "Paused", "Queued", "Checking", "Moving", "Fetching metadata", "Errors"]) {
      expect(html).toContain(name);
    }
    expect(html).toContain("filter-empty");
    expect(html).toContain("Rules");
    expect(html).toContain("Plugins");
    expect(html).toContain("Settings");
    expect(html).toContain("Connections");
  });

  test("lists the person's saved filters, and nothing when there are none", () => {
    const show = (saved: SidebarSaved[]) =>
      renderToStaticMarkup(
        <Sidebar
          saved={saved}
          open={false}
          onClose={noop}
          filter="all"
          label={null}
          tracker={null}
          group={null}
          counts={ZERO_COUNTS}
          labels={[]}
          includeTags={[]}
          tags={[]}
          trackers={[]}
          groups={[]}
          onFilter={noop}
          onLabel={noop}
          onTag={noop}
          onAlsoTag={noop}
          onTracker={noop}
          onGroup={noop}
          spaceAdmin={false}
          sessionDown={[]}
          sessionUp={[]}
          connectionsHistory={[]}
          totalDown={0}
          totalUp={0}
          connections={null}
        />,
      );
    expect(show([])).not.toContain("Saved filters");
    const html = show([
      { id: 1, name: "Idle seeds", count: 12, active: true },
      { id: 2, name: "New TV", count: 0, active: false },
    ]);
    expect(html).toContain("Saved filters");
    expect(html).toContain('class="filter active" aria-pressed="true"><span class="filter-name" dir="auto">Idle seeds</span><span class="count">12</span>');
    expect(html).toContain("New TV");
  });

  test("renders trackers and groups sections and hides Plugins nav for non-admins", () => {
    const html = renderToStaticMarkup(
      <Sidebar
        open={false}
        onClose={noop}
        filter="all"
        label={null}
        includeTags={["hd", "old"]}
        tags={[["hd", 2], ["new", 1], ["old", 1]]}
        tracker="tracker.example.org"
        group={null}
        counts={ZERO_COUNTS}
        labels={[["linux", 2]]}
        trackers={[["tracker.example.org", 3]]}
        groups={[["isos", 1]]}
        onFilter={noop}
        onLabel={noop}
        onTag={noop}
        onAlsoTag={noop}
        onTracker={noop}
        onGroup={noop}
        spaceAdmin={false}
        sessionDown={[]}
        sessionUp={[]}
        connectionsHistory={[]}
        totalDown={0}
        totalUp={0}
        connections={null}
      />,
    );
    expect(html).toContain("Labels");
    // Two tags are asked for at once; Any isn't.
    expect(html.slice(html.indexOf("Tags"), html.indexOf("Groups")).match(/aria-pressed="(true|false)"/g)).toEqual([
      'aria-pressed="false"',
      'aria-pressed="true"',
      'aria-pressed="false"',
      'aria-pressed="true"',
    ]);
    expect(html).toContain("Groups");
    expect(html).toContain("Trackers");
    expect(html).toContain("tracker.example.org");
    expect(html).toContain("isos");
    expect(html).not.toContain(">Plugins<");
  });

  test("marks excluded status and categories distinctly and deactivates All/Any", () => {
    const html = renderToStaticMarkup(
      <Sidebar
        open={false}
        onClose={noop}
        filter="all"
        excludeFilters={["paused"]}
        label={null}
        excludeLabels={["linux"]}
        includeTags={[]}
        excludeTags={["old"]}
        tags={[["old", 1]]}
        tracker={null}
        excludeTrackers={["tracker.example.org"]}
        group={null}
        excludeGroups={["isos"]}
        counts={ZERO_COUNTS}
        labels={[["linux", 2]]}
        trackers={[["tracker.example.org", 3]]}
        groups={[["isos", 1]]}
        onFilter={noop}
        onLabel={noop}
        onTag={noop}
        onAlsoTag={noop}
        onTracker={noop}
        onGroup={noop}
        spaceAdmin={false}
        sessionDown={[]}
        sessionUp={[]}
        connectionsHistory={[]}
        totalDown={0}
        totalUp={0}
        connections={null}
      />,
    );
    expect(html).toContain("excluded");
    expect(html).toContain('aria-label="Excluded: Paused"');
    expect(html).toContain('aria-label="Excluded: linux"');
    expect(html).toContain('aria-label="Excluded: old"');
    expect(html).toContain('aria-label="Excluded: isos"');
    expect(html).toContain('aria-label="Excluded: tracker.example.org"');
    expect(html).not.toContain('class="filter active"');
  });

  test("applies chartOptions (units, hidden series, grid & peak, height, paused badge)", () => {
    const html = renderToStaticMarkup(
      <Sidebar
        open={false}
        onClose={noop}
        filter="all"
        label={null}
        tracker={null}
        group={null}
        counts={ZERO_COUNTS}
        includeTags={[]}
        labels={[]}
        tags={[]}
        trackers={[]}
        groups={[]}
        onFilter={noop}
        onLabel={noop}
        onTag={noop}
        onAlsoTag={noop}
        onTracker={noop}
        onGroup={noop}
        spaceAdmin={false}
        chartOptions={{
          ...DEFAULT_CHART_OPTIONS,
          windowSecs: 300,
          scale: "log",
          showUpload: false,
          showConnections: false,
          showGrid: true,
          height: "tall",
          unit: "bits",
        }}
        chartPaused={true}
        sessionDown={[0, 1_000_000]}
        sessionUp={[0, 500_000]}
        connectionsHistory={[4, 8]}
        totalDown={1_000_000}
        totalUp={500_000}
        connections={8}
      />,
    );
    expect(html).toContain("8.00 Mbps");
    expect(html).not.toContain("spark-up-text");
    expect(html).not.toContain("Active connections");
    expect(html).toContain("spark-grid");
    expect(html).toContain('height="76"');
    expect(html).toContain("5m · log");
    expect(html).toContain("Peak 8.00 Mbps");
    expect(html).toContain("Paused");
  });
});
