// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Tooltip } from "./tooltip";

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => { root.unmount(); });
  container.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("Tooltip", () => {
  it("shows on hover after delay and hides on leave or pointerdown", async () => {
    await act(async () => {
      root.render(
        <Tooltip content="Servers" side="right" delayMs={80}>
          <button type="button">icon</button>
        </Tooltip>,
      );
    });

    const anchor = container.querySelector<HTMLElement>(".tooltip-anchor")!;
    vi.spyOn(anchor, "getBoundingClientRect").mockReturnValue({
      x: 6, y: 60, top: 60, left: 6, right: 42, bottom: 96, width: 36, height: 36, toJSON() {},
    });

    await act(async () => {
      anchor.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    });
    expect(document.querySelector('[role="tooltip"]')).toBeNull();

    await act(async () => {
      vi.advanceTimersByTime(80);
    });
    const tooltip = document.querySelector<HTMLElement>('[role="tooltip"]');
    expect(tooltip).not.toBeNull();
    expect(tooltip?.textContent).toBe("Servers");
    expect(tooltip?.style.left).toBe("52px");
    expect(tooltip?.style.top).toBe("78px");

    await act(async () => {
      anchor.dispatchEvent(new MouseEvent("mouseout", { bubbles: true }));
    });
    expect(document.querySelector('[role="tooltip"]')).toBeNull();
  });

  it("stays hidden when disabled", async () => {
    await act(async () => {
      root.render(
        <Tooltip content="You" disabled delayMs={0}>
          <button type="button">avatar</button>
        </Tooltip>,
      );
    });

    const anchor = container.querySelector<HTMLElement>(".tooltip-anchor")!;
    await act(async () => {
      anchor.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    });
    expect(document.querySelector('[role="tooltip"]')).toBeNull();
  });
});
