import { describe, expect, it } from "vitest";
import { profileTimeMs } from "./profile-time";

describe("profileTimeMs", () => {
  it("parses epoch-millisecond strings, ISO strings, and missing values", () => {
    expect(profileTimeMs("1730000000000")).toBe(1730000000000);
    expect(profileTimeMs("2026-09-01T00:00:00Z")).toBe(Date.parse("2026-09-01T00:00:00Z"));
    expect(profileTimeMs(undefined)).toBe(0);
    expect(profileTimeMs("garbage")).toBe(0);
  });
});
