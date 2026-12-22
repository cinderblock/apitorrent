import { describe, expect, test } from "bun:test";
import { renderToStaticMarkup } from "../../test/render";

import { Tooltip } from "./Tooltip";
import {
  ARROW_INSET,
  computeTooltipPlacement,
  createTooltipCoordinator,
  TOOLTIP_GAP,
  TOOLTIP_MARGIN,
} from "./tooltipModel";

describe("computeTooltipPlacement", () => {
  const viewport = { width: 1000, height: 700 };

  test("centers below the trigger with the caret pointed at the trigger center", () => {
    const anchor = { left: 200, top: 8, right: 230, bottom: 38, width: 30, height: 30 };
    const place = computeTooltipPlacement(anchor, { width: 120, height: 28 }, viewport, "bottom");
    expect(place.side).toBe("bottom");
    expect(place.left).toBe(155);
    expect(place.top).toBe(38 + TOOLTIP_GAP);
    expect(place.arrowLeft).toBe(60);
  });

  test("clamps horizontally near the left and right edges while keeping the caret aimed at the trigger", () => {
    const nearLeft = { left: 6, top: 8, right: 36, bottom: 38, width: 30, height: 30 };
    const leftPlace = computeTooltipPlacement(nearLeft, { width: 140, height: 28 }, viewport, "bottom");
    expect(leftPlace.left).toBe(TOOLTIP_MARGIN);
    expect(leftPlace.arrowLeft).toBe(21 - TOOLTIP_MARGIN);

    const nearRight = { left: 966, top: 8, right: 996, bottom: 38, width: 30, height: 30 };
    const rightPlace = computeTooltipPlacement(nearRight, { width: 140, height: 28 }, viewport, "bottom");
    expect(rightPlace.left).toBe(viewport.width - 140 - TOOLTIP_MARGIN);
    expect(rightPlace.arrowLeft).toBe(981 - rightPlace.left);

    const extremeLeft = { left: 0, top: 8, right: 4, bottom: 38, width: 4, height: 30 };
    const cornerPlace = computeTooltipPlacement(extremeLeft, { width: 100, height: 28 }, viewport, "bottom");
    expect(cornerPlace.arrowLeft).toBe(ARROW_INSET);
  });

  test("flips to top when bottom overflows and top has room", () => {
    const nearBottom = { left: 400, top: 660, right: 430, bottom: 690, width: 30, height: 30 };
    const place = computeTooltipPlacement(nearBottom, { width: 100, height: 30 }, viewport, "bottom");
    expect(place.side).toBe("top");
    expect(place.top).toBe(660 - TOOLTIP_GAP - 30);
  });

  test("flips to bottom when top is requested but overflows above the toolbar", () => {
    const atTop = { left: 400, top: 6, right: 430, bottom: 36, width: 30, height: 30 };
    const place = computeTooltipPlacement(atTop, { width: 100, height: 30 }, viewport, "top");
    expect(place.side).toBe("bottom");
    expect(place.top).toBe(36 + TOOLTIP_GAP);
  });
});

describe("createTooltipCoordinator", () => {
  test("closes the previous tooltip when another opens and tracks warm-up window", () => {
    const coord = createTooltipCoordinator(400);
    let closedA = 0;
    let closedB = 0;

    expect(coord.isWarm(1000)).toBe(false);
    coord.activate("a", () => {
      closedA++;
    });
    expect(coord.activeId()).toBe("a");
    expect(coord.isWarm(1000)).toBe(true);

    coord.activate("b", () => {
      closedB++;
    });
    expect(closedA).toBe(1);
    expect(coord.activeId()).toBe("b");

    coord.deactivate("b", { now: 2000 });
    expect(coord.activeId()).toBeNull();
    expect(coord.isWarm(2200)).toBe(true);
    expect(coord.isWarm(2500)).toBe(false);

    coord.activate("b", () => {
      closedB++;
    });
    coord.deactivate("b", { cool: true, now: 3000 });
    expect(coord.isWarm(3010)).toBe(false);
    expect(closedB).toBe(0);
  });

  test("closeAll closes the active tooltip and optionally cools warm-up", () => {
    const coord = createTooltipCoordinator(400);
    let closed = 0;
    coord.activate("a", () => {
      closed++;
    });
    coord.closeAll({ cool: true });
    expect(closed).toBe(1);
    expect(coord.activeId()).toBeNull();
    expect(coord.isWarm(Date.now())).toBe(false);
  });
});

describe("Tooltip component", () => {
  test("renders trigger wrapper without native title attributes", () => {
    const html = renderToStaticMarkup(
      <Tooltip label="Add torrent" shortcut="N" className="custom-wrap">
        <button type="button" aria-label="Add torrent">
          +
        </button>
      </Tooltip>,
    );
    expect(html).toContain('class="tooltip-anchor custom-wrap"');
    expect(html).toContain('aria-label="Add torrent"');
    expect(html).not.toContain("title=");
    expect(html).not.toContain('role="tooltip"');
  });
});
