import { describe, expect, it } from "vitest";
import { AVATAR_MAX_SOURCE_BYTES, avatarUploadMeta, validateAvatarFile } from "./cloud-account";

describe("cloud account avatar validation", () => {
  it("accepts bounded raster image formats", () => {
    expect(validateAvatarFile({ name: "a.webp", type: "image/webp", size: 1024 })).toBeNull();
    expect(validateAvatarFile({ name: "a.png", type: "image/png", size: AVATAR_MAX_SOURCE_BYTES })).toBeNull();
  });

  it("accepts desktop picks that omit MIME when the extension is known", () => {
    expect(validateAvatarFile({ name: "avatar.JPG", type: "", size: 2048 })).toBeNull();
    expect(validateAvatarFile({ name: "avatar.png", type: "", size: 2048 })).toBeNull();
  });

  it("rejects active and unsupported content", () => {
    expect(validateAvatarFile({ name: "x.svg", type: "image/svg+xml", size: 1024 })).toBe("AVATAR_TYPE_UNSUPPORTED");
    expect(validateAvatarFile({ name: "x.html", type: "text/html", size: 1024 })).toBe("AVATAR_TYPE_UNSUPPORTED");
    expect(validateAvatarFile({ name: "x.gif", type: "", size: 1024 })).toBe("AVATAR_TYPE_UNSUPPORTED");
  });

  it("rejects empty and oversized files", () => {
    expect(validateAvatarFile({ name: "a.png", type: "image/png", size: 0 })).toBe("AVATAR_TOO_LARGE");
    expect(validateAvatarFile({ name: "a.jpg", type: "image/jpeg", size: AVATAR_MAX_SOURCE_BYTES + 1 })).toBe("AVATAR_TOO_LARGE");
  });

  it("maps encoded blobs to storage path metadata", () => {
    expect(avatarUploadMeta({ type: "image/webp" })).toEqual({ contentType: "image/webp", extension: "webp" });
    expect(avatarUploadMeta({ type: "image/png" })).toEqual({ contentType: "image/png", extension: "png" });
    expect(avatarUploadMeta({ type: "image/jpeg" })).toEqual({ contentType: "image/jpeg", extension: "jpg" });
  });
});

