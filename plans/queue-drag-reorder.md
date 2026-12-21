# Drag to reorder the queue

## Goal

Asked 2026-12-18: drag torrent rows to reorder the queue while the table is sorted by the
queue number (#).

## Decisions

- One request per drop: `POST /torrents/queue` `{ ids, anchor, side: "before" | "after" }`
  places the dragged torrents, as one block in their present queue order, next to `anchor`.
  Relative to a torrent rather than an absolute index, so it stays right in a filtered view
  and against concurrent changes. An anchor inside the block gathers the rest around it.
- Rows are draggable only when the table is sorted by `#` and the user may write. Sorted
  descending, "above a row" means after it in the queue.
- Dragging a selected row carries the whole selection shown; an unselected row moves alone
  (and becomes the selection).
- Native HTML5 drag and drop, like the column headers. The source row stays rendered while
  scrolled away (`rangeExtractor`), so its `dragend` still arrives.
- Wide table only. The narrow card layout (touch) has the queue menu and toolbar buttons.

## Code

- Core: `queue_order::place_in_queue` (pure, unit tested), `Core::queue_place`, shared
  `reorder_queue` with `queue_move`.
- Server: `routes::queue_place`, test `crates/apitorrent-server/tests/queue.rs`.
- Web: `state/queueDrag.ts` (pure, tested), `TorrentTable` (`onQueuePlace`),
  `components/queueDrag.css`, wired in `App.tsx`.

## Progress

- [x] Core, API, web, tests
- [x] Dragged in headless Chromium against a stand-in queue: one row up and down, a
  selection, descending sort, a drop that changes nothing, and scrolling mid-drag
- [x] Committed on local master
- [ ] Push, once the older unpushed commits pass CI's checks (below)
- [ ] Try it in the desktop app against a real queue

## Findings

- The 5 unpushed commits under this one (up to e953dae) fail CI's checks: `bun run
  typecheck` (`notes` missing in `trackerView.test.ts` and `ux.test.tsx`), `add_many.rs`
  doesn't compile, and `cargo fmt --check` (`core/src/spaces.rs`,
  `server/src/space_routes.rs`). The thread "Space Folder Browser and Torrent Import" is
  fixing them.
- A drop line drawn outside its row is clipped at the first row, so it is drawn inside.
