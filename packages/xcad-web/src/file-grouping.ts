import type { CompanionImageUpload } from '@xcad/sdk';

const RASTER_EXT_RE = /\.(png|jpe?g|bmp|gif)$/i;
export const MAX_COMPANION_IMAGES_PER_REQUEST = 64;
export const MAX_CAD_UPLOAD_BYTES = 100 * 1024 * 1024;
export const MAX_COMPANION_RASTER_BYTES = 32 * 1024 * 1024;
export const MAX_MULTIPART_BODY_BUDGET_BYTES = 240 * 1024 * 1024;

export interface PartitionedUploadFiles {
  cadFiles: File[];
  rasterFiles: File[];
}

export function isCompanionRasterFile(file: Pick<File, 'name'>): boolean {
  return RASTER_EXT_RE.test(file.name.trim());
}

/**
 * Checks the leading magic signature bytes for supported companion raster formats
 * (`PNG`, `JPEG`, `BMP`, `GIF`) so a disguised CAD drawing with an image extension
 * (e.g. `wrong.png`) still routes to the CAD parser.
 */
export function hasRasterMagicSignature(bytes: Uint8Array): boolean {
  // PNG: 89 50 4E 47 0D 0A 1A 0A
  if (
    bytes.length >= 8 &&
    bytes[0] === 0x89 &&
    bytes[1] === 0x50 &&
    bytes[2] === 0x4e &&
    bytes[3] === 0x47 &&
    bytes[4] === 0x0d &&
    bytes[5] === 0x0a &&
    bytes[6] === 0x1a &&
    bytes[7] === 0x0a
  ) {
    return true;
  }
  // JPEG: FF D8 FF
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return true;
  }
  // BMP: 42 4D ("BM")
  if (bytes.length >= 2 && bytes[0] === 0x42 && bytes[1] === 0x4d) {
    return true;
  }
  // GIF: "GIF87a" or "GIF89a"
  if (
    bytes.length >= 6 &&
    bytes[0] === 0x47 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x38 &&
    (bytes[4] === 0x37 || bytes[4] === 0x39) &&
    bytes[5] === 0x61
  ) {
    return true;
  }
  return false;
}

/**
 * Synchronous filename-based partitioning (kept for lightweight callers & unit tests).
 */
export function partitionUploadFiles(files: Iterable<File>): PartitionedUploadFiles {
  const cadFiles: File[] = [];
  const rasterFiles: File[] = [];

  for (const file of files) {
    if (isCompanionRasterFile(file)) {
      rasterFiles.push(file);
    } else {
      cadFiles.push(file);
    }
  }

  return { cadFiles, rasterFiles };
}

/**
 * Magic-sniffed partitioning: inspects the first 12 bytes of image-extension files so
 * disguised CAD payloads (e.g. DXF/DWG renamed `.png`) route to CAD upload instead of
 * being treated as companion rasters.
 */
export async function partitionUploadFilesWithSniff(
  files: Iterable<File>,
): Promise<PartitionedUploadFiles> {
  const cadFiles: File[] = [];
  const rasterFiles: File[] = [];

  for (const file of files) {
    if (isCompanionRasterFile(file)) {
      let isGenuineRaster = false;
      try {
        const header = new Uint8Array(await file.slice(0, 12).arrayBuffer());
        isGenuineRaster = hasRasterMagicSignature(header);
      } catch {
        isGenuineRaster = false;
      }
      if (isGenuineRaster) {
        rasterFiles.push(file);
      } else {
        cadFiles.push(file);
      }
    } else {
      cadFiles.push(file);
    }
  }

  return { cadFiles, rasterFiles };
}

export interface CompanionChunkOptions {
  /** Aggregate byte cap per multipart request (defaults to `MAX_MULTIPART_BODY_BUDGET_BYTES`). */
  maxBatchBytes?: number;
  /** Bytes already consumed by the primary CAD file in batch 0 (spills rasters to follow-up chunks if exceeded). */
  firstBatchReservedBytes?: number;
}

/**
 * Splits companion raster files into chunks respecting BOTH the server's per-request file cap
 * (`maxPerBatch`, default `64`) AND aggregate multipart byte cap (`maxBatchBytes`, default `240 MiB`).
 * When `firstBatchReservedBytes` leaves insufficient room for the first raster, batch 0 is returned as `[]`
 * so the primary CAD upload succeeds alone and all rasters follow in bounded companion requests.
 */
export function chunkCompanionImageUploads(
  files: readonly File[],
  maxPerBatch = MAX_COMPANION_IMAGES_PER_REQUEST,
  options?: CompanionChunkOptions,
): CompanionImageUpload[][] {
  if (files.length === 0) return [];
  const safeBatch = Math.max(1, maxPerBatch);
  const maxBatchBytes = Math.max(1, options?.maxBatchBytes ?? MAX_MULTIPART_BODY_BUDGET_BYTES);
  const firstReserved = Math.max(0, options?.firstBatchReservedBytes ?? 0);

  const chunks: CompanionImageUpload[][] = [];
  let current: CompanionImageUpload[] = [];
  let currentBytes = firstReserved;
  let isFirstBatch = true;

  for (const file of files) {
    const fileBytes = Math.max(0, file.size || 0);
    const exceedsCount = current.length >= safeBatch;
    const exceedsBytes = currentBytes + fileBytes > maxBatchBytes;

    if (exceedsCount || (exceedsBytes && (current.length > 0 || (isFirstBatch && firstReserved > 0)))) {
      chunks.push(current);
      current = [];
      currentBytes = 0;
      isFirstBatch = false;
    }

    current.push({ file, filename: file.name });
    currentBytes += fileBytes;
  }

  if (current.length > 0) {
    chunks.push(current);
  }
  return chunks;
}

export function toCompanionImageUploads(files: readonly File[]): CompanionImageUpload[] {
  return files.map((file) => ({
    file,
    filename: file.name,
  }));
}
