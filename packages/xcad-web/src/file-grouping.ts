import type { CompanionImageUpload } from '@xcad/sdk';

const RASTER_EXT_RE = /\.(png|jpe?g|bmp|gif)$/i;
const SUPPORTED_CAD_EXT_RE = /\.(dwg|dxf|dws|dwt|xcf)$/i;
const DWF_EXT_RE = /\.dwfx?$/i;
export const MAX_COMPANION_IMAGES_PER_REQUEST = 64;
export const MAX_CAD_UPLOAD_BYTES = 100 * 1024 * 1024;
export const MAX_COMPANION_RASTER_BYTES = 32 * 1024 * 1024;
export const MAX_MULTIPART_BODY_BUDGET_BYTES = 240 * 1024 * 1024;

const BINARY_DXF_MAGIC = [
  0x41, 0x75, 0x74, 0x6f, 0x43, 0x41, 0x44, 0x20, 0x42, 0x69, 0x6e, 0x61, 0x72, 0x79, 0x20, 0x44,
  0x58, 0x46, 0x0d, 0x0a, 0x1a, 0x00,
] as const;

export interface PartitionedUploadFiles {
  cadFiles: File[];
  rasterFiles: File[];
}

export function isCompanionRasterFile(file: Pick<File, 'name'>): boolean {
  return RASTER_EXT_RE.test(file.name.trim());
}

export function isSupportedCadExtension(file: Pick<File, 'name'>): boolean {
  return SUPPORTED_CAD_EXT_RE.test(file.name.trim());
}

export function isDwfExtension(file: Pick<File, 'name'>): boolean {
  return DWF_EXT_RE.test(file.name.trim());
}

/**
 * Checks leading bytes for supported CAD signatures matching `xcad-dwg-sandbox/src/sniff.rs`:
 * - DWG container (`AC10dd`)
 * - Binary DXF (`AutoCAD Binary DXF\r\n\x1a\x00`)
 * - ASCII / UTF-8 / UTF-16 DXF (optional leading `999` comment pairs followed by `0\nSECTION` or `0\nEOF`)
 */
export function hasCadMagicSignature(bytes: Uint8Array): boolean {
  // Pre-converted XCF1 passthrough stream (`XCF1`)
  if (
    bytes.length >= 4 &&
    bytes[0] === 0x58 &&
    bytes[1] === 0x43 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x31
  ) {
    return true;
  }

  // DWG container: AC10dd (e.g. AC1015, AC1018, AC1021, AC1024, AC1027, AC1032)
  if (
    bytes.length >= 6 &&
    bytes[0] === 0x41 &&
    bytes[1] === 0x43 &&
    bytes[2] === 0x31 &&
    bytes[3] === 0x30 &&
    bytes[4]! >= 0x30 &&
    bytes[4]! <= 0x39 &&
    bytes[5]! >= 0x30 &&
    bytes[5]! <= 0x39
  ) {
    return true;
  }

  // Binary DXF header
  if (bytes.length >= BINARY_DXF_MAGIC.length) {
    let matchesBinary = true;
    for (let i = 0; i < BINARY_DXF_MAGIC.length; i += 1) {
      if (bytes[i] !== BINARY_DXF_MAGIC[i]) {
        matchesBinary = false;
        break;
      }
    }
    if (matchesBinary) return true;
  }

  // ASCII / UTF-8 / UTF-16 DXF header (first 4096 bytes)
  const slice = bytes.subarray(0, Math.min(bytes.length, 4096));
  if (slice.length < 4) return false;

  let text = '';
  if (slice[0] === 0xff && slice[1] === 0xfe) {
    // UTF-16LE BOM
    const chars: number[] = [];
    for (let i = 2; i + 1 < slice.length; i += 2) {
      chars.push(slice[i]! | (slice[i + 1]! << 8));
    }
    text = String.fromCharCode(...chars);
  } else if (slice[0] === 0xfe && slice[1] === 0xff) {
    // UTF-16BE BOM
    const chars: number[] = [];
    for (let i = 2; i + 1 < slice.length; i += 2) {
      chars.push((slice[i]! << 8) | slice[i + 1]!);
    }
    text = String.fromCharCode(...chars);
  } else {
    // Match xcad-dwg-sandbox/src/sniff.rs BOM-less UTF-16LE / UTF-16BE heuristic before rejecting NULs
    const sampleLen = Math.min(slice.length, 64);
    const pairs = Math.floor(sampleLen / 2);
    let evenZeros = 0;
    let oddZeros = 0;
    for (let i = 0; i < pairs; i += 1) {
      if (slice[i * 2] === 0x00) evenZeros += 1;
      if (slice[i * 2 + 1] === 0x00) oddZeros += 1;
    }
    const threshold = Math.floor((pairs * 3) / 4);
    if (pairs >= 4 && oddZeros >= threshold && evenZeros === 0) {
      const chars: number[] = [];
      for (let i = 0; i + 1 < slice.length; i += 2) {
        chars.push(slice[i]! | (slice[i + 1]! << 8));
      }
      text = String.fromCharCode(...chars);
    } else if (pairs >= 4 && evenZeros >= threshold && oddZeros === 0) {
      const chars: number[] = [];
      for (let i = 0; i + 1 < slice.length; i += 2) {
        chars.push((slice[i]! << 8) | slice[i + 1]!);
      }
      text = String.fromCharCode(...chars);
    } else {
      const startOffset =
        slice.length >= 3 && slice[0] === 0xef && slice[1] === 0xbb && slice[2] === 0xbf ? 3 : 0;
      // Reject obvious binary payloads containing NUL bytes
      for (let i = startOffset; i < slice.length; i += 1) {
        if (slice[i] === 0x00) return false;
      }
      text = new TextDecoder('utf-8', { fatal: false }).decode(slice.subarray(startOffset));
    }
  }

  const parseGroupCode = (rawLine: string): number | null => {
    const trimmed = rawLine.trim();
    return /^[+-]?\d+$/.test(trimmed) ? Number.parseInt(trimmed, 10) : null;
  };

  const lines = text.split(/\r\n|\n|\r/);
  let idx = 0;
  // Skip leading blank lines
  while (idx < lines.length && lines[idx]!.trim() === '') {
    idx += 1;
  }
  // Skip leading DXF `999` comment code/value pairs
  while (idx + 1 < lines.length && parseGroupCode(lines[idx]!) === 999) {
    idx += 2;
  }
  if (idx + 1 >= lines.length) return false;
  const groupCode = parseGroupCode(lines[idx]!);
  const groupValue = lines[idx + 1]!.trim().toUpperCase();
  return groupCode === 0 && (groupValue === 'SECTION' || groupValue === 'EOF');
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
