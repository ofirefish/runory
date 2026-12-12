export const AVATAR_MAX_SOURCE_BYTES = 2 * 1024 * 1024;
export const AVATAR_OUTPUT_SIZE = 512;

const allowedAvatarTypes = new Set(["image/jpeg", "image/png", "image/webp"]);

export type AvatarValidationError = "AVATAR_TYPE_UNSUPPORTED" | "AVATAR_TOO_LARGE";

function resolveAvatarMimeType(file: Pick<File, "name" | "type">): string | null {
  if (allowedAvatarTypes.has(file.type)) return file.type;
  // Some desktop file pickers omit MIME; fall back to the extension.
  const extension = file.name.split(".").pop()?.toLowerCase();
  if (extension === "jpg" || extension === "jpeg") return "image/jpeg";
  if (extension === "png") return "image/png";
  if (extension === "webp") return "image/webp";
  return null;
}

export function validateAvatarFile(file: Pick<File, "name" | "size" | "type">): AvatarValidationError | null {
  if (!resolveAvatarMimeType(file)) return "AVATAR_TYPE_UNSUPPORTED";
  if (file.size <= 0 || file.size > AVATAR_MAX_SOURCE_BYTES) return "AVATAR_TOO_LARGE";
  return null;
}

function loadImage(url: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const image = new Image();
    image.onload = () => resolve(image);
    image.onerror = () => reject(new Error("AVATAR_DECODE_FAILED"));
    image.src = url;
  });
}

function canvasToBlob(canvas: HTMLCanvasElement, type: string, quality?: number): Promise<Blob | null> {
  return new Promise((resolve) => {
    canvas.toBlob((blob) => resolve(blob), type, quality);
  });
}

/** Prefer WebP; fall back to PNG when the WebView cannot encode WebP. */
export async function encodeAvatarCanvas(canvas: HTMLCanvasElement): Promise<Blob> {
  const webp = await canvasToBlob(canvas, "image/webp", 0.86);
  if (webp?.type === "image/webp" && webp.size > 0) return webp;

  const png = await canvasToBlob(canvas, "image/png");
  if (png && png.size > 0) {
    return png.type === "image/png" ? png : new Blob([png], { type: "image/png" });
  }
  throw new Error("AVATAR_ENCODE_FAILED");
}

export function avatarUploadMeta(avatar: Pick<Blob, "type">): { contentType: "image/webp" | "image/png" | "image/jpeg"; extension: "webp" | "png" | "jpg" } {
  if (avatar.type === "image/png") return { contentType: "image/png", extension: "png" };
  if (avatar.type === "image/jpeg") return { contentType: "image/jpeg", extension: "jpg" };
  return { contentType: "image/webp", extension: "webp" };
}

export async function prepareCloudAvatar(file: File): Promise<Blob> {
  const validation = validateAvatarFile(file);
  if (validation) throw new Error(validation);

  const objectUrl = URL.createObjectURL(file);
  try {
    const image = await loadImage(objectUrl);
    const cropSize = Math.min(image.naturalWidth, image.naturalHeight);
    if (cropSize <= 0) throw new Error("AVATAR_DECODE_FAILED");

    const outputSize = Math.min(cropSize, AVATAR_OUTPUT_SIZE);
    const sourceX = (image.naturalWidth - cropSize) / 2;
    const sourceY = (image.naturalHeight - cropSize) / 2;
    const canvas = document.createElement("canvas");
    canvas.width = outputSize;
    canvas.height = outputSize;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("AVATAR_ENCODE_FAILED");
    context.drawImage(image, sourceX, sourceY, cropSize, cropSize, 0, 0, outputSize, outputSize);
    return await encodeAvatarCanvas(canvas);
  } finally {
    URL.revokeObjectURL(objectUrl);
  }
}

